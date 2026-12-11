//! Local trusted reference pipeline; no network or remote authentication.
//! The caller owns root authorization, the daemon lifecycle and scheduling.
use super::{Error, Hash, Mirror, Publication, Resolution, Reconciliation, Revision, Stage, valid};
use super::{blob_store::{Store, StoreError}, journal::{Journal, JournalError},
    snapshot::{self, SnapshotError, source::Capture}, transfer::{Receiver, MAX_CHUNK, ingress}};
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
impl From<Error> for PipelineError { fn from(e: Error) -> Self { Self::Protocol(e) } }
impl From<StoreError> for PipelineError { fn from(e: StoreError) -> Self { Self::Store(e) } }
impl From<JournalError> for PipelineError { fn from(e: JournalError) -> Self { Self::Journal(e) } }
impl From<SnapshotError> for PipelineError { fn from(e: SnapshotError) -> Self { Self::Snapshot(e) } }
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
    mirror: &mut Mirror, store: &mut Store, journal: &mut Journal,
    capture: &Capture, staging_root: &Path, now: u64, ttl: u64,
    publication_evidence: Hash, authorized: bool,
) -> Result<Report> {
    if !authorized || !valid(publication_evidence) { return Err(Error::Scope.into()); }
    mirror.advance(now)?;
    let target = capture.revision();
    if target.scope() != &mirror.scope { return Err(Error::Scope.into()); }
    if mirror.revoked || mirror.pending.is_some() { return Err(Error::State.into()); }
    let prior = mirror.head().map(Revision::hash);
    let observed = journal.read()?.map(|o| o.revision().hash());
    if observed != prior { return Err(Error::Stale.into()); }
    if capture.unchanged() {
        if prior != Some(target.hash()) || capture.delta().is_some() { return Err(Error::Stale.into()); }
        store.verify_revision(target, &mirror.node)?;
        return Ok(Report { revision:target.hash(), reused_blobs:0, transferred_blobs:0,
            transferred_bytes:0, unchanged:true });
    }
    let stage = mirror.stage(now, target.clone(), capture.delta(), prior.is_none(), ttl)?;
    let result = (|| {
        let mut reused = 0;
        let mut transferred = 0;
        let mut bytes_total = 0u64;
        {
            let mut sink = store.ingress(mirror,now,&stage)?;
            reused += ingress::reuse(mirror,now,&stage,&mut sink)?;
            for (hash,size) in mirror.missing(&stage)? {
                let bytes = capture.new_blob(target.scope(),hash)?.ok_or(PipelineError::MissingBlob(hash))?;
                if bytes.len() as u64 != size { return Err(Error::Evidence.into()); }
                let mut receiver = Receiver::begin(mirror,now,stage.clone(),hash)?;
                let mut offset = 0u64;
                for chunk in bytes.chunks(MAX_CHUNK) {
                    let chunk_hash = Sha256::digest(chunk).into();
                    receiver.receive(mirror,now,&stage,offset,chunk,chunk_hash)?;
                    offset += chunk.len() as u64;
                }
                ingress::accept(mirror,now,&stage,receiver,&mut sink)?;
                transferred += 1;
                bytes_total = bytes_total.checked_add(size).ok_or(Error::Overflow)?;
            }
        }
        let mut source = store.stage_source(mirror,now,&stage)?;
        let snapshot = snapshot::prepare_stage(mirror,now,&stage,staging_root,&mut source)?;
        store.verify_revision(target,&stage.node)?;
        journal.commit(mirror,now,&stage,&snapshot,prior,publication_evidence,true)?;
        // Clean up this scratch copy before exposing the new logical head.
        // A failure leaves the recorded head for explicit reconciliation.
        snapshot.close()?;
        mirror.publish(now,Publication {stage:stage.clone(),manifest:target.manifest().hash(),
            evidence:publication_evidence,committed_and_pinned:true})?;
        Ok(Report {revision:target.hash(),reused_blobs:reused,transferred_blobs:transferred,
            transferred_bytes:bytes_total,unchanged:false})
    })();
    if result.is_err() { mirror.abort(&stage)?; }
    result
}

/// Reconcile an uncertain local publication using the recorded head and
/// actual retained bytes. Host must independently confirm scratch cleanup
/// and authorization; no cleanup or replay of a job is inferred.
pub fn reconcile(
    mirror: &mut Mirror, store: &Store, journal: &Journal, stage: &Stage,
    now: u64, evidence: Hash, cleanup_confirmed: bool, authorized: bool,
) -> Result<Resolution> {
    mirror.advance(now)?;
    if !authorized || !cleanup_confirmed || !valid(evidence) { return Err(Error::Evidence.into()); }
    if mirror.uncertain_stage()!=Some(stage) { return Err(Error::Stale.into()); }
    let pending = mirror.pending.as_ref().ok_or(Error::State)?;
    let observed = journal.read()?;
    let head = observed.as_ref().map(|o|o.revision().hash());
    let resolution = if head == Some(stage.revision) {
        let observation = observed.as_ref().ok_or(Error::State)?;
        if observation.revision()!=&pending.revision || evidence==observation.evidence() {
            return Err(Error::Evidence.into());
        }
        store.verify_revision(observation.revision(),&stage.node)?;
        Resolution::Published
    } else if head == mirror.head.as_ref().map(Revision::hash) {
        if let Some(observation)=&observed { store.verify_revision(observation.revision(),&stage.node)?; }
        Resolution::NotPublished
    } else { return Err(Error::Stale.into()); };
    mirror.reconcile(now,Reconciliation {stage:stage.clone(),evidence,resolution,
        observed_head:head,cleanup_confirmed},true)?;
    Ok(resolution)
}

/// Recover a recorded head into a fresh authority only after actual blob
/// verification. The host still reconciles jobs/leases and authorization.
pub fn recover(
    mirror: &mut Mirror, store: &Store, journal: &Journal, now:u64,
    expected:Hash, authority_reconciled:bool,
) -> Result<Hash> {
    if !authority_reconciled { return Err(Error::Evidence.into()); }
    let observed=journal.read()?.ok_or(Error::State)?;
    if observed.revision().hash()!=expected { return Err(Error::Stale.into()); }
    store.verify_revision(observed.revision(),&mirror.node)?;
    let recovered=journal.recover_head(mirror,now,expected,true,true)?;
    Ok(recovered.revision().hash())
}
