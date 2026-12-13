//! Opt-in OS observation around a trusted host. Not a process creator,
//! sandbox or proof of terminal/tree release. The inner host retains handles.
use super::journal::{CustodyJournal, Lifecycle};
use super::live_surface::local_panel::{LocalAction, LocalResult};
use super::os_identity::{self, Comparison, ProcessState, Sample};
use super::supervisor::{BackendError, Host, Isolation, Launch, Observation};
use super::terminal_access::{self as terminal, Binding};
use super::{Handoff, ProcessRef, Review, SpawnProof, Verified};

/// This wrapper refuses to publish a successful spawn or live observation
/// without an exact native identity sample. Failed spawn checks retain
/// uncertainty; inner host must own the physical effect and its cleanup.
pub struct ObservedHost<H: Host> {
    inner: H,
}
impl<H: Host> ObservedHost<H> {
    pub fn new(inner: H) -> Self {
        Self { inner }
    }
}
fn live(sample: &Sample, expected: &ProcessRef) -> bool {
    &sample.process == expected && sample.state != ProcessState::ZombieOrDead
}
fn checked_live(review: &Review, process: &ProcessRef) -> bool {
    matches!(os_identity::sample_executable(process.pid, review.verified.target.executable()),
        Ok(s) if live(&s, process))
}
/// OS evidence is a negative gate only: even a dead/reused/missing PID does
/// not establish full tree release. Errors are unknown, not absence.
fn may_consider_release(expected: &ProcessRef) -> bool {
    matches!(
        os_identity::compare(expected),
        Ok(Comparison::Different | Comparison::NotObserved)
            | Ok(Comparison::Same(Sample {
                state: ProcessState::ZombieOrDead,
                ..
            }))
    )
}
impl<H: Host> Host for ObservedHost<H> {
    fn inspect(&mut self, reviewed: &Verified) -> Result<Isolation, BackendError> {
        self.inner.inspect(reviewed)
    }
    fn launch(&mut self, handoff: &Handoff, isolation: &Isolation) -> Result<Launch, BackendError> {
        match self.inner.launch(handoff, isolation)? {
            Launch::Spawned(proof) => {
                if proof.review != *handoff.review()
                    || proof.observed_target != *handoff.target()
                    || !checked_live(handoff.review(), &proof.process)
                {
                    // Do not target a suspect PID. Request cleanup by exact
                    // review and owned native handles, never retry a launch.
                    let _ = self.inner.stop(handoff.review(), None);
                    return Ok(Launch::Unknown);
                }
                Ok(Launch::Spawned(proof))
            }
            other => Ok(other),
        }
    }
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        self.inner.staged_now_ms()
    }
    fn prepare_suspended(
        &mut self,
        handoff: &Handoff,
        isolation: &Isolation,
    ) -> Result<Launch, BackendError> {
        match self.inner.prepare_suspended(handoff, isolation)? {
            Launch::Spawned(p)
                if p.review != *handoff.review()
                    || p.observed_target != *handoff.target()
                    || !checked_live(handoff.review(), &p.process) =>
            {
                Ok(Launch::Unknown)
            }
            other => Ok(other),
        }
    }
    fn prepare_durable(
        &mut self,
        handoff: &Handoff,
        isolation: &Isolation,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        match self.inner.prepare_durable(handoff, isolation, custody)? {
            Launch::Spawned(p)
                if p.review != *handoff.review()
                    || p.observed_target != *handoff.target()
                    || !checked_live(handoff.review(), &p.process) =>
            {
                Ok(Launch::Unknown)
            }
            other => Ok(other),
        }
    }
    fn resume_suspended(
        &mut self,
        proof: &SpawnProof,
        isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        if !checked_live(&proof.review, &proof.process) {
            return Err(BackendError::UnknownEffect);
        }
        let ack = self.inner.resume_suspended(proof, isolation)?;
        if ack.review != proof.review
            || ack.process != proof.process
            || ack.observed_target != proof.observed_target
            || !checked_live(&ack.review, &ack.process)
        {
            return Err(BackendError::UnknownEffect);
        }
        Ok(ack)
    }
    fn terminal_status(&mut self, review: &Review) -> Result<terminal::Observation, BackendError> {
        self.inner.terminal_status(review)
    }
    fn terminal_grant(
        &mut self,
        binding: &Binding,
        until_ms: u64,
    ) -> Result<terminal::Observation, BackendError> {
        if !checked_live(&binding.review, &binding.process) {
            return Err(BackendError::UnknownEffect);
        }
        self.inner.terminal_grant(binding, until_ms)
    }
    fn terminal_revoke(&mut self, review: &Review) -> Result<(), BackendError> {
        self.inner.terminal_revoke(review)
    }
    fn local_terminal(
        &mut self,
        binding: &Binding,
        sequence: u64,
        action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        if !checked_live(&binding.review, &binding.process) {
            return Err(BackendError::UnknownEffect);
        }
        let result = self.inner.local_terminal(binding, sequence, action)?;
        if !checked_live(&binding.review, &binding.process) {
            return Err(BackendError::UnknownEffect);
        }
        Ok(result)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError> {
        match self.inner.observe(review)? {
            Observation::Alive(process) if !checked_live(review, &process) => {
                Ok(Observation::Unknown)
            }
            Observation::DirectChildExited(process) if !may_consider_release(&process) => {
                Ok(Observation::Unknown)
            }
            Observation::Released(proof)
                if proof.review != *review
                    || proof
                        .process
                        .as_ref()
                        .is_some_and(|p| !may_consider_release(p)) =>
            {
                Ok(Observation::Unknown)
            }
            other => Ok(other),
        }
    }
    fn observe_durable(
        &mut self,
        review: &Review,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        match self.inner.observe_durable(review, custody)? {
            Observation::Alive(process) if !checked_live(review, &process) => {
                Ok(Observation::Unknown)
            }
            Observation::DirectChildExited(process) if !may_consider_release(&process) => {
                Ok(Observation::Unknown)
            }
            Observation::Released(proof)
                if proof.review != *review
                    || proof
                        .process
                        .as_ref()
                        .is_some_and(|p| !may_consider_release(p)) =>
            {
                Ok(Observation::Unknown)
            }
            other => Ok(other),
        }
    }
    fn reconcile(
        &mut self,
        review: &Review,
        history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        // Reject release while the recorded original is still observed live.
        if history
            .process
            .as_ref()
            .is_some_and(|p| !may_consider_release(p))
        {
            return Ok(Observation::Unknown);
        }
        match self.inner.reconcile(review, history)? {
            Observation::Released(proof)
                if proof.review == *review
                    && history
                        .process
                        .as_ref()
                        .is_none_or(|p| proof.process.as_ref() == Some(p))
                    && proof.process.as_ref().is_none_or(may_consider_release) =>
            {
                Ok(Observation::Released(proof))
            }
            _ => Ok(Observation::Unknown),
        }
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError> {
        // The inner host MUST stop owned handles, not open a bare PID. If
        // identity cannot be verified pass no PID (review-scoped cleanup).
        let checked =
            process.filter(|p| matches!(os_identity::compare(p), Ok(Comparison::Same(_))));
        self.inner.stop(review, checked)
    }
}
