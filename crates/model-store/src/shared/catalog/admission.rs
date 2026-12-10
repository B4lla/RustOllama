//! Native catalog, explicit admission and same-scope copy between roots.
//! No implicit tag/hold import, deletion, credentials or runtime routing.
use super::{
    CatalogRevision, Loaded, MAX_CATALOGS, SeedRecord, SharedCatalogView, activation, load,
};
use crate::catalog::{CatalogSeed, State};
use crate::shared::{
    Error, Limits, MAX_PAGE, MAX_ROWS, Namespace, Payload, RefKey, Reference, Result, Scope,
    SharedCas, db, digest, number, unsigned,
};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use std::{collections::BTreeMap, io::Read};

const MAX_BATCH: usize = 64;
const MAX_BATCH_BYTES: usize = 128 * 1024;
const MAX_ADMISSIONS: u64 = 4096;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModelPair {
    pub manifest_id: String,
    pub weights: Payload,
    pub manifest: Payload,
    pub weights_created_ms: u64,
    pub manifest_created_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ModelPage {
    pub revision: CatalogRevision,
    pub models: Vec<ModelPair>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct AdmissionPlan {
    pub revision: CatalogRevision,
    pub recorded_ms: u64,
    pub models: Vec<ModelPair>,
    pub plan_sha256: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum CollisionKind {
    Tag,
    Pin,
    Hold,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergeCollision {
    pub kind: CollisionKind,
    pub name: String,
    pub source_manifest: String,
    pub destination_manifest: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MergePlan {
    pub source: CatalogRevision,
    pub destination: CatalogRevision,
    pub recorded_ms: u64,
    pub selected: Vec<ModelPair>,
    pub already_member: Vec<String>,
    pub collisions: Vec<MergeCollision>,
    pub plan_sha256: String,
    pub source_retained: bool,
    pub metadata_imported: bool,
    pub cutover_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct BatchData {
    models: Vec<ModelPair>,
}
pub(super) struct Batch {
    pub sequence: u64,
    pub event_generation: u64,
    pub previous_sha256: Option<String>,
    pub sha256: String,
    pub recorded_ms: u64,
    data: BatchData,
}
type Members = BTreeMap<(String, String), (Payload, u64)>;
fn pair_keys(id: &str) -> Result<(RefKey, RefKey)> {
    crate::require_id(id)?;
    Ok((
        RefKey {
            namespace: Namespace::Model,
            id: id.into(),
        },
        RefKey {
            namespace: Namespace::Artifact,
            id: format!("manifest-{id}"),
        },
    ))
}
fn pair_from_members(map: &Members, id: &str) -> Result<ModelPair> {
    let (w, m) = pair_keys(id)?;
    let (weights, weights_created_ms) = map.get(&("model".into(), w.id)).ok_or(Error::Missing)?;
    let (manifest, manifest_created_ms) = map
        .get(&("artifact".into(), m.id))
        .ok_or(Error::Integrity)?;
    let p = ModelPair {
        manifest_id: id.into(),
        weights: weights.clone(),
        manifest: manifest.clone(),
        weights_created_ms: *weights_created_ms,
        manifest_created_ms: *manifest_created_ms,
    };
    validate_pair(&p)?;
    Ok(p)
}
fn validate_pair(p: &ModelPair) -> Result<()> {
    crate::require_id(&p.manifest_id)?;
    p.weights.validate()?;
    p.manifest.validate()?;
    number(p.weights_created_ms)?;
    number(p.manifest_created_ms)?;
    if p.manifest.sha256 != p.manifest_id
        || p.manifest.bytes > crate::RECORD_MAX
        || p.manifest.bytes == 0
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn sorted_ids(ids: &[String]) -> Result<Vec<String>> {
    if ids.is_empty() || ids.len() > MAX_BATCH {
        return Err(Error::Limit);
    }
    let mut out = ids.to_vec();
    out.sort_unstable();
    for id in &out {
        crate::require_id(id)?;
    }
    if out.windows(2).any(|p| p[0] == p[1]) {
        return Err(Error::Exists);
    }
    Ok(out)
}
pub(super) fn native_plan_hash(scope_hash: &str, at: u64) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-native-catalog-v1",
        scope_hash,
        at,
    ))?))
}
fn batch_hash(
    scope: &str,
    seq: u64,
    generation: u64,
    previous: &Option<String>,
    at: u64,
    raw: &str,
) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-admission-v1",
        digest(scope.as_bytes()),
        seq,
        generation,
        previous,
        at,
        raw,
    ))?))
}
pub(super) async fn read_batches(conn: &mut SqliteConnection, scope: &str) -> Result<Vec<Batch>> {
    let rows: Vec<(i64, i64, Option<String>, String, i64, String)> = sqlx::query_as(
        "SELECT sequence,event_generation,previous_sha256,sha256,recorded_ms,batch_json
        FROM cas_catalog_admission WHERE scope=? ORDER BY sequence LIMIT 4097",
    )
    .bind(scope)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    if rows.len() > MAX_ADMISSIONS as usize {
        return Err(Error::Limit);
    }
    let mut out = Vec::new();
    for (seq, g, previous, hash, at, raw) in rows {
        let (sequence, event_generation, recorded_ms) =
            (unsigned(seq)?, unsigned(g)?, unsigned(at)?);
        if raw.len() > MAX_BATCH_BYTES
            || hash
                != batch_hash(
                    scope,
                    sequence,
                    event_generation,
                    &previous,
                    recorded_ms,
                    &raw,
                )?
        {
            return Err(Error::Integrity);
        }
        let data: BatchData = serde_json::from_str(&raw)?;
        out.push(Batch {
            sequence,
            event_generation,
            previous_sha256: previous,
            sha256: hash,
            recorded_ms,
            data,
        });
    }
    Ok(out)
}
pub(super) fn apply_batch(batch: &Batch, members: &mut Members) -> Result<()> {
    let ids: Vec<_> = batch
        .data
        .models
        .iter()
        .map(|m| m.manifest_id.clone())
        .collect();
    if sorted_ids(&ids)? != ids {
        return Err(Error::Integrity);
    }
    for p in &batch.data.models {
        validate_pair(p)?;
        if p.weights_created_ms > batch.recorded_ms || p.manifest_created_ms > batch.recorded_ms {
            return Err(Error::Integrity);
        }
        let (w, m) = pair_keys(&p.manifest_id)?;
        if members.contains_key(&("model".into(), w.id.clone()))
            || members.contains_key(&("artifact".into(), m.id.clone()))
        {
            return Err(Error::Integrity);
        }
        members.insert(
            ("model".into(), w.id),
            (p.weights.clone(), p.weights_created_ms),
        );
        members.insert(
            ("artifact".into(), m.id),
            (p.manifest.clone(), p.manifest_created_ms),
        );
        if members.len() > MAX_ROWS as usize {
            return Err(Error::Limit);
        }
    }
    Ok(())
}
async fn reviewed_pair(cas: &mut SharedCas, scope: &Scope, id: &str) -> Result<ModelPair> {
    let (w, m) = pair_keys(id)?;
    let weights = cas.verify_catalog_model(scope, id).await?;
    let manifest = cas.live(scope, &m).await?;
    if weights.key != w {
        return Err(Error::Integrity);
    }
    let p = ModelPair {
        manifest_id: id.into(),
        weights: weights.payload,
        manifest: manifest.payload,
        weights_created_ms: weights.created_ms,
        manifest_created_ms: manifest.created_ms,
    };
    validate_pair(&p)?;
    Ok(p)
}
fn same_content(a: &ModelPair, b: &ModelPair) -> bool {
    a.manifest_id == b.manifest_id && a.weights == b.weights && a.manifest == b.manifest
}
async fn stage_reference(
    cas: &mut SharedCas,
    scope: &Scope,
    key: &RefKey,
    payload: &Payload,
    at: u64,
    limits: Limits,
    transfer_credit: Option<&str>,
    source: impl Read,
    progress: impl FnMut(u64) -> bool,
) -> Result<Reference> {
    // Existing refs must match; never revive a retired key or overwrite a
    // conflicting payload. Reuse its original timestamp for idempotent retry.
    let created = match cas.lookup(scope, key).await? {
        Some(r) if r.retired_ms.is_none() && r.payload == *payload && r.created_ms <= at => {
            r.created_ms
        }
        Some(_) => return Err(Error::Stale),
        None => at,
    };
    Ok(cas
        .put_inner(
            scope,
            key,
            payload,
            created,
            limits,
            None,
            transfer_credit,
            source,
            progress,
        )
        .await?
        .reference)
}
impl SharedCas {
    /// Empty native seed. Repeating the same creation returns the latest view;
    /// a migrated or differently timestamped seed is a conflict.
    pub async fn create_shared_catalog(
        &mut self,
        scope: &Scope,
        at: u64,
        confirmed: bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let key = scope.key()?;
        let scope_hash = digest(key.as_bytes());
        let seed = SeedRecord {
            plan_sha256: native_plan_hash(&scope_hash, at)?,
            scope_sha256: scope_hash,
            copied_ms: at,
            activated_ms: at,
            source: CatalogSeed::default(),
            members: Vec::new(),
            native: true,
        };
        let raw = serde_json::to_string(&seed)?;
        let a = activation(&seed, &raw, &State::default())?;
        if let Some(old) = load(&mut self.conn, &key).await? {
            if old.activation != a {
                return Err(Error::Exists);
            }
            return Ok(old.view());
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_catalog")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_CATALOGS {
            return Err(Error::Limit);
        }
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_catalog VALUES(?,?,?,?,0,NULL,?)")
            .bind(&key)
            .bind(&a.plan_sha256)
            .bind(&a.activation_sha256)
            .bind(raw)
            .bind(number(at)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let result = load(&mut tx, &key).await?.ok_or(Error::Integrity)?.view();
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
    /// Stage a bounded manifest and stream exact weights. This does not
    /// admit a member, validate GGUF tensors, or claim publisher authenticity.
    /// On cancellation an earlier committed ref may remain, visible and retryable.
    pub async fn stage_catalog_model(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        manifest_bytes: &[u8],
        weights: impl Read,
        at: u64,
        limits: Limits,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ModelPair> {
        if !confirmed {
            return Err(Error::State);
        }
        self.stage_catalog_model_inner(
            scope,
            expected,
            manifest_bytes,
            weights,
            at,
            limits,
            None,
            progress,
        )
        .await
    }
    pub(in crate::shared) async fn stage_catalog_model_inner(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        manifest_bytes: &[u8],
        weights: impl Read,
        at: u64,
        limits: Limits,
        transfer_credit: Option<&str>,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ModelPair> {
        let current = load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if &current.revision() != expected || at < current.last_ms {
            return Err(Error::Stale);
        }
        if manifest_bytes.is_empty() || manifest_bytes.len() as u64 > crate::RECORD_MAX {
            return Err(Error::Limit);
        }
        let decoded: crate::Manifest = serde_json::from_slice(manifest_bytes)?;
        if decoded.schema != crate::SCHEMA {
            return Err(Error::Schema);
        }
        let id = digest(manifest_bytes);
        let wp = Payload {
            sha256: decoded.blob_sha256,
            bytes: decoded.bytes,
        };
        wp.validate()?;
        let mp = Payload {
            sha256: id.clone(),
            bytes: manifest_bytes.len() as u64,
        };
        let (w, m) = pair_keys(&id)?;
        // Preflight both keys before staging either; filesystem failures remain
        // retryable, but a known conflicting key has no partial side effect.
        for (k, p) in [(&w, &wp), (&m, &mp)] {
            if let Some(r) = self.lookup(scope, k).await? {
                if r.retired_ms.is_some() || r.payload != *p || r.created_ms > at {
                    return Err(Error::Stale);
                }
            }
        }
        stage_reference(
            self,
            scope,
            &w,
            &wp,
            at,
            limits,
            transfer_credit,
            weights,
            |n| progress(0, n),
        )
        .await?;
        stage_reference(
            self,
            scope,
            &m,
            &mp,
            at,
            limits,
            transfer_credit,
            manifest_bytes,
            |n| progress(1, n),
        )
        .await?;
        reviewed_pair(self, scope, &id).await
    }
    pub async fn shared_catalog_models(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        after: Option<&str>,
        limit: u32,
    ) -> Result<ModelPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        if let Some(id) = after {
            crate::require_id(id)?;
        }
        let current = load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if &current.revision() != expected {
            return Err(Error::Stale);
        }
        let mut models = Vec::new();
        for (ns, id) in current.members.keys() {
            if ns != "model" || after.is_some_and(|a| id.as_str() <= a) {
                continue;
            }
            models.push(pair_from_members(&current.members, id)?);
            if models.len() > limit as usize {
                break;
            }
        }
        let next = if models.len() > limit as usize {
            let _ = models.pop();
            models.last().map(|m| m.manifest_id.clone())
        } else {
            None
        };
        Ok(ModelPage {
            revision: current.revision(),
            models,
            next,
        })
    }
    pub async fn preview_catalog_admission(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        ids: &[String],
        at: u64,
    ) -> Result<AdmissionPlan> {
        let current = load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if &current.revision() != expected || at < current.last_ms {
            return Err(Error::Stale);
        }
        let mut models = Vec::new();
        for id in sorted_ids(ids)? {
            let (w, m) = pair_keys(&id)?;
            if current.members.contains_key(&("model".into(), w.id))
                || current.members.contains_key(&("artifact".into(), m.id))
            {
                return Err(Error::Exists);
            }
            let p = reviewed_pair(self, scope, &id).await?;
            if p.weights_created_ms > at || p.manifest_created_ms > at {
                return Err(Error::Stale);
            }
            models.push(p);
        }
        let hash = digest(&serde_json::to_vec(&(
            "rust-ai-cas-admission-plan-v1",
            expected,
            at,
            &models,
        ))?);
        Ok(AdmissionPlan {
            revision: expected.clone(),
            recorded_ms: at,
            models,
            plan_sha256: hash,
        })
    }
    /// One metadata transaction for the entire verified selection. The
    /// membership chain invalidates old tag/admission/merge revisions.
    pub async fn admit_catalog_models(
        &mut self,
        scope: &Scope,
        plan: &AdmissionPlan,
        confirmed: bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let ids: Vec<_> = plan.models.iter().map(|m| m.manifest_id.clone()).collect();
        let fresh = self
            .preview_catalog_admission(scope, &plan.revision, &ids, plan.recorded_ms)
            .await?;
        if &fresh != plan {
            return Err(Error::Stale);
        }
        let key = scope.key()?;
        let current = load(&mut self.conn, &key).await?.ok_or(Error::Missing)?;
        let sequence = current.admissions.checked_add(1).ok_or(Error::Limit)?;
        let (members,batches):(i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM cas_catalog_member),(SELECT count(*) FROM cas_catalog_admission)")
            .fetch_one(&mut self.conn).await.map_err(db)?;
        if sequence > MAX_ADMISSIONS
            || batches >= MAX_ROWS
            || members
                .checked_add(number((plan.models.len() * 2) as u64)?)
                .ok_or(Error::Limit)?
                > MAX_ROWS
        {
            return Err(Error::Limit);
        }
        let data = BatchData {
            models: fresh.models,
        };
        let raw = serde_json::to_string(&data)?;
        if raw.len() > MAX_BATCH_BYTES {
            return Err(Error::Limit);
        }
        let g = current.state.head().generation;
        let hash = batch_hash(
            &key,
            sequence,
            g,
            &current.membership_sha256,
            plan.recorded_ms,
            &raw,
        )?;
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_catalog_admission VALUES(?,?,?,?,?,?,?)")
            .bind(&key)
            .bind(number(sequence)?)
            .bind(number(g)?)
            .bind(current.membership_sha256.as_deref())
            .bind(hash)
            .bind(number(plan.recorded_ms)?)
            .bind(raw)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for p in data.models {
            let (w, m) = pair_keys(&p.manifest_id)?;
            for (k, payload) in [(w, p.weights), (m, p.manifest)] {
                sqlx::query("INSERT INTO cas_catalog_member VALUES(?,?,?,?)")
                    .bind(&key)
                    .bind(k.namespace.as_str())
                    .bind(k.id)
                    .bind(payload.sha256)
                    .execute(&mut *tx)
                    .await
                    .map_err(db)?;
            }
        }
        let result = load(&mut tx, &key).await?.ok_or(Error::Integrity)?.view();
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
}
fn collisions(src: &Loaded, dst: &Loaded) -> Vec<MergeCollision> {
    let a = src.state.catalog_snapshot();
    let b = dst.state.catalog_snapshot();
    let mut out = Vec::new();
    for (name, versions) in &a.tags {
        if let (Some(x), Some(y)) = (versions.last(), b.tags.get(name).and_then(|v| v.last())) {
            if x.manifest != y.manifest {
                out.push(MergeCollision {
                    kind: CollisionKind::Tag,
                    name: name.clone(),
                    source_manifest: x.manifest.clone(),
                    destination_manifest: y.manifest.clone(),
                });
            }
        }
    }
    for (kind, x, y) in [
        (CollisionKind::Pin, &a.pins, &b.pins),
        (CollisionKind::Hold, &a.holds, &b.holds),
    ] {
        for (name, id) in x {
            if let Some(other) = y.get(name) {
                if id != other {
                    out.push(MergeCollision {
                        kind,
                        name: name.clone(),
                        source_manifest: id.clone(),
                        destination_manifest: other.clone(),
                    });
                }
            }
        }
    }
    out
}
fn separate(src: &SharedCas, dst: &SharedCas) -> Result<()> {
    if src.root.starts_with(&dst.root) || dst.root.starts_with(&src.root) {
        return Err(Error::UnsafePath);
    }
    Ok(())
}
impl SharedCas {
    /// Same exact scope in two locked roots. Show active name collisions,
    /// never transfer a tag, pin, hold, historical identity or runtime lease.
    pub async fn preview_catalog_merge(
        &mut self,
        dst: &mut SharedCas,
        scope: &Scope,
        source: &CatalogRevision,
        destination: &CatalogRevision,
        ids: &[String],
        at: u64,
    ) -> Result<MergePlan> {
        separate(self, dst)?;
        let key = scope.key()?;
        let a = load(&mut self.conn, &key).await?.ok_or(Error::Missing)?;
        let b = load(&mut dst.conn, &key).await?.ok_or(Error::Missing)?;
        if &a.revision() != source
            || &b.revision() != destination
            || at < a.last_ms
            || at < b.last_ms
        {
            return Err(Error::Stale);
        }
        let mut selected = Vec::new();
        let mut already_member = Vec::new();
        for id in sorted_ids(ids)? {
            let member = pair_from_members(&a.members, &id)?;
            if reviewed_pair(self, scope, &id).await? != member {
                return Err(Error::Integrity);
            }
            if b.members.contains_key(&("model".into(), id.clone())) {
                let existing = pair_from_members(&b.members, &id)?;
                if !same_content(&member, &existing)
                    || reviewed_pair(dst, scope, &id).await? != existing
                {
                    return Err(Error::Integrity);
                }
                already_member.push(id);
            } else {
                let (w, m) = pair_keys(&id)?;
                for (k, p) in [(&w, &member.weights), (&m, &member.manifest)] {
                    if let Some(r) = dst.lookup(scope, k).await? {
                        if r.retired_ms.is_some() || r.payload != *p || r.created_ms > at {
                            return Err(Error::Stale);
                        }
                    }
                    dst.require_recovery_idle(&p.sha256).await?;
                }
            }
            selected.push(member);
        }
        let collisions = collisions(&a, &b);
        let hash = digest(&serde_json::to_vec(&(
            "rust-ai-cas-merge-v1",
            source,
            destination,
            at,
            &selected,
            &already_member,
            &collisions,
        ))?);
        Ok(MergePlan {
            source: source.clone(),
            destination: destination.clone(),
            recorded_ms: at,
            selected,
            already_member,
            collisions,
            plan_sha256: hash,
            source_retained: true,
            metadata_imported: false,
            cutover_authorized: false,
        })
    }
    /// Copy verified model pairs then admit all new pairs together. Failure
    /// before admission may leave staged refs, never a partial membership.
    /// Retry same reviewed plan before commit; after commit re-preview.
    pub async fn merge_catalog_models(
        &mut self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MergePlan,
        limits: Limits,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let ids: Vec<_> = plan
            .selected
            .iter()
            .map(|p| p.manifest_id.clone())
            .collect();
        let fresh = self
            .preview_catalog_merge(
                dst,
                scope,
                &plan.source,
                &plan.destination,
                &ids,
                plan.recorded_ms,
            )
            .await?;
        if &fresh != plan {
            return Err(Error::Stale);
        }
        let mut pending = Vec::new();
        for (index, p) in fresh.selected.iter().enumerate() {
            if fresh.already_member.contains(&p.manifest_id) {
                continue;
            }
            let (w, m) = pair_keys(&p.manifest_id)?;
            for (part, (key, payload)) in [(&w, &p.weights), (&m, &p.manifest)]
                .into_iter()
                .enumerate()
            {
                if !progress(index * 2 + part, 0) {
                    return Err(Error::Cancelled);
                }
                let reader = self.read_verified(scope, key).await?;
                stage_reference(
                    dst,
                    scope,
                    key,
                    payload,
                    plan.recorded_ms,
                    limits,
                    None,
                    reader,
                    |n| progress(index * 2 + part, n),
                )
                .await?;
            }
            pending.push(p.manifest_id.clone());
        }
        if pending.is_empty() {
            return dst.shared_catalog(scope).await;
        }
        let admission = dst
            .preview_catalog_admission(scope, &plan.destination, &pending, plan.recorded_ms)
            .await?;
        dst.admit_catalog_models(scope, &admission, true).await
    }
}
