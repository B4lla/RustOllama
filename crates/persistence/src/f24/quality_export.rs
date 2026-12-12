//! Owner-authorized read/export of one completed local Layer quality artifact.
//! The existing SQL history and scoped RAW object select the exact digest;
//! no path, arbitrary CAS key, remote assertion or caller-supplied receipt.
use super::{CasScope, Digest, Error as MetadataError, Instance, ProjectId, runner, trial};
use ai_performance::experiments::campaign::{Kind, provenance, collector::Raw, codec};
use ai_runtime_llamacpp::rpc_store::{self, RunStore, f24::{RecoveryKey, linux_cgroup::launcher::quality::Artifact}};
use std::marker::PhantomData;

#[derive(Debug)]
pub enum Error {
    Metadata(MetadataError),
    Trial(trial::Error),
    Store(rpc_store::Error),
    Binding,
    Unconfirmed,
}
impl From<MetadataError> for Error {
    fn from(value: MetadataError) -> Self { Self::Metadata(value) }
}
impl From<trial::Error> for Error {
    fn from(value: trial::Error) -> Self { Self::Trial(value) }
}
impl From<rpc_store::Error> for Error {
    fn from(value: rpc_store::Error) -> Self { Self::Store(value) }
}

/// Lifetime preserves the existing exclusive Instance borrow while an
/// explicit host publishes the verified artifact. Read-only export never
/// grants a new CAS reference (including a retired project/workspace).
pub struct QualityExport<'a> {
    identity: CasScope,
    reservation: Digest,
    execution: Digest,
    artifact: Artifact,
    publish: bool,
    _instance: PhantomData<&'a mut Instance>,
}
impl QualityExport<'_> {
    pub fn identity(&self) -> &CasScope { &self.identity }
    pub fn reservation(&self) -> Digest { self.reservation }
    pub fn execution(&self) -> Digest { self.execution }
    pub fn bytes(&self) -> &[u8] { self.artifact.bytes() }
    pub fn digest(&self) -> Digest { self.artifact.digest() }
    pub fn may_publish(&self) -> bool { self.publish }
}

fn key(record: &trial::Record, scope: Digest, reservation: Digest) -> Result<RecoveryKey, Error> {
    if record.state != trial::State::Finished || record.plan.scope != scope
        || record.reservation != reservation || record.plan.digest()? != reservation
        || record.plan.route()? != trial::Route::Experimental(Kind::Layer)
        || record.cleanup.is_none() || record.raw.is_none() {
        return Err(Error::Binding);
    }
    let execution = record.execution.filter(|d| *d != [0;32] && *d != reservation)
        .ok_or(Error::Binding)?;
    Ok(RecoveryKey { manifest: record.plan.manifest, step: record.plan.step, reservation,
        execution: Some(execution), job: record.plan.job, deadline: record.plan.deadline })
}
fn raw_matches(r: &trial::Record, raw: &Raw) -> bool {
    raw.receipt.step == r.plan.step && raw.actual_variant == r.plan.step.variant
        && raw.receipt.completed && raw.receipt.cleanup_confirmed && raw.receipt.quality_passed
        && raw.receipt.observed_at > 0 && raw.receipt.observed_at < r.plan.deadline
        && raw.receipt.trace != [0;32] && raw.placement_evidence != [0;32]
        && raw.quality_evidence != [0;32] && raw.committed_tokens > 0
}
fn artifact_matches(raw: &Raw, a: &Artifact) -> bool {
    a.digest() == raw.quality_evidence && codec::hash(a.bytes()) == a.digest()
        && a.trace() == raw.receipt.trace && a.placement() == raw.placement_evidence
        && a.committed_tokens() == raw.committed_tokens
        && a.observed_at() <= raw.receipt.observed_at
}

impl Instance {
    /// Historical read, including retired scopes, but no new CAS reference.
    pub async fn f24_quality_export(
        &mut self, uid: u32, project: &ProjectId, boot: Digest, review: runner::Review,
        reservation: Digest, reader: &mut impl trial::evidence::Reader,
    ) -> Result<QualityExport<'_>, Error> {
        self.f24_quality_export_inner(uid, project, boot, review, reservation, reader, false).await
    }

    /// Explicit publication capability only for an existing live project.
    /// Keeps the Instance exclusively borrowed through external CAS I/O.
    pub async fn f24_quality_for_publication(
        &mut self, uid: u32, project: &ProjectId, boot: Digest, review: runner::Review,
        reservation: Digest, reader: &mut impl trial::evidence::Reader,
    ) -> Result<QualityExport<'_>, Error> {
        self.f24_quality_export_inner(uid, project, boot, review, reservation, reader, true).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn f24_quality_export_inner(
        &mut self, uid: u32, project: &ProjectId, boot: Digest, review: runner::Review,
        reservation: Digest, reader: &mut impl trial::evidence::Reader, publish: bool,
    ) -> Result<QualityExport<'_>, Error> {
        let identity = self.f24_cas_scope(uid, project).await?;
        if reservation == [0;32] || review.spec.manifest.key.scope != identity.digest() {
            return Err(Error::Binding);
        }
        // f24_cas_scope already required an existing binding; the live
        // check cannot create one here.
        if publish && self.f24_scope(uid, project, true).await? != identity.digest() {
            return Err(Error::Binding);
        }
        let history = self.f24_trial_history(uid, project, boot, review).await?;
        let mut matches = history.iter().filter(|r| r.reservation == reservation);
        let record = matches.next().ok_or(Error::Binding)?;
        if matches.next().is_some() { return Err(Error::Binding); }
        let key = key(record, identity.digest(), reservation)?;
        let digest = record.raw.ok_or(Error::Binding)?;
        let bytes = reader.read(identity.digest(), digest, provenance::MAX_ARTIFACT_BYTES)
            .await.ok_or(Error::Unconfirmed)?;
        if bytes.is_empty() || bytes.len() > provenance::MAX_ARTIFACT_BYTES {
            return Err(Error::Binding);
        }
        let raw = provenance::decode_raw(&bytes, digest).map_err(|_| Error::Binding)?;
        if !raw_matches(record, &raw) { return Err(Error::Binding); }
        // No await while holding the F20 admission lock. No creation of a
        // replacement run store or lock when historical custody is missing.
        let store = RunStore::open_existing_for_audit(self.instance_directory())?
            .ok_or(Error::Unconfirmed)?;
        let artifact = store.f24_local_quality(&key, raw.quality_evidence)?;
        if !artifact_matches(&raw, &artifact) { return Err(Error::Binding); }
        drop(store);
        if publish && self.f24_scope(uid, project, true).await? != identity.digest() {
            return Err(Error::Binding);
        }
        Ok(QualityExport { identity, reservation, execution: key.execution.ok_or(Error::Binding)?,
            artifact, publish, _instance: PhantomData })
    }
}
