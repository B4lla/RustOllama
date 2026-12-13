//! Explicit local reconciliation under separate cooperating CAS locks.
//! Scope and node binding are NOT authentication. No network, distributed
//! consensus, implicit deletion, lease migration or runtime cutover.
use super::{
    Error, Limits, Payload, Receipt, RefKey, Reference, Result, Scope, SharedCas, db, digest, lock,
    number,
};
use crate::{existing, publish, regular, require_id};
use serde::{Deserialize, Serialize};
use sqlx::Connection;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const MAX_KEYS: usize = 64;
const MAX_BINDING: u64 = 4096;
const RECORD: &str = "node.json";

/// Stable identifier assigned by the trusted local operator. The registry
/// is outside CAS and never exported by a model backup. Binding to a path
/// is platform-local, not hardware identity or proof of peer ownership.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NodeBinding {
    pub version: u32,
    pub node_id: String,
    pub root_sha256: String,
    pub registered_ms: u64,
    pub binding_sha256: String,
}
pub struct NodeRegistry {
    root: PathBuf,
    _lock: File,
    binding: NodeBinding,
}
fn root_hash(cas: &SharedCas) -> String {
    digest(cas.root.as_os_str().as_encoded_bytes())
}
fn distinct(a: &Path, b: &Path) -> Result<()> {
    if a.starts_with(b) || b.starts_with(a) {
        return Err(Error::UnsafePath);
    }
    Ok(())
}
fn binding_hash(b: &NodeBinding) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-local-node-v1",
        b.version,
        &b.node_id,
        &b.root_sha256,
        b.registered_ms,
    ))?))
}
fn validate_binding(b: &NodeBinding, cas: &SharedCas) -> Result<()> {
    require_id(&b.node_id)?;
    require_id(&b.root_sha256)?;
    number(b.registered_ms)?;
    if b.version != 1
        || b.node_id.bytes().all(|n| n == b'0')
        || b.root_sha256 != root_hash(cas)
        || b.binding_sha256 != binding_hash(b)?
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn read_binding(root: &Path) -> Result<NodeBinding> {
    for item in fs::read_dir(root)? {
        let item = item?;
        match item.file_name().to_str().ok_or(Error::UnsafePath)? {
            RECORD | "shared-cas.lock" => {
                existing(&item.path())?;
            }
            _ => return Err(Error::UnsafePath),
        }
    }
    let p = root.join(RECORD);
    if existing(&p)?.len() > MAX_BINDING {
        return Err(Error::Limit);
    }
    let mut raw = Vec::new();
    File::open(p)?.take(MAX_BINDING + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_BINDING {
        return Err(Error::Limit);
    }
    Ok(serde_json::from_slice(&raw)?)
}
impl NodeRegistry {
    /// Operator supplies a unique 256-bit identifier (64 lowercase hex).
    /// No implicit creation during open, no automatic relocation/rebinding.
    pub fn initialize(
        root: &Path,
        cas: &SharedCas,
        node_id: &str,
        at: u64,
        confirmed: bool,
    ) -> Result<Self> {
        if !confirmed {
            return Err(Error::State);
        }
        crate::private_dir(root)?;
        let canonical = root.canonicalize()?;
        distinct(&canonical, &cas.root)?;
        let (root, guard) = lock(&canonical)?;
        let mut b = NodeBinding {
            version: 1,
            node_id: node_id.into(),
            root_sha256: root_hash(cas),
            registered_ms: at,
            binding_sha256: String::new(),
        };
        b.binding_sha256 = binding_hash(&b)?;
        validate_binding(&b, cas)?;
        if regular(&root.join(RECORD))?.is_some() {
            if read_binding(&root)? != b {
                return Err(Error::Exists);
            }
        } else {
            for e in fs::read_dir(&root)? {
                let e = e?;
                if e.file_name() != "shared-cas.lock" {
                    return Err(Error::Exists);
                }
            }
            let mut tmp = NamedTempFile::new_in(&root)?;
            tmp.write_all(&serde_json::to_vec(&b)?)?;
            publish(tmp, &root.join(RECORD))?;
        }
        Ok(Self {
            root,
            _lock: guard,
            binding: b,
        })
    }
    pub fn open(root: &Path, cas: &SharedCas) -> Result<Self> {
        crate::private_dir(root)?;
        let canonical = root.canonicalize()?;
        distinct(&canonical, &cas.root)?;
        let (root, guard) = lock(&canonical)?;
        let b = read_binding(&root)?;
        validate_binding(&b, cas)?;
        Ok(Self {
            root,
            _lock: guard,
            binding: b,
        })
    }
    pub fn binding(&self) -> &NodeBinding {
        &self.binding
    }
    fn check(&self, cas: &SharedCas) -> Result<()> {
        distinct(&self.root, &cas.root)?;
        let b = read_binding(&self.root)?;
        if b != self.binding {
            return Err(Error::Stale);
        }
        validate_binding(&b, cas)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplicaObservation {
    pub reference: Option<Reference>,
    /// Relevant digests with local physical purge tombstones, even if the
    /// requested reference does not exist in this root. Not a hash-read API.
    pub purged: Vec<Payload>,
    pub recovery_pending: bool,
    pub retirement_protected: bool,
    pub reservation_pending: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ReplicationAction {
    AbsentBoth,
    IdenticalLive,
    IdenticalRetired,
    CopyMissing,
    RetireIdentical,
    DestinationOnly,
    DestinationRetired,
    MissingTombstone,
    IdentityConflict,
    RetirementConflict,
    PurgeConflict,
    RecoveryPending,
    Protected,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplicationItem {
    pub key: RefKey,
    pub source: ReplicaObservation,
    pub destination: ReplicaObservation,
    pub action: ReplicationAction,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ReplicationPlan {
    pub source: NodeBinding,
    pub destination: NodeBinding,
    pub scope_sha256: String,
    pub observed_ms: u64,
    pub items: Vec<ReplicationItem>,
    pub plan_sha256: String,
    pub bytes_verified: bool,
    pub remote_authenticated: bool,
    pub physical_deletion_authorized: bool,
    pub runtime_cutover_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetirementReceipt {
    pub plan_sha256: String,
    pub retired: Vec<Reference>,
    pub source_retained: bool,
    pub physical_deletion_performed: bool,
}
fn same_identity(a: &Reference, b: &Reference) -> bool {
    a.key == b.key && a.payload == b.payload && a.created_ms == b.created_ms
}
fn classify(a: &ReplicaObservation, b: &ReplicaObservation) -> ReplicationAction {
    use ReplicationAction::*;
    // A physical tombstone is never recreated, cleared, or copied by this
    // protocol. A divergent purge requires explicit external reconciliation.
    if a.purged != b.purged {
        return PurgeConflict;
    }
    if a.recovery_pending || b.recovery_pending {
        return RecoveryPending;
    }
    match (&a.reference, &b.reference) {
        (None, None) => AbsentBoth,
        (None, Some(_)) => DestinationOnly,
        (Some(r), None) if r.retired_ms.is_some() => MissingTombstone,
        (Some(_), None) if !a.purged.is_empty() => PurgeConflict,
        (Some(_), None) if b.reservation_pending => Protected,
        (Some(_), None) => CopyMissing,
        (Some(x), Some(y)) if !same_identity(x, y) => IdentityConflict,
        (Some(x), Some(y)) => match (x.retired_ms, y.retired_ms) {
            (None, None) if a.purged.is_empty() => IdenticalLive,
            (None, None) => PurgeConflict,
            (Some(t), Some(u)) if t == u => IdenticalRetired,
            (Some(_), Some(_)) => RetirementConflict,
            (None, Some(_)) => DestinationRetired,
            (Some(_), None) if !a.purged.is_empty() => PurgeConflict,
            (Some(_), None) if b.retirement_protected || b.reservation_pending => Protected,
            (Some(_), None) => RetireIdentical,
        },
    }
}
async fn observe(
    cas: &mut SharedCas,
    scope: &Scope,
    key: &RefKey,
    r: Option<Reference>,
    hashes: &[String],
    retirement: Option<u64>,
) -> Result<ReplicaObservation> {
    let s = scope.key()?;
    let mut purged = Vec::new();
    let mut recovery_pending = false;
    for h in hashes {
        require_id(h)?;
        let p:Option<i64>=sqlx::query_scalar("SELECT bytes FROM cas_recovery WHERE sha256=? AND kind='retired' AND phase='completed'")
            .bind(h).fetch_optional(&mut cas.conn).await.map_err(db)?;
        if let Some(n) = p {
            purged.push(Payload {
                sha256: h.clone(),
                bytes: super::unsigned(n)?,
            });
        }
        let pending:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=? AND phase IN ('prepared','quarantined','purge_intent'))")
            .bind(h).fetch_one(&mut cas.conn).await.map_err(db)?;
        recovery_pending |= pending != 0;
    }
    let reservation_pending = cas.active_reservation(scope, key).await?.is_some();
    let retirement_protected = if let Some(at) = retirement {
        let at = number(at)?;
        let n:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_catalog_member WHERE scope=? AND namespace=? AND ref_id=?)
          OR EXISTS(SELECT 1 FROM cas_snapshot_member m JOIN cas_snapshot s ON s.scope=m.scope AND s.id=m.snapshot_id
            WHERE m.scope=? AND m.namespace=? AND m.ref_id=? AND (s.released_ms IS NULL OR s.released_ms>?))
          OR EXISTS(SELECT 1 FROM cas_lease WHERE scope=? AND namespace=? AND ref_id=? AND (released_ms IS NULL OR released_ms>?))
          OR EXISTS(SELECT 1 FROM cas_remote_transfer WHERE scope=? AND phase='active')")
            .bind(&s).bind(key.namespace.as_str()).bind(&key.id)
            .bind(&s).bind(key.namespace.as_str()).bind(&key.id).bind(at)
            .bind(&s).bind(key.namespace.as_str()).bind(&key.id).bind(at)
            .bind(&s).fetch_one(&mut cas.conn).await.map_err(db)?;
        n != 0
    } else {
        false
    };
    Ok(ReplicaObservation {
        reference: r,
        purged,
        recovery_pending,
        retirement_protected,
        reservation_pending,
    })
}
fn plan_hash(p: &ReplicationPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-replication-review-v1",
        &p.source,
        &p.destination,
        &p.scope_sha256,
        p.observed_ms,
        &p.items,
    ))?))
}
fn nodes(
    source: &SharedCas,
    dst: &SharedCas,
    src_node: &NodeRegistry,
    dst_node: &NodeRegistry,
) -> Result<()> {
    distinct(&source.root, &dst.root)?;
    distinct(&src_node.root, &dst_node.root)?;
    distinct(&src_node.root, &dst.root)?;
    distinct(&dst_node.root, &source.root)?;
    src_node.check(source)?;
    dst_node.check(dst)?;
    if src_node.binding.node_id == dst_node.binding.node_id {
        return Err(Error::Scope);
    }
    Ok(())
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub enum ReplicaDestination {
    Missing,
    AlreadyPresent,
}
fn replica_key(key: &RefKey) -> Result<()> {
    key.validate()?;
    match key.namespace {
        super::Namespace::Model => require_id(&key.id),
        super::Namespace::Artifact => {
            require_id(key.id.strip_prefix("manifest-").ok_or(Error::Scope)?)
        }
        _ => Err(Error::Scope),
    }
}
/// Separate local policy for explicit general-file grants. A project
/// is mandatory. Manifests keep the original model grant class.
fn general_replica_key(scope: &Scope, key: &RefKey) -> Result<()> {
    scope.key()?;
    key.validate()?;
    if scope.project.is_none() {
        return Err(Error::Scope);
    }
    match key.namespace {
        super::Namespace::Attachment | super::Namespace::Revision => Ok(()),
        super::Namespace::Artifact if !key.id.starts_with("manifest-") => Ok(()),
        _ => Err(Error::Scope),
    }
}
impl SharedCas {
    /// Platform-local path binding for an explicitly authorized data-plane
    /// grant. Not a portable node identity or a secret.
    pub fn replica_root_sha256(&self) -> String {
        root_hash(self)
    }
    pub fn check_replica_ledger_root(&self, ledger: &Path) -> Result<()> {
        crate::private_dir(ledger)?;
        distinct(&self.root, &ledger.canonicalize()?)
    }
    /// Exact model/manifest ref only. Never grant a hash-only read, revive
    /// a retired reference or clear a physical purge tombstone.
    pub async fn replica_destination(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<ReplicaDestination> {
        replica_key(key)?;
        self.replica_destination_inner(scope, key, payload, created_ms)
            .await
    }
    /// Exact project-bound file observation; caller must separately approve
    /// egress/ingress. Does not extend the legacy model-specific API.
    pub async fn general_replica_destination(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<ReplicaDestination> {
        general_replica_key(scope, key)?;
        self.replica_destination_inner(scope, key, payload, created_ms)
            .await
    }
    async fn replica_destination_inner(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<ReplicaDestination> {
        scope.key()?;
        payload.validate()?;
        number(created_ms)?;
        self.require_recovery_idle(&payload.sha256).await?;
        if self.active_reservation(scope, key).await?.is_some() {
            return Err(Error::Busy);
        }
        if let Some(r) = self.lookup(scope, key).await? {
            if r.retired_ms.is_some() || r.payload != *payload || r.created_ms != created_ms {
                return Err(Error::Stale);
            }
            let _verified = self.read_verified(scope, key).await?;
            return Ok(ReplicaDestination::AlreadyPresent);
        }
        Ok(ReplicaDestination::Missing)
    }
    pub async fn replica_source(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<super::Verified<'_>> {
        replica_key(key)?;
        self.replica_source_inner(scope, key, payload, created_ms)
            .await
    }
    pub async fn general_replica_source(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<super::Verified<'_>> {
        general_replica_key(scope, key)?;
        self.replica_source_inner(scope, key, payload, created_ms)
            .await
    }
    async fn replica_source_inner(
        &mut self,
        scope: &Scope,
        key: &RefKey,
        payload: &Payload,
        created_ms: u64,
    ) -> Result<super::Verified<'_>> {
        payload.validate()?;
        let r = self.live(scope, key).await?;
        if r.payload != *payload || r.created_ms != created_ms {
            return Err(Error::Stale);
        }
        self.read_verified(scope, key).await
    }
    /// Compare only explicitly selected keys in one exact scope. This is a
    /// bounded metadata observation, not a proof of equality of whole roots
    /// or byte integrity. No implicit enumeration of other owner scopes.
    pub async fn preview_replication(
        &mut self,
        dst: &mut SharedCas,
        src_node: &NodeRegistry,
        dst_node: &NodeRegistry,
        scope: &Scope,
        keys: &[RefKey],
        at: u64,
    ) -> Result<ReplicationPlan> {
        nodes(self, dst, src_node, dst_node)?;
        if keys.is_empty() || keys.len() > MAX_KEYS {
            return Err(Error::Limit);
        }
        number(at)?;
        if at < src_node.binding.registered_ms || at < dst_node.binding.registered_ms {
            return Err(Error::Stale);
        }
        let mut keys = keys.to_vec();
        keys.sort_by(|a, b| (a.namespace.as_str(), &a.id).cmp(&(b.namespace.as_str(), &b.id)));
        if keys.windows(2).any(|w| w[0] == w[1]) {
            return Err(Error::Exists);
        }
        let mut items = Vec::new();
        for key in keys {
            key.validate()?;
            let a = self.lookup(scope, &key).await?;
            let b = dst.lookup(scope, &key).await?;
            let mut hashes = Vec::new();
            for r in a.iter().chain(b.iter()) {
                if r.created_ms > at || r.retired_ms.is_some_and(|t| t > at || t < r.created_ms) {
                    return Err(Error::Stale);
                }
                hashes.push(r.payload.sha256.clone());
            }
            hashes.sort();
            hashes.dedup();
            let retirement = a.as_ref().and_then(|r| r.retired_ms);
            let source = observe(self, scope, &key, a, &hashes, None).await?;
            let destination = observe(dst, scope, &key, b, &hashes, retirement).await?;
            let action = classify(&source, &destination);
            items.push(ReplicationItem {
                key,
                source,
                destination,
                action,
            });
        }
        let mut p = ReplicationPlan {
            source: src_node.binding.clone(),
            destination: dst_node.binding.clone(),
            scope_sha256: digest(scope.key()?.as_bytes()),
            observed_ms: at,
            items,
            plan_sha256: String::new(),
            bytes_verified: false,
            remote_authenticated: false,
            physical_deletion_authorized: false,
            runtime_cutover_authorized: false,
        };
        p.plan_sha256 = plan_hash(&p)?;
        Ok(p)
    }
    async fn recheck_replication(
        &mut self,
        dst: &mut SharedCas,
        src_node: &NodeRegistry,
        dst_node: &NodeRegistry,
        scope: &Scope,
        expected: &ReplicationPlan,
    ) -> Result<ReplicationPlan> {
        let keys: Vec<_> = expected.items.iter().map(|i| i.key.clone()).collect();
        let fresh = self
            .preview_replication(dst, src_node, dst_node, scope, &keys, expected.observed_ms)
            .await?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        Ok(fresh)
    }
    /// Copy one selected missing live reference. Source and destination
    /// tombstones/identity are rechecked under both locks before streaming.
    /// No partial batch success ambiguity: each reviewed copy is one effect.
    pub async fn replicate_missing(
        &mut self,
        dst: &mut SharedCas,
        src_node: &NodeRegistry,
        dst_node: &NodeRegistry,
        scope: &Scope,
        expected: &ReplicationPlan,
        key: &RefKey,
        limits: Limits,
        confirmed: bool,
        progress: impl FnMut(u64) -> bool,
    ) -> Result<Receipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let p = self
            .recheck_replication(dst, src_node, dst_node, scope, expected)
            .await?;
        let i = p
            .items
            .iter()
            .find(|i| &i.key == key)
            .ok_or(Error::Missing)?;
        if i.action != ReplicationAction::CopyMissing {
            return Err(Error::State);
        }
        let plan = self.transfer_plan(scope, key).await?;
        self.copy_to(dst, scope, &plan, limits, progress).await
    }
    /// Apply only selected exact-identity logical retirements, in one
    /// SQLite transaction. Preserve original retirement timestamps, so
    /// historical comparison after restore is exact. No physical unlink.
    /// Missing tombstones, conflicts and active protections are not repaired.
    pub async fn reconcile_retirements(
        &mut self,
        dst: &mut SharedCas,
        src_node: &NodeRegistry,
        dst_node: &NodeRegistry,
        scope: &Scope,
        expected: &ReplicationPlan,
        confirmed: bool,
    ) -> Result<RetirementReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let p = self
            .recheck_replication(dst, src_node, dst_node, scope, expected)
            .await?;
        // A mixed plan must be resolved explicitly, not partially applied.
        if p.items.iter().any(|i| {
            !matches!(
                i.action,
                ReplicationAction::RetireIdentical | ReplicationAction::IdenticalRetired
            )
        }) {
            return Err(Error::State);
        }
        let s = scope.key()?;
        let mut retired = Vec::new();
        let mut tx = dst.conn.begin().await.map_err(db)?;
        for i in &p.items {
            let src = i.source.reference.as_ref().ok_or(Error::Integrity)?;
            let at = src.retired_ms.ok_or(Error::Integrity)?;
            if i.action == ReplicationAction::RetireIdentical {
                let result=sqlx::query("UPDATE cas_ref SET retired_ms=? WHERE scope=? AND namespace=? AND id=? AND sha256=? AND created_ms=? AND retired_ms IS NULL")
                    .bind(number(at)?).bind(&s).bind(i.key.namespace.as_str()).bind(&i.key.id)
                    .bind(&src.payload.sha256).bind(number(src.created_ms)?).execute(&mut *tx).await.map_err(db)?;
                if result.rows_affected() != 1 {
                    return Err(Error::Stale);
                }
            }
            retired.push(src.clone());
        }
        tx.commit().await.map_err(db)?;
        Ok(RetirementReceipt {
            plan_sha256: p.plan_sha256,
            retired,
            source_retained: true,
            physical_deletion_performed: false,
        })
    }
}
