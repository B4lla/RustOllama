//! F04b/F19c revision protocol and logical mirror. No filesystem, network,
//! CAS, watcher, authentication or durable transaction. A trusted host must
//! verify the source snapshot and scoped CAS/physical publication receipts.
//! This is distinct from the F04 local filesystem observation manifest.
pub mod blob_store;
pub mod changes;
pub mod journal;
pub mod patch;
pub mod pipeline;
pub mod remote_tests;
pub mod snapshot;
pub mod transfer;
use sha2::{Digest as _, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};
static NEXT_MIRROR: AtomicU64 = AtomicU64::new(1);

pub type Hash = [u8; 32];
const MAX_FILES: usize = 4096;
const MAX_ROOTS: usize = 32;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_LEASES: usize = 128;
const MAX_JOBS: usize = 4096;
const MAX_TTL: u64 = 86_400_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Path,
    Conflict,
    Scope,
    Stale,
    Evidence,
    State,
    Clock,
    Revoked,
    Overflow,
}
fn valid(h: Hash) -> bool {
    h != [0; 32]
}
fn id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_be_bytes());
    h.update(data);
}

/// Logical IDs supplied by an authorized host; never absolute local paths.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub workspace: Hash,
    pub project: Hash,
    pub policy: Hash,
    pub epoch: Hash,
}
impl Scope {
    fn valid(&self) -> bool {
        [self.workspace, self.project, self.policy, self.epoch]
            .into_iter()
            .all(valid)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Path {
    pub root: String,
    pub relative: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Encoding {
    Utf8,
    Binary,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub enum LineEndings {
    Lf,
    Crlf,
    Mixed,
    None,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct File {
    pub path: Path,
    pub sha256: Hash,
    pub bytes: u64,
    pub executable: bool,
    pub encoding: Encoding,
    pub line_endings: LineEndings,
}
fn check_path(p: &Path) -> Result<(), Error> {
    // Conservative portable subset, not a proof of containment. Reject
    // Unicode aliases until platform-specific handling is implemented.
    if !id(&p.root) || super::segments(&p.root).is_err() || !p.relative.is_ascii() {
        return Err(Error::Path);
    }
    let parts = super::segments(&p.relative).map_err(|_| Error::Path)?;
    if parts.len() > 64
        || parts.iter().any(|name| {
            let n = name.to_ascii_lowercase();
            matches!(
                n.as_str(),
                "id_rsa"
                    | "id_ed25519"
                    | "id_ecdsa"
                    | "auth.json"
                    | "credentials.json"
                    | "secrets.json"
            )
        })
    {
        return Err(Error::Path);
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifest {
    roots: Vec<String>,
    files: BTreeMap<Path, File>,
    total: u64,
    hash: Hash,
}
impl Manifest {
    /// Host must supply a coherent, complete eligible-file observation;
    /// never infer a deletion from a partial rescan or unreadable file.
    pub fn new(mut roots: Vec<String>, files: Vec<File>, complete: bool) -> Result<Self, Error> {
        if !complete {
            return Err(Error::Evidence);
        }
        if roots.is_empty() || roots.len() > MAX_ROOTS || files.len() > MAX_FILES {
            return Err(Error::Limit);
        }
        roots.sort();
        let mut folded_roots = BTreeSet::new();
        for r in &roots {
            if !id(r) || super::segments(r).is_err() || !folded_roots.insert(r.to_ascii_lowercase())
            {
                return Err(Error::Path);
            }
        }
        let mut map = BTreeMap::new();
        let mut names: BTreeMap<(String, String), String> = BTreeMap::new();
        let mut blob_sizes = BTreeMap::new();
        let mut total = 0_u64;
        for f in files {
            check_path(&f.path)?;
            if roots.binary_search(&f.path.root).is_err()
                || !valid(f.sha256)
                || f.bytes > super::MAX_FILE as u64
                || (f.encoding == Encoding::Binary && f.line_endings != LineEndings::Unknown)
            {
                return Err(Error::Invalid);
            }
            if blob_sizes
                .insert(f.sha256, f.bytes)
                .is_some_and(|n| n != f.bytes)
            {
                return Err(Error::Conflict);
            }
            total = total.checked_add(f.bytes).ok_or(Error::Overflow)?;
            if total > MAX_BYTES {
                return Err(Error::Limit);
            }
            // Check every directory prefix as well as complete paths.
            // src/A/x and src/a/y cannot be aliases on a receiver.
            for end in f
                .path
                .relative
                .match_indices('/')
                .map(|(i, _)| i)
                .chain(std::iter::once(f.path.relative.len()))
            {
                let prefix = &f.path.relative[..end];
                let key = (f.path.root.clone(), prefix.to_ascii_lowercase());
                if names
                    .insert(key, prefix.to_owned())
                    .is_some_and(|p| p != prefix)
                {
                    return Err(Error::Path);
                }
            }
            if map.insert(f.path.clone(), f).is_some() {
                return Err(Error::Conflict);
            }
        }
        for p in map.keys() {
            for (end, _) in p.relative.match_indices('/') {
                if map.contains_key(&Path {
                    root: p.root.clone(),
                    relative: p.relative[..end].to_owned(),
                }) {
                    return Err(Error::Path);
                }
            }
        }
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-sync-manifest-v1");
        field(&mut h, &(roots.len() as u64).to_be_bytes());
        for r in &roots {
            field(&mut h, r.as_bytes());
        }
        field(&mut h, &(map.len() as u64).to_be_bytes());
        for f in map.values() {
            field(&mut h, f.path.root.as_bytes());
            field(&mut h, f.path.relative.as_bytes());
            field(&mut h, &f.sha256);
            field(&mut h, &f.bytes.to_be_bytes());
            field(&mut h, &[u8::from(f.executable)]);
            field(
                &mut h,
                &[match f.encoding {
                    Encoding::Utf8 => 1,
                    Encoding::Binary => 2,
                }],
            );
            field(
                &mut h,
                &[match f.line_endings {
                    LineEndings::Lf => 1,
                    LineEndings::Crlf => 2,
                    LineEndings::Mixed => 3,
                    LineEndings::None => 4,
                    LineEndings::Unknown => 5,
                }],
            );
        }
        Ok(Self {
            roots,
            files: map,
            total,
            hash: h.finalize().into(),
        })
    }
    pub fn hash(&self) -> Hash {
        self.hash
    }
    pub fn total_bytes(&self) -> u64 {
        self.total
    }
    pub fn files(&self) -> impl Iterator<Item = &File> {
        self.files.values()
    }
    pub fn roots(&self) -> &[String] {
        &self.roots
    }
    fn blobs(&self) -> BTreeMap<Hash, u64> {
        self.files.values().map(|f| (f.sha256, f.bytes)).collect()
    }
}
/// Immutable revision reference; hash binds scope, order, predecessor,
/// source observation, and canonical manifest. Not a signed credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Revision {
    scope: Scope,
    sequence: u64,
    parent: Option<Hash>,
    source_evidence: Hash,
    manifest: Manifest,
    hash: Hash,
}
impl Revision {
    pub fn new(
        scope: Scope,
        sequence: u64,
        parent: Option<Hash>,
        source_evidence: Hash,
        manifest: Manifest,
    ) -> Result<Self, Error> {
        if !scope.valid()
            || sequence == 0
            || !valid(source_evidence)
            || (sequence == 1) != parent.is_none()
            || parent.is_some_and(|p| !valid(p))
        {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-sync-revision-v1");
        for x in [scope.workspace, scope.project, scope.policy, scope.epoch] {
            field(&mut h, &x);
        }
        field(&mut h, &sequence.to_be_bytes());
        field(&mut h, &parent.unwrap_or([0; 32]));
        field(&mut h, &source_evidence);
        field(&mut h, &manifest.hash);
        Ok(Self {
            scope,
            sequence,
            parent,
            source_evidence,
            manifest,
            hash: h.finalize().into(),
        })
    }
    pub fn hash(&self) -> Hash {
        self.hash
    }
    pub fn sequence(&self) -> u64 {
        self.sequence
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    Put { before: Option<File>, after: File },
    Remove { before: File },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Delta {
    pub base: Hash,
    pub target: Hash,
    pub changes: Vec<Change>,
}
impl Delta {
    /// Exact add/update/tombstone operations; rename is represented by
    /// remove+put, with CAS dedup of identical bytes. No Git dependency.
    pub fn between(base: &Revision, target: &Revision) -> Result<Self, Error> {
        if base.scope != target.scope || base.manifest.roots != target.manifest.roots {
            return Err(Error::Scope);
        }
        if target.parent != Some(base.hash) || base.sequence.checked_add(1) != Some(target.sequence)
        {
            return Err(Error::Stale);
        }
        let mut changes = Vec::new();
        for (p, f) in &base.manifest.files {
            if !target.manifest.files.contains_key(p) {
                changes.push(Change::Remove { before: f.clone() });
            }
        }
        for (p, f) in &target.manifest.files {
            let before = base.manifest.files.get(p);
            if before != Some(f) {
                changes.push(Change::Put {
                    before: before.cloned(),
                    after: f.clone(),
                });
            }
        }
        Ok(Self {
            base: base.hash,
            target: target.hash,
            changes,
        })
    }
    /// Recompute exact expected operations; reject missing/extra/tampered
    /// tombstones or preconditions, even if a target hash was supplied.
    pub fn check(&self, base: &Revision, target: &Revision) -> Result<(), Error> {
        if self.changes.len() > 2 * MAX_FILES {
            return Err(Error::Limit);
        }
        if *self != Self::between(base, target)? {
            return Err(Error::Conflict);
        }
        Ok(())
    }
}
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: Hash,
    pub epoch: Hash,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stage {
    pub scope: Scope,
    pub node: Node,
    pub incarnation: u64,
    pub id: u64,
    pub revision: Hash,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BlobReceipt {
    pub stage: Stage,
    pub sha256: Hash,
    pub bytes: u64,
    pub evidence: Hash,
    /// Host established CAS integrity and authorized ownership/pin within
    /// this exact scope and destination. Known hash alone is insufficient.
    pub scoped_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Publication {
    pub stage: Stage,
    pub manifest: Hash,
    pub evidence: Hash,
    /// Host verified atomic durable publication and all scoped CAS pins.
    pub committed_and_pinned: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lease {
    pub scope: Scope,
    pub node: Node,
    pub incarnation: u64,
    pub job: String,
    pub revision: Hash,
    pub sequence: u64,
    pub fence: u64,
    pub deadline_ms: u64,
    pub logical_bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pin {
    pub scope: Scope,
    pub node: Node,
    pub job: String,
    pub revision: Hash,
    pub evidence: Hash,
    pub verified_overlay_and_pin: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub lease: Lease,
    pub evidence: Hash,
    pub resources_released: bool,
}
struct Pending {
    stage: Stage,
    revision: Revision,
    verified: BTreeMap<Hash, Hash>,
    evidence: BTreeSet<Hash>,
    blobs: BTreeMap<Hash, u64>,
    uncertain: bool,
}
/// Exact post-interruption observation. NotPublished requires proof that
/// the prior head is unchanged and all staging effects are reconciled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    NotPublished,
    Published,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reconciliation {
    pub stage: Stage,
    pub evidence: Hash,
    pub resolution: Resolution,
    pub observed_head: Option<Hash>,
    pub cleanup_confirmed: bool,
}
struct Active {
    lease: Lease,
    expired: bool,
    pin_evidence: Hash,
}
/// Single trusted authority for one scope and node incarnation. Holds no
/// blob bodies. The adapter owns CAS quotas, staging and durable leases.
pub struct Mirror {
    scope: Scope,
    node: Node,
    incarnation: u64,
    now: u64,
    revoked: bool,
    head: Option<Revision>,
    pending: Option<Pending>,
    next_stage: u64,
    next_fence: u64,
    jobs: BTreeSet<String>,
    active: BTreeMap<String, Active>,
}
impl Mirror {
    pub fn new(scope: Scope, node: Node, now: u64) -> Result<Self, Error> {
        if !scope.valid() || !valid(node.id) || !valid(node.epoch) {
            return Err(Error::Invalid);
        }
        let incarnation = NEXT_MIRROR
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            scope,
            node,
            incarnation,
            now,
            revoked: false,
            head: None,
            pending: None,
            next_stage: 0,
            next_fence: 0,
            jobs: BTreeSet::new(),
            active: BTreeMap::new(),
        })
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if let Some(p) = self.pending.as_mut() {
            if now >= p.stage.deadline_ms {
                p.uncertain = true;
            }
        }
        for a in self.active.values_mut() {
            if now >= a.lease.deadline_ms {
                a.expired = true;
            }
        }
        Ok(())
    }
    pub fn head(&self) -> Option<&Revision> {
        if self.revoked || self.pending.as_ref().is_some_and(|p| p.uncertain) {
            None
        } else {
            self.head.as_ref()
        }
    }
    pub fn uncertain_stage(&self) -> Option<&Stage> {
        self.pending
            .as_ref()
            .filter(|p| p.uncertain)
            .map(|p| &p.stage)
    }
    fn deadline(&self, ttl: u64) -> Result<u64, Error> {
        if !(1..=MAX_TTL).contains(&ttl) {
            return Err(Error::Limit);
        }
        self.now.checked_add(ttl).ok_or(Error::Overflow)
    }
    /// Complete initial manifest or explicit rescan after a gap. Rescan
    /// still requires a newer revision of the same scope/policy/root set.
    /// No implicit fallback on a failed delta.
    pub fn stage(
        &mut self,
        now: u64,
        target: Revision,
        delta: Option<&Delta>,
        full_rescan_confirmed: bool,
        ttl: u64,
    ) -> Result<Stage, Error> {
        self.advance(now)?;
        if self.revoked {
            return Err(Error::Revoked);
        }
        if self.pending.is_some() {
            return Err(Error::State);
        }
        if target.scope != self.scope {
            return Err(Error::Scope);
        }
        match &self.head {
            None if delta.is_none() && full_rescan_confirmed => {}
            Some(base)
                if target.sequence > base.sequence
                    && target.manifest.roots == base.manifest.roots =>
            {
                match delta {
                    Some(d) => d.check(base, &target)?,
                    None if full_rescan_confirmed
                        && (base.sequence.checked_add(1) != Some(target.sequence)
                            || target.parent == Some(base.hash)) => {}
                    None => return Err(Error::Stale),
                }
            }
            _ => return Err(Error::Stale),
        }
        let deadline_ms = self.deadline(ttl)?;
        self.next_stage = self.next_stage.checked_add(1).ok_or(Error::Overflow)?;
        let stage = Stage {
            scope: self.scope.clone(),
            node: self.node.clone(),
            incarnation: self.incarnation,
            id: self.next_stage,
            revision: target.hash,
            deadline_ms,
        };
        let blobs = target.manifest.blobs();
        self.pending = Some(Pending {
            stage: stage.clone(),
            revision: target,
            verified: BTreeMap::new(),
            evidence: BTreeSet::new(),
            blobs,
            uncertain: false,
        });
        Ok(stage)
    }
    /// All unique target blobs, not only changed files. Adapter may use a
    /// verified scoped CAS hit rather than retransmit. No cross-project read.
    pub fn missing(&self, stage: &Stage) -> Result<Vec<(Hash, u64)>, Error> {
        let p = self
            .pending
            .as_ref()
            .filter(|p| &p.stage == stage)
            .ok_or(Error::Stale)?;
        if p.uncertain {
            return Err(Error::State);
        }
        Ok(p.blobs
            .iter()
            .filter(|(hash, _)| !p.verified.contains_key(*hash))
            .map(|(h, n)| (*h, *n))
            .collect())
    }
    pub fn observe_blob(&mut self, now: u64, r: BlobReceipt) -> Result<(), Error> {
        self.advance(now)?;
        let p = self
            .pending
            .as_mut()
            .filter(|p| p.stage == r.stage)
            .ok_or(Error::Stale)?;
        if p.uncertain {
            return Err(Error::State);
        }
        if !r.scoped_verified
            || !valid(r.evidence)
            || p.evidence.contains(&r.evidence)
            || p.blobs.get(&r.sha256) != Some(&r.bytes)
            || p.verified.contains_key(&r.sha256)
        {
            return Err(Error::Evidence);
        }
        p.evidence.insert(r.evidence);
        p.verified.insert(r.sha256, r.evidence);
        Ok(())
    }
    pub fn publish(&mut self, now: u64, r: Publication) -> Result<Hash, Error> {
        self.advance(now)?;
        if self.revoked {
            return Err(Error::Revoked);
        }
        let p = self
            .pending
            .as_ref()
            .filter(|p| p.stage == r.stage)
            .ok_or(Error::Stale)?;
        if p.uncertain {
            return Err(Error::State);
        }
        if !r.committed_and_pinned
            || !valid(r.evidence)
            || p.evidence.contains(&r.evidence)
            || r.manifest != p.revision.manifest.hash
            || !self.missing(&r.stage)?.is_empty()
        {
            return Err(Error::Evidence);
        }
        let pending = self.pending.take().ok_or(Error::State)?;
        let hash = pending.revision.hash;
        self.head = Some(pending.revision);
        Ok(hash)
    }
    /// Abort requests reconciliation; neither timeout nor cancel proves
    /// that the external publication was absent. Hide head and block stage
    /// and new pins until the exact outcome is established.
    pub fn abort(&mut self, stage: &Stage) -> Result<(), Error> {
        let p = self
            .pending
            .as_mut()
            .filter(|p| &p.stage == stage)
            .ok_or(Error::Stale)?;
        p.uncertain = true;
        Ok(())
    }
    pub fn reconcile(&mut self, now: u64, r: Reconciliation, confirmed: bool) -> Result<(), Error> {
        self.advance(now)?;
        let p = self
            .pending
            .as_ref()
            .filter(|p| p.stage == r.stage && p.uncertain)
            .ok_or(Error::Stale)?;
        if !confirmed
            || !r.cleanup_confirmed
            || !valid(r.evidence)
            || p.evidence.contains(&r.evidence)
        {
            return Err(Error::Evidence);
        }
        match r.resolution {
            Resolution::NotPublished
                if r.observed_head == self.head.as_ref().map(Revision::hash) => {}
            // Even a positive publication observation cannot invent missing
            // blob verification. Reconcile this externally if incomplete.
            Resolution::Published
                if r.observed_head == Some(p.revision.hash)
                    && p.verified.len() == p.blobs.len() => {}
            _ => return Err(Error::Evidence),
        }
        let p = self.pending.take().ok_or(Error::State)?;
        if r.resolution == Resolution::Published {
            self.head = Some(p.revision);
        }
        Ok(())
    }
    /// New jobs pin the current complete head only; existing leases remain
    /// on the old revision when live head advances. No CAS allocation here.
    pub fn pin(&mut self, now: u64, p: Pin, ttl: u64) -> Result<Lease, Error> {
        self.advance(now)?;
        if self.revoked {
            return Err(Error::Revoked);
        }
        let head = self.head().ok_or(Error::State)?;
        if p.scope != self.scope || p.node != self.node || p.revision != head.hash {
            return Err(Error::Scope);
        }
        if !p.verified_overlay_and_pin || !valid(p.evidence) || !id(&p.job) {
            return Err(Error::Evidence);
        }
        if self.jobs.contains(&p.job) {
            return Err(Error::Stale);
        }
        if self.jobs.len() >= MAX_JOBS || self.active.len() >= MAX_LEASES {
            return Err(Error::Limit);
        }
        let sequence = head.sequence;
        let logical_bytes = head.manifest.total;
        let deadline_ms = self.deadline(ttl)?;
        self.next_fence = self.next_fence.checked_add(1).ok_or(Error::Overflow)?;
        let lease = Lease {
            scope: self.scope.clone(),
            node: self.node.clone(),
            incarnation: self.incarnation,
            job: p.job,
            revision: p.revision,
            sequence,
            fence: self.next_fence,
            deadline_ms,
            logical_bytes,
        };
        self.jobs.insert(lease.job.clone());
        self.active.insert(
            lease.job.clone(),
            Active {
                lease: lease.clone(),
                expired: false,
                pin_evidence: p.evidence,
            },
        );
        Ok(lease)
    }
    pub fn check_lease(&self, lease: &Lease) -> Result<(), Error> {
        let a = self
            .active
            .get(&lease.job)
            .filter(|a| &a.lease == lease)
            .ok_or(Error::Stale)?;
        if self.revoked {
            return Err(Error::Revoked);
        }
        if a.expired {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Bind an immutable revision to an exact live lease, including an
    /// older revision retained while the current head advances.
    pub fn check_revision_lease(&self, lease: &Lease, revision: &Revision) -> Result<(), Error> {
        self.check_lease(lease)?;
        if revision.scope() != &lease.scope
            || revision.hash() != lease.revision
            || revision.sequence() != lease.sequence
            || revision.manifest().total_bytes() != lease.logical_bytes
        {
            return Err(Error::Scope);
        }
        Ok(())
    }

    /// Revocation/expiry does not unpin or claim remote deletion.
    pub fn held(&self) -> Vec<Lease> {
        self.active.values().map(|a| a.lease.clone()).collect()
    }
    pub fn stop_required(&self) -> Vec<Lease> {
        self.active
            .values()
            .filter(|a| a.expired || self.revoked)
            .map(|a| a.lease.clone())
            .collect()
    }
    /// Validate the exact release before an adapter performs irreversible
    /// cleanup. This does not release the pin or prove physical absence.
    pub fn check_release(&self, r: &Release) -> Result<(), Error> {
        let a = self
            .active
            .get(&r.lease.job)
            .filter(|a| a.lease == r.lease)
            .ok_or(Error::Stale)?;
        if !r.resources_released || !valid(r.evidence) || r.evidence == a.pin_evidence {
            return Err(Error::Evidence);
        }
        Ok(())
    }
    pub fn release(&mut self, now: u64, r: Release) -> Result<(), Error> {
        self.advance(now)?;
        self.check_release(&r)?;
        self.active.remove(&r.lease.job);
        Ok(())
    }
    pub fn revoke(&mut self) {
        self.revoked = true;
        if let Some(p) = self.pending.as_mut() {
            p.uncertain = true;
        }
        for a in self.active.values_mut() {
            a.expired = true;
        }
    }
}
