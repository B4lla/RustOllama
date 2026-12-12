//! Async boundary for the existing shared CAS. No new storage or trust
//! authority is created by the trial supervisor.
use super::{Error, Record, State, adapter::Ticket, provenance, Raw};
use crate::transport::Digest;
use std::future::Future;

/// Canonical receipt bytes bound to the exact active trial. This object is
/// never constructed from a caller-selected scope or path.
pub struct Object {
    scope: Digest,
    reservation: Digest,
    execution: Digest,
    digest: Digest,
    observed_at: u64,
    bytes: Vec<u8>,
}
impl Object {
    pub(super) fn new(record: &Record, ticket: Ticket, raw: &Raw, digest: Digest)
        -> Result<Self, Error>
    {
        if record.state != State::Running || record.plan.digest()? != record.reservation
            || ticket.step != record.plan.step || ticket.reservation != record.reservation
            || record.execution != Some(ticket.execution)
            || raw.receipt.step != ticket.step || raw.actual_variant != ticket.step.variant
            || !raw.receipt.cleanup_confirmed || !raw.receipt.completed || !raw.receipt.quality_passed
            || raw.receipt.observed_at >= record.plan.deadline
        {
            return Err(Error::Drift);
        }
        let bytes = provenance::encode_raw(raw).map_err(|_| Error::Corrupt)?;
        if super::codec::hash(&bytes) != digest { return Err(Error::Corrupt); }
        Ok(Self { scope: record.plan.scope, reservation: ticket.reservation,
            execution: ticket.execution, digest, observed_at: raw.receipt.observed_at, bytes })
    }
    pub fn scope(&self) -> Digest { self.scope }
    pub fn reservation(&self) -> Digest { self.reservation }
    pub fn execution(&self) -> Digest { self.execution }
    pub fn digest(&self) -> Digest { self.digest }
    pub fn observed_at(&self) -> u64 { self.observed_at }
    pub fn bytes(&self) -> &[u8] { &self.bytes }
}

/// Trusted local storage service. Persist an exact scoped reference and
/// verify the read-back bytes, not just a successful write response. Failure
/// leaves the physical reservation quarantined by the supervisor.
pub trait Store {
    fn persist<'a>(&'a mut self, object: &'a Object) -> impl Future<Output = bool> + 'a;
}

/// Compatibility for callers whose synchronous Authority already owns CAS.
/// Never used as the stored-path sink.
pub(super) struct Legacy;
impl Store for Legacy {
    async fn persist(&mut self, _: &Object) -> bool { false }
}

/// Bounded historical read through an owner-scoped live reference.
pub trait Reader {
    fn read(&mut self, scope: Digest, digest: Digest, max: usize)
        -> impl Future<Output = Option<Vec<u8>>> + '_;
}

pub(super) struct SyncReader<F>(pub F);
impl<F: FnMut(Digest, Digest, usize) -> Option<Vec<u8>>> Reader for SyncReader<F> {
    async fn read(&mut self, scope: Digest, digest: Digest, max: usize) -> Option<Vec<u8>> {
        (self.0)(scope, digest, max)
    }
}
