//! Persistent remote transfer ledger over CAS staging. No HTTP, credentials
//! or unattended worker here. File length is an observation, not a verified
//! checkpoint. Final SHA-256 is mandatory before staging model references.
use super::{
    CatalogRevision, Error, JobState, Limits, MAX_PAGE, MAX_ROWS, ModelPair, Namespace, Payload,
    RefKey, Reference, Result, Scope, SharedCas, SharedCatalogView, db, digest, disk_blobs, number,
    staging_bytes, sum, unsigned,
};
use crate::{
    Manifest, RECORD_MAX, SCHEMA,
    acquisition::{self, Decision, Progress, Request, Response, Review},
    copy_hash, existing, regular,
    remote::{DownloadPlan, download_plan},
    require_id,
};
use serde::{Deserialize, Serialize};
use sqlx::SqliteConnection;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufReader, Read, Write},
    path::PathBuf,
};

const MAX_RECORD: usize = 16384;
const MAX_TRANSFERS: i64 = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TransferPhase {
    Active,
    Published,
    Abandoned,
}
impl TransferPhase {
    fn parse(s: &str) -> Result<Self> {
        match s {
            "active" => Ok(Self::Active),
            "published" => Ok(Self::Published),
            "abandoned" => Ok(Self::Abandoned),
            _ => Err(Error::Integrity),
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    plan: DownloadPlan,
    license: String,
    attempt: String,
    scope_sha256: String,
    activation_sha256: String,
    created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteTransfer {
    pub id: String,
    pub plan: DownloadPlan,
    pub scope_sha256: String,
    pub activation_sha256: String,
    pub created_ms: u64,
    pub updated_ms: u64,
    pub phase: TransferPhase,
    pub manifest_id: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TransferObservation {
    pub transfer: RemoteTransfer,
    pub partial_bytes: u64,
    pub partial_present: bool,
    pub hash_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteTransferPage {
    pub transfers: Vec<TransferObservation>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PublicationReview {
    pub transfer: RemoteTransfer,
    pub revision: CatalogRevision,
    pub recorded_ms: u64,
    pub manifest_id: String,
    pub weights: Option<Reference>,
    pub manifest: Option<Reference>,
    pub partial_verified: bool,
}
type Row = (
    String,
    String,
    String,
    String,
    String,
    i64,
    i64,
    String,
    Option<String>,
);
const SELECT: &str = "SELECT id,plan_sha256,activation_sha256,record_json,record_sha256,created_ms,updated_ms,phase,manifest_id FROM cas_remote_transfer";
fn transfer_id(identity: &Identity) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-remote-transfer-v1",
        identity,
    ))?))
}
fn parse_row(scope: &str, row: Row) -> Result<(RemoteTransfer, Identity)> {
    let (id, plan_hash, activation, raw, record_hash, created, updated, phase, manifest_id) = row;
    if raw.len() > MAX_RECORD || digest(raw.as_bytes()) != record_hash {
        return Err(Error::Integrity);
    }
    let i: Identity = serde_json::from_str(&raw)?;
    let phase = TransferPhase::parse(&phase)?;
    i.plan.spec.validate()?;
    super::id(&i.attempt)?;
    require_id(&i.plan.plan_sha256)?;
    require_id(&i.activation_sha256)?;
    if id != transfer_id(&i)?
        || i.plan.plan_sha256 != plan_hash
        || i.activation_sha256 != activation
        || i.scope_sha256 != digest(scope.as_bytes())
        || i.created_ms != unsigned(created)?
        || unsigned(updated)? < i.created_ms
        || (phase == TransferPhase::Published) != manifest_id.is_some()
    {
        return Err(Error::Integrity);
    }
    if let Some(m) = &manifest_id {
        require_id(m)?;
    }
    Ok((
        RemoteTransfer {
            id,
            plan: i.plan.clone(),
            scope_sha256: i.scope_sha256.clone(),
            activation_sha256: activation,
            created_ms: i.created_ms,
            updated_ms: unsigned(updated)?,
            phase,
            manifest_id,
        },
        i,
    ))
}
async fn load(
    conn: &mut SqliteConnection,
    scope: &str,
    id: &str,
) -> Result<Option<(RemoteTransfer, Identity)>> {
    require_id(id)?;
    let row: Option<Row> = sqlx::query_as(&format!("{SELECT} WHERE scope=? AND id=?"))
        .bind(scope)
        .bind(id)
        .fetch_optional(&mut *conn)
        .await
        .map_err(db)?;
    row.map(|r| parse_row(scope, r)).transpose()
}
pub(super) async fn check(conn: &mut SqliteConnection) -> Result<()> {
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_remote_transfer")
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if n > MAX_TRANSFERS || n > MAX_ROWS {
        return Err(Error::Limit);
    }
    let keys: Vec<(String, String)> =
        sqlx::query_as("SELECT scope,id FROM cas_remote_transfer ORDER BY scope,id")
            .fetch_all(&mut *conn)
            .await
            .map_err(db)?;
    for (scope, id) in keys {
        let decoded: Scope = serde_json::from_str(&scope)?;
        if decoded.key()? != scope {
            return Err(Error::Integrity);
        }
        let (t, _) = load(conn, &scope, &id).await?.ok_or(Error::Integrity)?;
        let a: String =
            sqlx::query_scalar("SELECT activation_sha256 FROM cas_catalog WHERE scope=?")
                .bind(&scope)
                .fetch_one(&mut *conn)
                .await
                .map_err(db)?;
        if a != t.activation_sha256 {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
fn review_plan(plan: &DownloadPlan, metadata: &[u8], license: &str, review: Review) -> Result<()> {
    let fresh = download_plan(
        &plan.selection.query,
        metadata,
        &plan.selection.artifact.name,
        &plan.spec.etag,
        review,
        license,
        true,
    )?;
    if &fresh != plan {
        return Err(Error::Stale);
    }
    Ok(())
}
impl SharedCas {
    fn transfer_partial(&self, id: &str) -> Result<PathBuf> {
        require_id(id)?;
        Ok(self
            .root
            .join("staging")
            .join(format!("remote-{id}.partial")))
    }
    fn observe_transfer(&self, t: RemoteTransfer) -> Result<TransferObservation> {
        let n = regular(&self.transfer_partial(&t.id)?)?.map(|m| m.len());
        let bytes = n.unwrap_or(0);
        if bytes > t.plan.spec.bytes {
            return Err(Error::Integrity);
        }
        Ok(TransferObservation {
            transfer: t,
            partial_bytes: bytes,
            partial_present: n.is_some(),
            hash_verified: false,
        })
    }
    async fn capacity_for_transfer(
        &mut self,
        exclude: Option<(&Scope, &str)>,
        bytes: u64,
        offset: u64,
        limits: Limits,
    ) -> Result<()> {
        if bytes == 0 || bytes > limits.max_blob_bytes || offset > bytes {
            return Err(Error::Quota);
        }
        // Admission checks observed peak (remaining partial + one publication
        // copy + bounded manifest), not a persistent or physical reservation.
        let need = bytes
            .checked_sub(offset)
            .and_then(|n| n.checked_add(bytes))
            .and_then(|n| n.checked_add(RECORD_MAX))
            .ok_or(Error::Limit)?;
        let reserved = self
            .reservation_usage()
            .await?
            .bytes
            .checked_add(self.queue_future_except(exclude).await?)
            .ok_or(Error::Limit)?;
        let physical = sum(disk_blobs(&self.root)?.values().copied())?;
        if physical
            .checked_add(staging_bytes(&self.root)?)
            .and_then(|n| n.checked_add(reserved))
            .and_then(|n| n.checked_add(need))
            .ok_or(Error::Limit)?
            > limits.max_library_bytes
            || fs2::available_space(&self.root)?
                < need
                    .checked_add(reserved)
                    .and_then(|n| n.checked_add(limits.free_margin_bytes))
                    .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        Ok(())
    }
    /// Explicit attempt identity allows a new attempt after abandon without
    /// reviving an old terminal record. Repeating identical input is idempotent.
    pub async fn prepare_remote_transfer(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        plan: &DownloadPlan,
        metadata: &[u8],
        license: &str,
        review: Review,
        attempt: &str,
        at: u64,
        limits: Limits,
    ) -> Result<TransferObservation> {
        review_plan(plan, metadata, license, review)?;
        super::id(attempt)?;
        let view = self.shared_catalog(scope).await?;
        if &view.revision != expected || at < view.last_recorded_ms {
            return Err(Error::Stale);
        }
        let key = scope.key()?;
        let identity = Identity {
            plan: plan.clone(),
            license: license.into(),
            attempt: attempt.into(),
            scope_sha256: digest(key.as_bytes()),
            activation_sha256: expected.activation_sha256.clone(),
            created_ms: at,
        };
        let id = transfer_id(&identity)?;
        if let Some((t, i)) = load(&mut self.conn, &key, &id).await? {
            if i != identity {
                return Err(Error::Integrity);
            }
            return self.observe_transfer(t);
        }
        // Never attach an unjournaled partial to a new transfer.
        if regular(&self.transfer_partial(&id)?)?.is_some() {
            return Err(Error::Integrity);
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_remote_transfer")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_TRANSFERS {
            return Err(Error::Limit);
        }
        self.require_recovery_idle(&plan.spec.sha256).await?;
        self.capacity_for_transfer(None, plan.spec.bytes, 0, limits)
            .await?;
        let raw = serde_json::to_string(&identity)?;
        if raw.len() > MAX_RECORD {
            return Err(Error::Limit);
        }
        sqlx::query("INSERT INTO cas_remote_transfer VALUES(?,?,?,?,?,?,?,?,'active',NULL)")
            .bind(&key)
            .bind(&id)
            .bind(&plan.plan_sha256)
            .bind(&identity.activation_sha256)
            .bind(&raw)
            .bind(digest(raw.as_bytes()))
            .bind(number(at)?)
            .bind(number(at)?)
            .execute(&mut self.conn)
            .await
            .map_err(db)?;
        self.remote_transfer(scope, &id).await
    }
    pub async fn remote_transfer(
        &mut self,
        scope: &Scope,
        id: &str,
    ) -> Result<TransferObservation> {
        let (t, _) = load(&mut self.conn, &scope.key()?, id)
            .await?
            .ok_or(Error::Missing)?;
        self.observe_transfer(t)
    }
    pub async fn remote_transfers(
        &mut self,
        scope: &Scope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<RemoteTransferPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(a) = after {
            require_id(a)?;
        }
        let key = scope.key()?;
        let rows: Vec<Row> = sqlx::query_as(&format!(
            "{SELECT} WHERE scope=? AND id>? ORDER BY id LIMIT ?"
        ))
        .bind(&key)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut self.conn)
        .await
        .map_err(db)?;
        let mut transfers = Vec::new();
        for row in rows {
            transfers.push(self.observe_transfer(parse_row(&key, row)?.0)?);
        }
        let next = if transfers.len() > limit as usize {
            let _ = transfers.pop();
            transfers.last().map(|t| t.transfer.id.clone())
        } else {
            None
        };
        Ok(RemoteTransferPage { transfers, next })
    }
    pub async fn remote_transfer_request(
        &mut self,
        scope: &Scope,
        id: &str,
        metadata: &[u8],
        review: Review,
        limits: Limits,
    ) -> Result<Request> {
        let (t, i) = load(&mut self.conn, &scope.key()?, id)
            .await?
            .ok_or(Error::Missing)?;
        if t.phase != TransferPhase::Active {
            return Err(Error::State);
        }
        review_plan(&t.plan, metadata, &i.license, review)?;
        self.require_recovery_idle(&t.plan.spec.sha256).await?;
        let o = self.observe_transfer(t)?;
        self.capacity_for_transfer(
            Some((scope, id)),
            o.transfer.plan.spec.bytes,
            o.partial_bytes,
            limits,
        )
        .await?;
        o.transfer.plan.spec.request(o.partial_bytes)
    }
    /// Accept a separately verified transport response. Scope/attempt/request
    /// and actual offset must still match. No silent restart; final hash
    /// detects any damaged or unverified prefix after crash.
    pub async fn receive_remote_transfer(
        &mut self,
        scope: &Scope,
        id: &str,
        metadata: &[u8],
        review: Review,
        limits: Limits,
        request: &Request,
        response: &Response,
        mut body: impl Read,
        mut progress: impl FnMut(u64) -> bool,
    ) -> Result<Progress> {
        let current = self
            .remote_transfer_request(scope, id, metadata, review, limits)
            .await?;
        if &current != request {
            return Err(Error::Stale);
        }
        if current.verify_only {
            return Err(Error::State);
        }
        if let Some(job) = self.optional_download_job(scope, id).await? {
            if job.state != JobState::Running || job.claim_offset != Some(current.offset) {
                return Err(Error::Busy);
            }
        }
        let t = self.remote_transfer(scope, id).await?.transfer;
        let Decision::Receive { bytes } =
            acquisition::decide(&t.plan.spec, current.offset, response)?
        else {
            return Err(Error::Protocol);
        };
        let path = self.transfer_partial(id)?;
        if !progress(current.offset) {
            return Ok(Progress::Cancelled {
                offset: current.offset,
            });
        }
        let mut file = if regular(&path)?.is_none() {
            if current.offset != 0 {
                return Err(Error::Stale);
            }
            let mut opts = OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let f = opts.open(&path)?;
            #[cfg(unix)]
            File::open(self.root.join("staging"))?.sync_all()?;
            f
        } else {
            OpenOptions::new().append(true).open(&path)?
        };
        if file.metadata()?.len() != current.offset {
            return Err(Error::Stale);
        }
        let mut total = 0_u64;
        let mut buf = [0_u8; 64 * 1024];
        while total < bytes {
            let cap =
                usize::try_from((bytes - total).min(buf.len() as u64)).map_err(|_| Error::Limit)?;
            let n = match body.read(&mut buf[..cap]) {
                Ok(n) => n,
                Err(e) => {
                    file.sync_all()?;
                    return Err(e.into());
                }
            };
            if n == 0 {
                file.sync_all()?;
                return Ok(Progress::Incomplete {
                    offset: current.offset + total,
                });
            }
            file.write_all(&buf[..n])?;
            total += n as u64;
            if total < bytes && !progress(current.offset + total) {
                file.sync_all()?;
                return Ok(Progress::Cancelled {
                    offset: current.offset + total,
                });
            }
        }
        let mut extra = [0_u8; 1];
        match body.read(&mut extra) {
            Ok(0) => {}
            Ok(_) => {
                file.set_len(current.offset)?;
                file.sync_all()?;
                return Err(Error::Protocol);
            }
            Err(e) => {
                file.set_len(current.offset)?;
                file.sync_all()?;
                return Err(e.into());
            }
        }
        file.sync_all()?;
        let offset = current.offset + total;
        if !progress(offset) {
            return Ok(Progress::Cancelled { offset });
        }
        Ok(if offset == t.plan.spec.bytes {
            Progress::Complete { offset }
        } else {
            Progress::Incomplete { offset }
        })
    }
    /// Review the exact deterministic publication. A verified full partial
    /// and matching refs are required; never infer a manifest from file names.
    async fn publication_review_inner(
        &mut self,
        scope: &Scope,
        id: &str,
        metadata: &[u8],
        review: Review,
        expected: &CatalogRevision,
        at: u64,
        metadata_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<(PublicationReview, Vec<u8>)> {
        let key = scope.key()?;
        let (t, i) = load(&mut self.conn, &key, id)
            .await?
            .ok_or(Error::Missing)?;
        if t.phase != TransferPhase::Active {
            return Err(Error::State);
        }
        review_plan(&t.plan, metadata, &i.license, review)?;
        let view = self.shared_catalog(scope).await?;
        if &view.revision != expected
            || expected.activation_sha256 != t.activation_sha256
            || at < view.last_recorded_ms
            || at < t.updated_ms
        {
            return Err(Error::Stale);
        }
        if let Some(j) = self.optional_download_job(scope, id).await? {
            if j.state != JobState::Ready || at < j.updated_ms {
                return Err(Error::Busy);
            }
        }
        if !(25..=8 * 1024 * 1024).contains(&metadata_bytes) {
            return Err(Error::Limit);
        }
        let path = self.transfer_partial(id)?;
        if existing(&path)?.len() != t.plan.spec.bytes {
            return Err(Error::State);
        }
        self.require_recovery_idle(&t.plan.spec.sha256).await?;
        let (n, hash) = copy_hash(File::open(&path)?, io::sink(), t.plan.spec.bytes, |n| {
            progress(0, n)
        })?;
        if n != t.plan.spec.bytes || hash != t.plan.spec.sha256 {
            return Err(Error::Integrity);
        }
        let parsed =
            ai_gguf_format::read_metadata(BufReader::new(File::open(&path)?), metadata_bytes)?;
        let manifest = Manifest {
            schema: SCHEMA,
            blob_sha256: hash.clone(),
            bytes: n,
            metadata: parsed,
            source: Some(format!("remote-plan:{}", t.plan.plan_sha256)),
            matched_expected_checksum: true,
        };
        let raw = serde_json::to_vec(&manifest)?;
        if raw.len() as u64 > RECORD_MAX {
            return Err(Error::Limit);
        }
        let manifest_id = digest(&raw);
        let w = RefKey {
            namespace: Namespace::Model,
            id: manifest_id.clone(),
        };
        let m = RefKey {
            namespace: Namespace::Artifact,
            id: format!("manifest-{manifest_id}"),
        };
        let mut refs = Vec::new();
        for (index, (k, p)) in [
            (
                w,
                Payload {
                    sha256: hash,
                    bytes: n,
                },
            ),
            (
                m,
                Payload {
                    sha256: manifest_id.clone(),
                    bytes: raw.len() as u64,
                },
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let found = self.lookup(scope, &k).await?;
            if let Some(r) = &found {
                if r.retired_ms.is_some() || r.payload != p || r.created_ms > at {
                    return Err(Error::Stale);
                }
                self.require_recovery_idle(&p.sha256).await?;
                let path = self.path(&p.sha256)?;
                if existing(&path)?.len() != p.bytes {
                    return Err(Error::Integrity);
                }
                let (size, hash) = copy_hash(File::open(path)?, io::sink(), p.bytes, |n| {
                    progress(index + 1, n)
                })?;
                if size != p.bytes || hash != p.sha256 {
                    return Err(Error::Integrity);
                }
            }
            refs.push(found);
        }
        let manifest = refs.pop().ok_or(Error::Integrity)?;
        let weights = refs.pop().ok_or(Error::Integrity)?;
        Ok((
            PublicationReview {
                transfer: t,
                revision: expected.clone(),
                recorded_ms: at,
                manifest_id,
                weights,
                manifest,
                partial_verified: true,
            },
            raw,
        ))
    }
    pub async fn preview_remote_publication(
        &mut self,
        scope: &Scope,
        id: &str,
        metadata: &[u8],
        review: Review,
        expected: &CatalogRevision,
        at: u64,
        metadata_bytes: u64,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PublicationReview> {
        Ok(self
            .publication_review_inner(
                scope,
                id,
                metadata,
                review,
                expected,
                at,
                metadata_bytes,
                progress,
            )
            .await?
            .0)
    }
    async fn record_publication(
        &mut self,
        scope: &Scope,
        id: &str,
        manifest: &str,
        at: u64,
    ) -> Result<()> {
        let result=sqlx::query("UPDATE cas_remote_transfer SET phase='published',manifest_id=?,updated_ms=? WHERE scope=? AND id=? AND phase='active'")
            .bind(manifest).bind(number(at)?).bind(scope.key()?).bind(id).execute(&mut self.conn).await.map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Exact reviewed recovery after both refs were committed but ledger
    /// transition was interrupted. No recopy, no admission, no deletion.
    pub async fn reconcile_remote_publication(
        &mut self,
        scope: &Scope,
        expected: &PublicationReview,
        metadata: &[u8],
        review: Review,
        metadata_bytes: u64,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<TransferObservation> {
        if !confirmed {
            return Err(Error::State);
        }
        let now = self
            .preview_remote_publication(
                scope,
                &expected.transfer.id,
                metadata,
                review,
                &expected.revision,
                expected.recorded_ms,
                metadata_bytes,
                progress,
            )
            .await?;
        if &now != expected {
            return Err(Error::Stale);
        }
        if now.weights.is_none() || now.manifest.is_none() {
            return Err(Error::State);
        }
        self.record_publication(scope, &now.transfer.id, &now.manifest_id, now.recorded_ms)
            .await?;
        self.remote_transfer(scope, &now.transfer.id).await
    }
    /// Direct publication with job-scoped capacity credit. Existing exact
    /// refs are recovered without recopy. A partial pair remains retryable.
    pub async fn publish_remote_transfer(
        &mut self,
        scope: &Scope,
        id: &str,
        metadata: &[u8],
        review: Review,
        expected: &CatalogRevision,
        at: u64,
        metadata_bytes: u64,
        limits: Limits,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ModelPair> {
        let (p, raw) = self
            .publication_review_inner(
                scope,
                id,
                metadata,
                review,
                expected,
                at,
                metadata_bytes,
                &mut progress,
            )
            .await?;
        let pair = if let (Some(w), Some(m)) = (p.weights, p.manifest) {
            ModelPair {
                manifest_id: p.manifest_id.clone(),
                weights: w.payload,
                manifest: m.payload,
                weights_created_ms: w.created_ms,
                manifest_created_ms: m.created_ms,
            }
        } else {
            self.capacity_for_transfer(
                Some((scope, id)),
                p.transfer.plan.spec.bytes,
                p.transfer.plan.spec.bytes,
                limits,
            )
            .await?;
            let path = self.transfer_partial(id)?;
            self.stage_catalog_model_inner(
                scope,
                expected,
                &raw,
                File::open(&path)?,
                at,
                limits,
                Some(id),
                |i, n| progress(i + 3, n),
            )
            .await?
        };
        if pair.manifest_id != p.manifest_id {
            return Err(Error::Integrity);
        }
        self.record_publication(scope, id, &pair.manifest_id, at)
            .await?;
        Ok(pair)
    }
    /// Admission requires the current destination revision and an explicit
    /// confirmation. An already admitted exact model is a no-op.
    pub async fn admit_remote_transfer(
        &mut self,
        scope: &Scope,
        id: &str,
        expected: &CatalogRevision,
        at: u64,
        confirmed: bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let t = self.remote_transfer(scope, id).await?.transfer;
        if t.phase != TransferPhase::Published {
            return Err(Error::State);
        }
        let manifest = t.manifest_id.ok_or(Error::Integrity)?;
        let view = self.shared_catalog(scope).await?;
        if &view.revision != expected
            || expected.activation_sha256 != t.activation_sha256
            || at < t.updated_ms
            || at < view.last_recorded_ms
        {
            return Err(Error::Stale);
        }
        let mut cursor = None;
        loop {
            let page = self
                .shared_catalog_models(scope, expected, cursor.as_deref(), MAX_PAGE)
                .await?;
            if let Some(p) = page.models.iter().find(|p| p.manifest_id == manifest) {
                if p.weights.sha256 != t.plan.spec.sha256 || p.weights.bytes != t.plan.spec.bytes {
                    return Err(Error::Integrity);
                }
                let w = super::RefKey {
                    namespace: super::Namespace::Model,
                    id: manifest.clone(),
                };
                let m = super::RefKey {
                    namespace: super::Namespace::Artifact,
                    id: format!("manifest-{manifest}"),
                };
                {
                    let _r = self.read_verified(scope, &w).await?;
                }
                {
                    let _r = self.read_verified(scope, &m).await?;
                }
                return Ok(view);
            }
            cursor = page.next;
            if cursor.is_none() {
                break;
            }
        }
        let plan = self
            .preview_catalog_admission(scope, expected, &[manifest], at)
            .await?;
        let pair = plan.models.first().ok_or(Error::Integrity)?;
        if pair.weights.sha256 != t.plan.spec.sha256 || pair.weights.bytes != t.plan.spec.bytes {
            return Err(Error::Integrity);
        }
        self.admit_catalog_models(scope, &plan, true).await
    }
    /// Abandon is terminal, keeps the partial for inspection/discard, and
    /// never retires any published or staged references.
    pub async fn abandon_remote_transfer(
        &mut self,
        scope: &Scope,
        id: &str,
        expected_offset: u64,
        at: u64,
        confirmed: bool,
    ) -> Result<TransferObservation> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.remote_transfer(scope, id).await?;
        if self
            .optional_download_job(scope, id)
            .await?
            .is_some_and(|j| j.state == JobState::Running)
        {
            return Err(Error::Busy);
        }
        if o.transfer.phase != TransferPhase::Active
            || o.partial_bytes != expected_offset
            || at < o.transfer.updated_ms
        {
            return Err(Error::Stale);
        }
        let result=sqlx::query("UPDATE cas_remote_transfer SET phase='abandoned',updated_ms=? WHERE scope=? AND id=? AND phase='active'")
            .bind(number(at)?).bind(scope.key()?).bind(id).execute(&mut self.conn).await.map_err(db)?;
        if result.rows_affected() != 1 {
            return Err(Error::Stale);
        }
        self.remote_transfer(scope, id).await
    }
    /// Explicit cleanup of terminal partial only. The ledger remains, no
    /// registered refs or physical CAS blobs are removed.
    pub async fn discard_remote_partial(
        &mut self,
        scope: &Scope,
        id: &str,
        expected_offset: u64,
        confirmed: bool,
    ) -> Result<()> {
        if !confirmed {
            return Err(Error::State);
        }
        let o = self.remote_transfer(scope, id).await?;
        if o.transfer.phase == TransferPhase::Active || o.partial_bytes != expected_offset {
            return Err(Error::Stale);
        }
        if o.partial_present {
            fs::remove_file(self.transfer_partial(id)?)?;
            #[cfg(unix)]
            File::open(self.root.join("staging"))?.sync_all()?;
        }
        Ok(())
    }
}
