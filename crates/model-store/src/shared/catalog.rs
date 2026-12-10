//! Semantic activation of a verified legacy copy in a dedicated local lab.
//! A scope and head are not credentials. The source remains authoritative
//! for product cutover; no runtime binding or metadata deletion.
pub(super) mod admission;
pub(super) mod reconciliation;
pub(super) mod routing;
use super::{
    Error, MAX_PAGE, MAX_ROWS, MigrationPlan, Namespace, Payload, RefKey, Reference, Result, Scope,
    SharedCas, Store, db, digest, number, unsigned,
};
use crate::catalog::{
    CatalogSeed, Change, ReferenceEvent, ReferenceHead, ReferenceSnapshot, State,
};
use serde::{Deserialize, Serialize};
use sqlx::{Connection, SqliteConnection};
use std::collections::BTreeMap;

const MAX_SEED: usize = 8 * 1024 * 1024;
const MAX_EVENT: usize = 4096;
const MAX_CATALOGS: i64 = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    key: RefKey,
    payload: Payload,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct SeedRecord {
    plan_sha256: String,
    scope_sha256: String,
    copied_ms: u64,
    activated_ms: u64,
    source: CatalogSeed,
    members: Vec<Member>,
    #[serde(default, skip_serializing_if = "is_false")]
    native: bool,
}
fn is_false(value: &bool) -> bool {
    !*value
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CatalogActivation {
    pub plan_sha256: String,
    pub scope_sha256: String,
    pub activation_sha256: String,
    pub source_head: ReferenceHead,
    pub copied_ms: u64,
    pub activated_ms: u64,
    pub protected_references: usize,
    pub source_retained: bool,
    pub cutover_authorized: bool,
    pub native: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CatalogRevision {
    pub scope_sha256: String,
    pub activation_sha256: String,
    pub head: ReferenceHead,
    pub membership_sha256: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedCatalogView {
    pub activation: CatalogActivation,
    pub revision: CatalogRevision,
    pub snapshot: ReferenceSnapshot,
    pub last_recorded_ms: u64,
    pub model_count: usize,
    pub protected_references: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SharedCatalogPage {
    pub revision: CatalogRevision,
    pub events: Vec<ReferenceEvent>,
    pub next: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CutoverPreview {
    pub revision: CatalogRevision,
    pub verified_references: usize,
    pub verified_bytes: u64,
    pub source_head: ReferenceHead,
    pub target_matches_source: bool,
    pub source_retained: bool,
    pub cutover_authorized: bool,
}
struct Loaded {
    seed: SeedRecord,
    state: State,
    activation: CatalogActivation,
    last_ms: u64,
    members: BTreeMap<(String, String), (Payload, u64)>,
    membership_sha256: Option<String>,
    admissions: u64,
}
impl Loaded {
    fn revision(&self) -> CatalogRevision {
        CatalogRevision {
            scope_sha256: self.activation.scope_sha256.clone(),
            activation_sha256: self.activation.activation_sha256.clone(),
            head: self.state.head(),
            membership_sha256: self.membership_sha256.clone(),
        }
    }
    fn view(&self) -> SharedCatalogView {
        SharedCatalogView {
            activation: self.activation.clone(),
            revision: self.revision(),
            snapshot: self.state.catalog_snapshot(),
            last_recorded_ms: self.last_ms,
            model_count: self.members.keys().filter(|(ns, _)| ns == "model").count(),
            protected_references: self.members.len(),
        }
    }
}
fn members_map(seed: &SeedRecord) -> Result<BTreeMap<(String, String), Payload>> {
    if (!seed.native && seed.members.is_empty()) || seed.members.len() > MAX_ROWS as usize {
        return Err(Error::Limit);
    }
    let mut map = BTreeMap::new();
    for m in &seed.members {
        m.key.validate()?;
        m.payload.validate()?;
        if !matches!(m.key.namespace, Namespace::Model | Namespace::Artifact) {
            return Err(Error::Integrity);
        }
        if map
            .insert(
                (m.key.namespace.as_str().into(), m.key.id.clone()),
                m.payload.clone(),
            )
            .is_some()
        {
            return Err(Error::Integrity);
        }
    }
    // Archive and exact source plan must themselves remain protected.
    if !seed.native {
        for prefix in ["migration-", "migration-semantics-"] {
            if !map.contains_key(&("artifact".into(), format!("{prefix}{}", seed.plan_sha256))) {
                return Err(Error::Integrity);
            }
        }
    }
    Ok(map)
}
fn check_targets(state: &State, map: &BTreeMap<(String, String), Payload>) -> Result<()> {
    for manifest in state.catalog_snapshot().retained {
        crate::require_id(&manifest)?;
        if !map.contains_key(&("model".into(), manifest.clone()))
            || !map
                .get(&("artifact".into(), format!("manifest-{manifest}")))
                .is_some_and(|p| p.sha256 == manifest)
        {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
fn activation(seed: &SeedRecord, raw: &str, state: &State) -> Result<CatalogActivation> {
    if raw.len() > MAX_SEED || seed.activated_ms < seed.copied_ms {
        return Err(Error::Limit);
    }
    crate::require_id(&seed.plan_sha256)?;
    crate::require_id(&seed.scope_sha256)?;
    number(seed.copied_ms)?;
    number(seed.activated_ms)?;
    if seed.native
        && (seed.copied_ms != seed.activated_ms
            || !seed.members.is_empty()
            || state.head().generation != 0
            || state.head().sha256.is_some()
            || seed.plan_sha256
                != admission::native_plan_hash(&seed.scope_sha256, seed.activated_ms)?)
    {
        return Err(Error::Integrity);
    }
    Ok(CatalogActivation {
        plan_sha256: seed.plan_sha256.clone(),
        scope_sha256: seed.scope_sha256.clone(),
        activation_sha256: digest(raw.as_bytes()),
        source_head: state.head(),
        copied_ms: seed.copied_ms,
        activated_ms: seed.activated_ms,
        protected_references: seed.members.len(),
        source_retained: !seed.native,
        cutover_authorized: false,
        native: seed.native,
    })
}
type SeedRow = (String, String, String, i64, Option<String>, i64);
async fn load(conn: &mut SqliteConnection, scope: &str) -> Result<Option<Loaded>> {
    load_version(conn, scope, true).await
}
async fn load_version(
    conn: &mut SqliteConnection,
    scope: &str,
    v6: bool,
) -> Result<Option<Loaded>> {
    let row: Option<SeedRow> = sqlx::query_as(
        "SELECT plan_sha256,activation_sha256,seed_json,base_generation,base_sha256,activated_ms
        FROM cas_catalog WHERE scope=?",
    )
    .bind(scope)
    .fetch_optional(&mut *conn)
    .await
    .map_err(db)?;
    let Some((plan, hash, raw, g, head, at)) = row else {
        return Ok(None);
    };
    if raw.len() > MAX_SEED {
        return Err(Error::Limit);
    }
    let seed: SeedRecord = serde_json::from_str(&raw)?;
    let mut state = State::from_catalog_seed(&seed.source)?;
    let a = activation(&seed, &raw, &state)?;
    if a.plan_sha256 != plan
        || a.activation_sha256 != hash
        || a.scope_sha256 != digest(scope.as_bytes())
        || a.source_head.generation != unsigned(g)?
        || a.source_head.sha256 != head
        || a.activated_ms != unsigned(at)?
    {
        return Err(Error::Integrity);
    }
    if seed.native && !v6 {
        return Err(Error::Integrity);
    }
    let initial = members_map(&seed)?;
    check_targets(&state, &initial)?;
    let mut members: BTreeMap<_, _> = initial
        .into_iter()
        .map(|(k, p)| (k, (p, seed.copied_ms)))
        .collect();
    let mut admissions = if v6 {
        admission::read_batches(conn, scope).await?
    } else {
        Vec::new()
    }
    .into_iter()
    .peekable();
    let mut chain = None;
    let mut sequence = 0_u64;
    let events: Vec<(i64, Option<String>, String, i64, String)> = sqlx::query_as(
        "SELECT generation,previous_sha256,sha256,recorded_ms,event_json
        FROM cas_catalog_event WHERE scope=? ORDER BY generation LIMIT 4097",
    )
    .bind(scope)
    .fetch_all(&mut *conn)
    .await
    .map_err(db)?;
    if events.len() > 4096 {
        return Err(Error::Limit);
    }
    let mut last_ms = seed.activated_ms;
    for event in events.into_iter().map(Some).chain(std::iter::once(None)) {
        // Membership admissions precede the next tag event at their exact
        // head boundary. Never authorize a historical event with future members.
        while admissions
            .peek()
            .is_some_and(|b| b.event_generation == state.head().generation)
        {
            let batch = admissions.next().ok_or(Error::Integrity)?;
            if batch.previous_sha256 != chain
                || batch.sequence != sequence.checked_add(1).ok_or(Error::Limit)?
                || batch.recorded_ms < last_ms
            {
                return Err(Error::Integrity);
            }
            admission::apply_batch(&batch, &mut members)?;
            chain = Some(batch.sha256);
            sequence = batch.sequence;
            last_ms = batch.recorded_ms;
        }
        let Some((generation, previous, sha, at, raw)) = event else {
            break;
        };
        if raw.len() > MAX_EVENT || previous != state.head().sha256 || unsigned(at)? < last_ms {
            return Err(Error::Integrity);
        }
        state.replay_catalog_event(&raw)?;
        if state.head().generation != unsigned(generation)?
            || state.head().sha256.as_deref() != Some(sha.as_str())
        {
            return Err(Error::Integrity);
        }
        check_member_targets(&state, &members)?;
        last_ms = unsigned(at)?;
    }
    if admissions.next().is_some() {
        return Err(Error::Integrity);
    }
    let rows:Vec<(String,String,String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT m.namespace,m.ref_id,m.sha256,b.bytes,r.created_ms,r.retired_ms
        FROM cas_catalog_member m JOIN cas_ref r ON r.scope=m.scope AND r.namespace=m.namespace AND r.id=m.ref_id AND r.sha256=m.sha256
        JOIN cas_blob b ON b.sha256=r.sha256 WHERE m.scope=? LIMIT 16385").bind(scope).fetch_all(&mut *conn).await.map_err(db)?;
    if rows.len() != members.len() {
        return Err(Error::Integrity);
    }
    for (ns, id, sha, n, created, retired) in rows {
        if retired.is_some()
            || members.get(&(ns, id))
                != Some(&(
                    Payload {
                        sha256: sha,
                        bytes: unsigned(n)?,
                    },
                    unsigned(created)?,
                ))
        {
            return Err(Error::Integrity);
        }
    }
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_catalog_member WHERE scope=?")
        .bind(scope)
        .fetch_one(&mut *conn)
        .await
        .map_err(db)?;
    if unsigned(count)? != members.len() as u64 {
        return Err(Error::Integrity);
    }
    Ok(Some(Loaded {
        seed,
        state,
        activation: a,
        last_ms,
        members,
        membership_sha256: chain,
        admissions: sequence,
    }))
}
fn check_member_targets(
    state: &State,
    members: &BTreeMap<(String, String), (Payload, u64)>,
) -> Result<()> {
    for manifest in state.catalog_snapshot().retained {
        if !members.contains_key(&("model".into(), manifest.clone()))
            || !members
                .get(&("artifact".into(), format!("manifest-{manifest}")))
                .is_some_and(|(p, _)| p.sha256 == manifest)
        {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
pub(super) async fn check(conn: &mut SqliteConnection, v6: bool) -> Result<()> {
    let (catalogs, members, events): (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM cas_catalog),
        (SELECT count(*) FROM cas_catalog_member),(SELECT count(*) FROM cas_catalog_event)",
    )
    .fetch_one(&mut *conn)
    .await
    .map_err(db)?;
    if catalogs > MAX_CATALOGS || members > MAX_ROWS || events > MAX_ROWS {
        return Err(Error::Limit);
    }
    if v6 {
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_catalog_admission")
            .fetch_one(&mut *conn)
            .await
            .map_err(db)?;
        if n > MAX_ROWS {
            return Err(Error::Limit);
        }
    }
    let scopes: Vec<String> = sqlx::query_scalar("SELECT scope FROM cas_catalog ORDER BY scope")
        .fetch_all(&mut *conn)
        .await
        .map_err(db)?;
    for s in scopes {
        let scope: Scope = serde_json::from_str(&s)?;
        if scope.key()? != s || load_version(conn, &s, v6).await?.is_none() {
            return Err(Error::Integrity);
        }
    }
    Ok(())
}
impl Store {
    async fn review_catalog_activation(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        copied_ms: u64,
        activated_ms: u64,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<(CatalogActivation, SeedRecord, String)> {
        if activated_ms < copied_ms {
            return Err(Error::State);
        }
        let verified = self
            .verify_shared_migration(dst, scope, plan, copied_ms, progress)
            .await?;
        let source = self.catalog_seed()?;
        let state = State::from_catalog_seed(&source)?;
        if state.head() != plan.legacy_head {
            return Err(Error::Stale);
        }
        let mut members: Vec<Member> = plan
            .items
            .iter()
            .map(|i| Member {
                key: i.key.clone(),
                payload: i.payload.clone(),
            })
            .collect();
        let bytes = serde_json::to_vec(plan)?;
        members.push(Member {
            key: RefKey {
                namespace: Namespace::Artifact,
                id: format!("migration-{}", plan.plan_sha256),
            },
            payload: Payload {
                sha256: digest(&bytes),
                bytes: bytes.len() as u64,
            },
        });
        members.push(Member {
            key: verified.semantic_artifact,
            payload: verified.semantic_payload,
        });
        let seed = SeedRecord {
            plan_sha256: plan.plan_sha256.clone(),
            scope_sha256: verified.scope_sha256,
            copied_ms,
            activated_ms,
            source,
            members,
            native: false,
        };
        let raw = serde_json::to_string(&seed)?;
        let a = activation(&seed, &raw, &state)?;
        check_targets(&state, &members_map(&seed)?)?;
        if let Some(old) = load(&mut dst.conn, &scope.key()?).await? {
            if old.activation != a {
                return Err(Error::Exists);
            }
        }
        Ok((a, seed, raw))
    }
    pub async fn preview_catalog_activation(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        copied_ms: u64,
        activated_ms: u64,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<CatalogActivation> {
        Ok(self
            .review_catalog_activation(dst, scope, plan, copied_ms, activated_ms, progress)
            .await?
            .0)
    }
    /// Exact reviewed activation, no merging into another catalog or scope.
    /// Seed and all protection rows commit together. Retry returns the
    /// existing head, never overwriting later catalog events.
    pub async fn activate_shared_catalog(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        expected: &CatalogActivation,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let (a, seed, raw) = self
            .review_catalog_activation(
                dst,
                scope,
                plan,
                expected.copied_ms,
                expected.activated_ms,
                progress,
            )
            .await?;
        if &a != expected {
            return Err(Error::Stale);
        }
        let key = scope.key()?;
        if let Some(old) = load(&mut dst.conn, &key).await? {
            return Ok(old.view());
        }
        let (catalogs, members): (i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM cas_catalog),(SELECT count(*) FROM cas_catalog_member)",
        )
        .fetch_one(&mut dst.conn)
        .await
        .map_err(db)?;
        if catalogs >= MAX_CATALOGS
            || members
                .checked_add(number(seed.members.len() as u64)?)
                .ok_or(Error::Limit)?
                > MAX_ROWS
        {
            return Err(Error::Limit);
        }
        let mut tx = dst.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_catalog VALUES(?,?,?,?,?,?,?)")
            .bind(&key)
            .bind(&a.plan_sha256)
            .bind(&a.activation_sha256)
            .bind(raw)
            .bind(number(a.source_head.generation)?)
            .bind(a.source_head.sha256.as_deref())
            .bind(number(a.activated_ms)?)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        for m in seed.members {
            sqlx::query("INSERT INTO cas_catalog_member VALUES(?,?,?,?)")
                .bind(&key)
                .bind(m.key.namespace.as_str())
                .bind(&m.key.id)
                .bind(&m.payload.sha256)
                .execute(&mut *tx)
                .await
                .map_err(db)?;
        }
        let result = load(&mut tx, &key).await?.ok_or(Error::Integrity)?.view();
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
    /// Read-only readiness observation, not a cutover instruction. Once the
    /// target has independent edits it explicitly differs from the source.
    pub async fn preview_catalog_cutover(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        expected: &CatalogRevision,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<CutoverPreview> {
        let current = load(&mut dst.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if current.seed.native
            || &current.revision() != expected
            || current.seed.plan_sha256 != plan.plan_sha256
        {
            return Err(Error::Stale);
        }
        let verified = self
            .verify_shared_migration(dst, scope, plan, current.seed.copied_ms, progress)
            .await?;
        Ok(CutoverPreview {
            revision: current.revision(),
            verified_references: verified.checked_references,
            verified_bytes: verified.verified_bytes,
            source_head: plan.legacy_head.clone(),
            target_matches_source: current.state.head() == plan.legacy_head
                && current.membership_sha256.is_none(),
            source_retained: true,
            cutover_authorized: false,
        })
    }
}
impl SharedCas {
    pub async fn shared_catalog(&mut self, scope: &Scope) -> Result<SharedCatalogView> {
        Ok(load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?
            .view())
    }
    pub async fn shared_catalog_events(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        after: u64,
        limit: u32,
    ) -> Result<SharedCatalogPage> {
        if limit == 0 || limit > MAX_PAGE {
            return Err(Error::Limit);
        }
        let current = load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if &current.revision() != expected || after > expected.head.generation {
            return Err(Error::Stale);
        }
        let mut events = current.state.catalog_events(after, limit as usize + 1);
        let next = if events.len() > limit as usize {
            let _ = events.pop();
            events.last().map(|e| e.generation)
        } else {
            None
        };
        Ok(SharedCatalogPage {
            revision: current.revision(),
            events,
            next,
        })
    }
    /// Scope-exact tag resolution verifies weight and manifest bytes, not
    /// just a catalog projection. The returned reference is not a lease.
    pub async fn resolve_shared_tag(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        tag: &str,
    ) -> Result<Reference> {
        if !crate::tag_valid(tag) {
            return Err(Error::InvalidTag);
        }
        let current = load(&mut self.conn, &scope.key()?)
            .await?
            .ok_or(Error::Missing)?;
        if &current.revision() != expected {
            return Err(Error::Stale);
        }
        let target = current.state.current(tag).ok_or(Error::Missing)?.to_owned();
        self.verify_catalog_model(scope, &target).await
    }
    async fn verify_catalog_model(&mut self, scope: &Scope, manifest: &str) -> Result<Reference> {
        crate::require_id(manifest)?;
        let key = RefKey {
            namespace: Namespace::Model,
            id: manifest.into(),
        };
        let meta = RefKey {
            namespace: Namespace::Artifact,
            id: format!("manifest-{manifest}"),
        };
        let r = self.live(scope, &key).await?;
        let m = self.live(scope, &meta).await?;
        if m.payload.sha256 != manifest || m.payload.bytes > crate::RECORD_MAX {
            return Err(Error::Integrity);
        }
        let mut bytes = Vec::new();
        {
            use std::io::Read;
            self.read_verified(scope, &meta)
                .await?
                .read_to_end(&mut bytes)?;
        }
        let decoded: crate::Manifest = serde_json::from_slice(&bytes)?;
        if decoded.schema != crate::SCHEMA
            || decoded.blob_sha256 != r.payload.sha256
            || decoded.bytes != r.payload.bytes
        {
            return Err(Error::Integrity);
        }
        {
            let _reader = self.read_verified(scope, &key).await?;
        }
        Ok(r)
    }
    /// Append on the exact activation/head. This lab permits changes only
    /// within the verified admitted model set.
    pub async fn change_shared_catalog(
        &mut self,
        scope: &Scope,
        expected: &CatalogRevision,
        change: Change,
        now_ms: u64,
        confirmed: bool,
    ) -> Result<SharedCatalogView> {
        if !confirmed {
            return Err(Error::State);
        }
        let key = scope.key()?;
        let mut current = load(&mut self.conn, &key).await?.ok_or(Error::Missing)?;
        if &current.revision() != expected || now_ms < current.last_ms {
            return Err(Error::Stale);
        }
        let tag = match &change {
            Change::SetTag { tag, .. } | Change::Rollback { tag, .. } => Some(tag.clone()),
            _ => None,
        };
        let target = match &change {
            Change::Pin { manifest, .. } | Change::Hold { manifest, .. } => Some(manifest.clone()),
            _ => None,
        };
        let raw = current.state.append_catalog_event(change)?;
        if raw.len() > MAX_EVENT {
            return Err(Error::Limit);
        }
        check_member_targets(&current.state, &current.members)?;
        let selected = target.or_else(|| {
            tag.as_deref()
                .and_then(|t| current.state.current(t))
                .map(str::to_owned)
        });
        if let Some(id) = selected {
            self.verify_catalog_model(scope, &id).await?;
        }
        let n: i64 = sqlx::query_scalar("SELECT count(*) FROM cas_catalog_event")
            .fetch_one(&mut self.conn)
            .await
            .map_err(db)?;
        if n >= MAX_ROWS {
            return Err(Error::Limit);
        }
        let head = current.state.head();
        let mut tx = self.conn.begin().await.map_err(db)?;
        sqlx::query("INSERT INTO cas_catalog_event VALUES(?,?,?,?,?,?)")
            .bind(&key)
            .bind(number(head.generation)?)
            .bind(expected.head.sha256.as_deref())
            .bind(head.sha256.as_deref().ok_or(Error::Integrity)?)
            .bind(number(now_ms)?)
            .bind(raw)
            .execute(&mut *tx)
            .await
            .map_err(db)?;
        let result = load(&mut tx, &key).await?.ok_or(Error::Integrity)?.view();
        tx.commit().await.map_err(db)?;
        Ok(result)
    }
}
