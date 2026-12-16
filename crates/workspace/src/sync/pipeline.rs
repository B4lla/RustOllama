//! Local trusted reference pipeline; no network or remote authentication.
//! The caller owns root authorization, the daemon lifecycle and scheduling.
use super::{
    Delta, Error, Hash, Lease, Mirror, Publication, Reconciliation, Resolution, Revision, Stage,
    patch, valid,
};
use super::{
    blob_store::{Store, StoreError},
    changes::{Coordinator, Ticket},
    journal::{Journal, JournalError},
    snapshot::{
        self, SnapshotError,
        overlay::Bundle,
        source::{Capture, Source},
    },
    transfer::{MAX_CHUNK, Receiver, ingress},
};
use sha2::{Digest, Sha256};
use std::path::Path;

#[derive(Debug)]
pub enum PipelineError {
    Protocol(Error),
    Store(StoreError),
    Journal(JournalError),
    Snapshot(SnapshotError),
    MissingBlob(Hash),
}
impl From<Error> for PipelineError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
impl From<StoreError> for PipelineError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<JournalError> for PipelineError {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}
impl From<SnapshotError> for PipelineError {
    fn from(e: SnapshotError) -> Self {
        Self::Snapshot(e)
    }
}
type Result<T> = std::result::Result<T, PipelineError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub revision: Hash,
    pub reused_blobs: usize,
    pub transferred_blobs: usize,
    pub transferred_bytes: u64,
    pub unchanged: bool,
}

/// Publish a complete authorized source observation into the local mirror.
/// Use only after the caller has coordinated writers, scope and policy.
/// Time is supplied by the trusted host; this synchronous laboratory does
/// not measure elapsed I/O time or enforce an OS deadline during a call.
/// Errors after staging hide the head until explicit reconciliation.
pub fn publish_capture(
    mirror: &mut Mirror,
    store: &mut Store,
    journal: &mut Journal,
    capture: &Capture,
    staging_root: &Path,
    now: u64,
    ttl: u64,
    publication_evidence: Hash,
    authorized: bool,
) -> Result<Report> {
    publish_revision(
        mirror,
        store,
        journal,
        capture.revision(),
        capture.delta(),
        capture.unchanged(),
        |hash| capture.new_blob(capture.revision().scope(), hash),
        staging_root,
        now,
        ttl,
        publication_evidence,
        authorized,
    )
}

/// A coordinator ticket is acknowledged only after the pipeline has
/// persisted and verified the exact head. On error the ticket remains
/// active; the caller must reconcile and retry explicitly.
pub fn publish_ticket(
    coordinator: &mut Coordinator,
    ticket: &Ticket,
    source: &Source,
    mirror: &mut Mirror,
    store: &mut Store,
    journal: &mut Journal,
    staging_root: &Path,
    now: u64,
    ttl: u64,
    source_evidence: Hash,
    publication_evidence: Hash,
    authorized: bool,
    writers_coordinated: bool,
) -> Result<Report> {
    if !authorized {
        return Err(Error::Scope.into());
    }
    coordinator.advance(now)?;
    mirror.advance(now)?;
    journal.check_binding(mirror)?;
    store.check_binding(mirror)?;
    let base = mirror.head().cloned();
    let capture = coordinator.capture(
        ticket,
        source,
        base.as_ref(),
        source_evidence,
        writers_coordinated,
    )?;
    let report = publish_capture(
        mirror,
        store,
        journal,
        &capture,
        staging_root,
        now,
        ttl,
        publication_evidence,
        true,
    )?;
    coordinator.acknowledge(now, ticket, &capture, report.revision, true)?;
    Ok(report)
}

