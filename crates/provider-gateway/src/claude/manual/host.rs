//! Physical preflight composition. No default backend or uncontained fallback.
use super::{Handoff, ProcessRef, Review, Verified};
use super::native::{Prepared, Profiles};
use super::journal::Lifecycle;
use super::supervisor::{BackendError, Host, Isolation, Launch, Observation};

/// Platform owns native OS handles, native login, terminal without retention,
/// and account/containment evidence. Same monotonic time domain as supervisor.
/// No arbitrary argv/env, credential, prompt or transcript interfaces.
pub trait Platform {
    fn now_ms(&self) -> u64;
    fn attest(&mut self, prepared: &Prepared, reviewed: &Verified) -> Result<Isolation, BackendError>;
    /// Recheck native file identity immediately before creation. Clear inherited
    /// env, add only reviewed platform variables and Prepared's fixed paths.
    fn start(&mut self, prepared: &Prepared, handoff: &Handoff,
        isolation: &Isolation) -> Result<Launch, BackendError>;
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError>;
    fn reconcile(&mut self, review: &Review, _history: &Lifecycle) -> Result<Observation, BackendError> {
        self.observe(review)
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError>;
}
pub struct PreparedHost<P: Platform> {
    platform: P,
    profiles: Profiles,
    inspected: Option<(Verified, Prepared, Isolation)>,
}
impl<P: Platform> PreparedHost<P> {
    pub fn new(platform: P, profiles: Profiles) -> Self {
        Self { platform, profiles, inspected: None }
    }
    fn preflight(&mut self, reviewed: &Verified) -> Result<(Prepared, Isolation), BackendError> {
        let prepared = Prepared::verify(reviewed, &self.profiles, self.platform.now_ms())
            .map_err(|_| BackendError::Unavailable)?;
        let isolation = self.platform.attest(&prepared, reviewed)?;
        if &isolation.verified != reviewed { return Err(BackendError::Unavailable); }
        Ok((prepared, isolation))
    }
}
impl<P: Platform> Host for PreparedHost<P> {
    fn inspect(&mut self, reviewed: &Verified) -> Result<Isolation, BackendError> {
        // Full hash at each inspection is conservative lab behavior; replace
        // with pinned executable identity and measured invalidation in product.
        self.inspected = None;
        let (prepared, isolation) = self.preflight(reviewed)?;
        self.inspected = Some((reviewed.clone(), prepared, isolation.clone()));
        Ok(isolation)
    }
    fn launch(&mut self, handoff: &Handoff, isolation: &Isolation) -> Result<Launch, BackendError> {
        let (reviewed, previous, attested) = self.inspected.take().ok_or(BackendError::Unavailable)?;
        if reviewed != handoff.review().verified || &attested != isolation ||
            !isolation.valid() || !handoff.args().is_empty() {
            return Err(BackendError::Unavailable);
        }
        let (fresh, attestation) = self.preflight(&reviewed)?;
        if fresh != previous || &attestation != isolation ||
            fresh.target() != handoff.target() || !attestation.valid() ||
            self.platform.now_ms() >= handoff.review().expires_at_ms {
            return Err(BackendError::Unavailable);
        }
        self.platform.start(&fresh, handoff, &attestation)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError> {
        self.platform.observe(review)
    }
    fn reconcile(&mut self, review: &Review, history: &Lifecycle) -> Result<Observation, BackendError> {
        self.platform.reconcile(review, history)
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError> {
        self.inspected = None;
        self.platform.stop(review, process)
    }
}
