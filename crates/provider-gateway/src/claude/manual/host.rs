//! Physical preflight composition. No default backend or uncontained fallback.
use super::config_review;
use super::journal::{CustodyJournal, Lifecycle};
use super::live_surface::local_panel::{LocalAction, LocalResult};
use super::native::{Prepared, Profiles};
use super::supervisor::{BackendError, Host, Isolation, Launch, Observation};
use super::terminal_access::{self as terminal, Binding};
use super::{Handoff, ProcessRef, Review, SpawnProof, Verified};

/// Platform owns native OS handles, native login, terminal without retention,
/// and account/containment evidence. Same monotonic time domain as supervisor.
/// No arbitrary argv/env, credential, prompt or transcript interfaces.
pub trait Platform {
    fn now_ms(&self) -> u64;
    fn attest(
        &mut self,
        prepared: &Prepared,
        reviewed: &Verified,
    ) -> Result<Isolation, BackendError>;
    /// Recheck native file identity immediately before creation. Clear inherited
    /// env, add only reviewed platform variables and Prepared's fixed paths.
    fn start(
        &mut self,
        prepared: &Prepared,
        handoff: &Handoff,
        isolation: &Isolation,
    ) -> Result<Launch, BackendError>;
    fn prepare_suspended(
        &mut self,
        _prepared: &Prepared,
        _handoff: &Handoff,
        _isolation: &Isolation,
    ) -> Result<Launch, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn prepare_durable(
        &mut self,
        prepared: &Prepared,
        handoff: &Handoff,
        isolation: &Isolation,
        _custody: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        self.prepare_suspended(prepared, handoff, isolation)
    }
    fn observe_durable(
        &mut self,
        review: &Review,
        _custody: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        self.observe(review)
    }
    fn resume_suspended(
        &mut self,
        _prepared: &Prepared,
        _proof: &SpawnProof,
        _isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn terminal_status(&mut self, _review: &Review) -> Result<terminal::Observation, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn terminal_grant(
        &mut self,
        _binding: &Binding,
        _until_ms: u64,
    ) -> Result<terminal::Observation, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn terminal_revoke(&mut self, _review: &Review) -> Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
    fn local_terminal(
        &mut self,
        _binding: &Binding,
        _sequence: u64,
        _action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError>;
    fn reconcile(
        &mut self,
        review: &Review,
        _history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        self.observe(review)
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError>;
}
pub struct PreparedHost<P: Platform> {
    platform: P,
    profiles: Profiles,
    inspected: Option<(Verified, Prepared, Isolation)>,
    suspended: Option<(SpawnProof, Prepared, Isolation)>,
    config_observer: Option<Box<dyn config_review::Observer>>,
}
impl<P: Platform> PreparedHost<P> {
    pub fn new(platform: P, profiles: Profiles) -> Self {
        Self {
            platform,
            profiles,
            inspected: None,
            suspended: None,
            config_observer: None,
        }
    }
    /// Explicit opt-in; legacy lab is not a product admission path.
    pub fn with_config_observer(mut self, observer: Box<dyn config_review::Observer>) -> Self {
        self.config_observer = Some(observer);
        self
    }
    fn preflight(&mut self, reviewed: &Verified) -> Result<(Prepared, Isolation), BackendError> {
        let prepared = Prepared::verify(reviewed, &self.profiles, self.platform.now_ms())
            .map_err(|_| BackendError::Unavailable)?;
        if let Some(observer) = &mut self.config_observer {
            let (seal, live) = observer
                .current(&prepared, reviewed)
                .map_err(|_| BackendError::Unavailable)?;
            seal.verify(&prepared, reviewed, &live, self.platform.now_ms())
                .map_err(|_| BackendError::Unavailable)?;
        }
        let isolation = self.platform.attest(&prepared, reviewed)?;
        if &isolation.verified != reviewed {
            return Err(BackendError::Unavailable);
        }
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
        let (reviewed, previous, attested) =
            self.inspected.take().ok_or(BackendError::Unavailable)?;
        if reviewed != handoff.review().verified
            || &attested != isolation
            || !isolation.valid()
            || !handoff.args().is_empty()
        {
            return Err(BackendError::Unavailable);
        }
        let (fresh, attestation) = self.preflight(&reviewed)?;
        if fresh != previous
            || &attestation != isolation
            || fresh.target() != handoff.target()
            || !attestation.valid()
            || self.platform.now_ms() >= handoff.review().expires_at_ms
        {
            return Err(BackendError::Unavailable);
        }
        self.platform.start(&fresh, handoff, &attestation)
    }
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        Ok(self.platform.now_ms())
    }
    fn prepare_suspended(
        &mut self,
        handoff: &Handoff,
        isolation: &Isolation,
    ) -> Result<Launch, BackendError> {
        if self.suspended.is_some() {
            return Err(BackendError::UnknownEffect);
        }
        let (reviewed, previous, attested) =
            self.inspected.take().ok_or(BackendError::Unavailable)?;
        if reviewed != handoff.review().verified
            || &attested != isolation
            || !isolation.valid()
            || !handoff.args().is_empty()
        {
            return Err(BackendError::Unavailable);
        }
        let (fresh, attestation) = self.preflight(&reviewed)?;
        if fresh != previous
            || &attestation != isolation
            || fresh.target() != handoff.target()
            || self.platform.now_ms() >= handoff.review().expires_at_ms
        {
            return Err(BackendError::Unavailable);
        }
        let result = self
            .platform
            .prepare_suspended(&fresh, handoff, &attestation)?;
        if let Launch::Spawned(proof) = &result {
            if proof.review != *handoff.review() || proof.observed_target != *handoff.target() {
                return Err(BackendError::UnknownEffect);
            }
            self.suspended = Some((proof.clone(), fresh, attestation));
        }
        Ok(result)
    }
    fn prepare_durable(
        &mut self,
        handoff: &Handoff,
        isolation: &Isolation,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        if custody.review() != handoff.review() {
            return Err(BackendError::Unavailable);
        }
        if self.suspended.is_some() {
            return Err(BackendError::UnknownEffect);
        }
        let (reviewed, previous, attested) =
            self.inspected.take().ok_or(BackendError::Unavailable)?;
        if reviewed != handoff.review().verified
            || &attested != isolation
            || !isolation.valid()
            || !handoff.args().is_empty()
        {
            return Err(BackendError::Unavailable);
        }
        let (fresh, attestation) = self.preflight(&reviewed)?;
        if fresh != previous
            || &attestation != isolation
            || fresh.target() != handoff.target()
            || self.platform.now_ms() >= handoff.review().expires_at_ms
        {
            return Err(BackendError::Unavailable);
        }
        let result = self
            .platform
            .prepare_durable(&fresh, handoff, &attestation, custody)?;
        if let Launch::Spawned(proof) = &result {
            if proof.review != *handoff.review() || proof.observed_target != *handoff.target() {
                return Err(BackendError::UnknownEffect);
            }
            self.suspended = Some((proof.clone(), fresh, attestation));
        }
        Ok(result)
    }
    fn resume_suspended(
        &mut self,
        proof: &SpawnProof,
        isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        let (original, previous, attested) =
            self.suspended.take().ok_or(BackendError::Unavailable)?;
        if &original != proof || &attested != isolation || !isolation.valid() {
            return Err(BackendError::UnknownEffect);
        }
        let (fresh, attestation) = self.preflight(&proof.review.verified)?;
        if fresh != previous
            || &attestation != isolation
            || fresh.target() != &proof.observed_target
            || self.platform.now_ms() >= proof.review.expires_at_ms
        {
            return Err(BackendError::Unavailable);
        }
        self.platform.resume_suspended(&fresh, proof, &attestation)
    }
    fn terminal_status(&mut self, review: &Review) -> Result<terminal::Observation, BackendError> {
        self.platform.terminal_status(review)
    }
    fn terminal_grant(
        &mut self,
        binding: &Binding,
        until_ms: u64,
    ) -> Result<terminal::Observation, BackendError> {
        self.platform.terminal_grant(binding, until_ms)
    }
    fn terminal_revoke(&mut self, review: &Review) -> Result<(), BackendError> {
        self.platform.terminal_revoke(review)
    }
    fn local_terminal(
        &mut self,
        binding: &Binding,
        sequence: u64,
        action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        self.platform.local_terminal(binding, sequence, action)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError> {
        let result = self.platform.observe(review)?;
        if matches!(&result, Observation::Released(p) if &p.review == review) {
            self.suspended = None;
        }
        Ok(result)
    }
    fn observe_durable(
        &mut self,
        review: &Review,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        if custody.review() != review {
            return Err(BackendError::UnknownEffect);
        }
        let result = self.platform.observe_durable(review, custody)?;
        if matches!(&result, Observation::Released(p) if &p.review == review) {
            self.suspended = None;
        }
        Ok(result)
    }
    fn reconcile(
        &mut self,
        review: &Review,
        history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        self.platform.reconcile(review, history)
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError> {
        self.inspected = None;
        self.suspended = None;
        self.platform.stop(review, process)
    }
}