/// Apply an explicitly reviewed overlay bundle to the durable mirror head.
/// The caller authenticates the original lease and bundle; a local hash is
/// not a credential. Never edits the live source workspace. The source
/// must be updated separately under its own write authority before another
/// source capture may be published. Only the base/direct-child ancestry
/// supported by patch::plan is accepted.
pub fn publish_bundle(
    mirror: &mut Mirror,
    store: &mut Store,
    journal: &mut Journal,
    base: &Revision,
    bundle: &Bundle,
    expected_lease: &Lease,
    expected_current: Hash,
    staging_root: &Path,
    now: u64,
    ttl: u64,
    merge_evidence: Hash,
    publication_evidence: Hash,
    approved: bool,
) -> Result<Report> {
    if !approved || !valid(merge_evidence) || bundle.lease() != expected_lease {
        return Err(Error::Scope.into());
    }
    mirror.advance(now)?;
    if mirror.revoked || mirror.pending.is_some() {
        return Err(Error::State.into());
    }
    mirror.check_lease(expected_lease)?;
    let current = mirror.head().cloned().ok_or(Error::State)?;
    if current.hash() != expected_current {
        return Err(Error::Stale.into());
    }
    let patch::Plan::Ready(manifest) = bundle.plan(base, &current)? else {
        return Err(Error::Conflict.into());
    };
    if &manifest == current.manifest() {
        return publish_revision(
            mirror,
            store,
            journal,
            &current,
            None,
            true,
            |_| Ok(None),
            staging_root,
            now,
            ttl,
            publication_evidence,
            true,
        );
    }
    let next = Revision::new(
        current.scope().clone(),
        current.sequence().checked_add(1).ok_or(Error::Overflow)?,
        Some(current.hash()),
        merge_evidence,
        manifest,
    )?;
    let delta = Delta::between(&current, &next)?;
    publish_revision(
        mirror,
        store,
        journal,
        &next,
        Some(&delta),
        false,
        |hash| bundle.changed_blob(next.scope(), hash),
        staging_root,
        now,
        ttl,
        publication_evidence,
        true,
    )
}

fn publish_revision<'a>(
    mirror: &mut Mirror,
    store: &mut Store,
    journal: &mut Journal,
    target: &Revision,
    delta: Option<&Delta>,
    unchanged: bool,
    mut get_blob: impl FnMut(Hash) -> snapshot::Result<Option<&'a [u8]>>,
    staging_root: &Path,
    now: u64,
    ttl: u64,
    publication_evidence: Hash,
    authorized: bool,
) -> Result<Report> {
    if !authorized || !valid(publication_evidence) {
        return Err(Error::Scope.into());
    }
    mirror.advance(now)?;
    if target.scope() != &mirror.scope {
        return Err(Error::Scope.into());
    }
    if mirror.revoked || mirror.pending.is_some() {
        return Err(Error::State.into());
    }
    journal.check_binding(mirror)?;
    store.check_binding(mirror)?;
    let prior = mirror.head().map(Revision::hash);
    let observed = journal.read()?.map(|o| o.revision().hash());
    if observed != prior {
        return Err(Error::Stale.into());
    }
    if unchanged {
        if prior != Some(target.hash()) || delta.is_some() {
            return Err(Error::Stale.into());
        }
        store.verify_revision(target, &mirror.node)?;
        return Ok(Report {
            revision: target.hash(),
            reused_blobs: 0,
            transferred_blobs: 0,
            transferred_bytes: 0,
            unchanged: true,
        });
    }
    let stage = mirror.stage(now, target.clone(), delta, prior.is_none(), ttl)?;
    let result = (|| {
        let mut reused = 0;
        let mut transferred = 0;
        let mut bytes_total = 0u64;
        {
            let mut sink = store.ingress(mirror, now, &stage)?;
            reused += ingress::reuse(mirror, now, &stage, &mut sink)?;
            for (hash, size) in mirror.missing(&stage)? {
                let bytes = get_blob(hash)?.ok_or(PipelineError::MissingBlob(hash))?;
                if bytes.len() as u64 != size {
                    return Err(Error::Evidence.into());
                }
                let mut receiver = Receiver::begin(mirror, now, stage.clone(), hash)?;
                let mut offset = 0u64;
                for chunk in bytes.chunks(MAX_CHUNK) {
                    let chunk_hash = Sha256::digest(chunk).into();
                    receiver.receive(mirror, now, &stage, offset, chunk, chunk_hash)?;
                    offset += chunk.len() as u64;
                }
                ingress::accept(mirror, now, &stage, receiver, &mut sink)?;
                transferred += 1;
                bytes_total = bytes_total.checked_add(size).ok_or(Error::Overflow)?;
            }
        }
        let mut source = store.stage_source(mirror, now, &stage)?;
        let snapshot = snapshot::prepare_stage(mirror, now, &stage, staging_root, &mut source)?;
        store.verify_revision(target, &stage.node)?;
        journal.commit(
            mirror,
            now,
            &stage,
            &snapshot,
            prior,
            publication_evidence,
            true,
        )?;
        // Clean up this scratch copy before exposing the new logical head.
        // A failure leaves the recorded head for explicit reconciliation.
        snapshot.close()?;
        mirror.publish(
            now,
            Publication {
                stage: stage.clone(),
                manifest: target.manifest().hash(),
                evidence: publication_evidence,
                committed_and_pinned: true,
            },
        )?;
        Ok(Report {
            revision: target.hash(),
            reused_blobs: reused,
            transferred_blobs: transferred,
            transferred_bytes: bytes_total,
            unchanged: false,
        })
    })();
    if result.is_err() {
        mirror.abort(&stage)?;
    }
    result
}

/// Reconcile an uncertain local publication using the recorded head and
/// actual retained bytes. Host must independently confirm scratch cleanup
/// and authorization; no cleanup or replay of a job is inferred.
pub fn reconcile(
    mirror: &mut Mirror,
    store: &Store,
    journal: &Journal,
    stage: &Stage,
    now: u64,
    evidence: Hash,
    cleanup_confirmed: bool,
    authorized: bool,
) -> Result<Resolution> {
    mirror.advance(now)?;
    if !authorized || !cleanup_confirmed || !valid(evidence) {
        return Err(Error::Evidence.into());
    }
    if mirror.uncertain_stage() != Some(stage) {
        return Err(Error::Stale.into());
    }
    journal.check_binding(mirror)?;
    store.check_binding(mirror)?;
    let pending = mirror.pending.as_ref().ok_or(Error::State)?;
    let observed = journal.read()?;
    let head = observed.as_ref().map(|o| o.revision().hash());
    let resolution = if head == Some(stage.revision) {
        let observation = observed.as_ref().ok_or(Error::State)?;
        if observation.revision() != &pending.revision || evidence == observation.evidence() {
            return Err(Error::Evidence.into());
        }
        store.verify_revision(observation.revision(), &stage.node)?;
        Resolution::Published
    } else if head == mirror.head.as_ref().map(Revision::hash) {
        if let Some(observation) = &observed {
            store.verify_revision(observation.revision(), &stage.node)?;
        }
        Resolution::NotPublished
    } else {
        return Err(Error::Stale.into());
    };
    mirror.reconcile(
        now,
        Reconciliation {
            stage: stage.clone(),
            evidence,
            resolution,
            observed_head: head,
            cleanup_confirmed,
        },
        true,
    )?;
    Ok(resolution)
}

/// Recover a recorded head into a fresh authority only after actual blob
/// verification. The host still reconciles jobs/leases and authorization.
pub fn recover(
    mirror: &mut Mirror,
    store: &Store,
    journal: &Journal,
    now: u64,
    expected: Hash,
    authority_reconciled: bool,
) -> Result<Hash> {
    if !authority_reconciled {
        return Err(Error::Evidence.into());
    }
    journal.check_binding(mirror)?;
    store.check_binding(mirror)?;
    let observed = journal.read()?.ok_or(Error::State)?;
    if observed.revision().hash() != expected {
        return Err(Error::Stale.into());
    }
    store.verify_revision(observed.revision(), &mirror.node)?;
    let recovered = journal.recover_head(mirror, now, expected, true, true)?;
    Ok(recovered.revision().hash())
}

/// Prepare a clean pre-dispatch copy from the exact published journal head
/// and scoped store. A successful copy does not itself authorize a pin,
/// process launch or reservation. The caller rechecks live authority and
/// time before admitting a job and owns cleanup of the scratch directory.
pub fn prepare_job_overlay(
    mirror: &mut Mirror,
    store: &Store,
    journal: &Journal,
    now: u64,
    expected: Hash,
    staging_root: &Path,
    authorized: bool,
) -> Result<snapshot::Snapshot> {
    if !authorized {
        return Err(Error::Scope.into());
    }
    mirror.advance(now)?;
    journal.check_binding(mirror)?;
    store.check_binding(mirror)?;
    let head = mirror.head().ok_or(Error::State)?;
    let observed = journal.read()?.ok_or(Error::State)?;
    if head.hash() != expected || observed.revision() != head {
        return Err(Error::Stale.into());
    }
    let mut source = store.head_source(mirror, now, expected)?;
    Ok(snapshot::prepare_overlay(mirror, now, expected, staging_root, &mut source)?)
}

/// Explicitly prepare a separate clean copy of an already pinned revision
/// (for example for review). A historical revision needs the exact live
/// lease and retained bytes; a current head alone is not sufficient. Never
/// replays a job or restores a modified overlay. Host owns authorization,
/// fresh clock checks, resource accounting and cleanup of the extra copy.
pub fn prepare_leased_snapshot(
    mirror: &mut Mirror,
    store: &Store,
    now: u64,
    lease: &Lease,
    revision: &Revision,
    staging_root: &Path,
    authorized: bool,
) -> Result<snapshot::Snapshot> {
    if !authorized {
        return Err(Error::Scope.into());
    }
    let mut source = store.lease_source(mirror, now, lease, revision)?;
    Ok(snapshot::prepare_leased(mirror, now, lease, revision, staging_root, &mut source)?)
}
