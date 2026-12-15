//! Historical recovery is independent of the current account entitlement.
//! No process launch, session adoption, terminal input, login or IPC.
//! The caller owns a trusted OS identity and supplies physical evidence.
//! A missing/dead PID, missing socket or an expired account is not proof
//! that the original tree and terminal have been released.
use super::host::Platform;
use super::journal::{self, Journal, Lifecycle, LocalSession};
use super::observed::ObservedHost;
use super::supervisor::{self, BackendError, Host, Isolation, Launch, Observation, Supervisor};
use super::terminal_access;
use super::{EpochId, Handoff, ProcessRef, Review, Verified};
use crate::{AccountKey, Scope};
use ai_domain::OwnerId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Owner,
    NothingPending,
    Journal(journal::Error),
    Supervisor(supervisor::Error),
}

/// A deliberately recovery-only adapter. Even if a caller later obtained
/// the internal supervisor, launch and inspect could not authorize a spawn.
struct RecoveryHost<P: Platform> {
    platform: P,
}
impl<P: Platform> Host for RecoveryHost<P> {
    fn inspect(&mut self, _: &Verified) -> Result<Isolation, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn launch(&mut self, _: &Handoff, _: &Isolation) -> Result<Launch, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        Ok(self.platform.now_ms())
    }
    fn observe(&mut self, _: &Review) -> Result<Observation, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn reconcile(
        &mut self,
        review: &Review,
        history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        self.platform.reconcile(review, history)
    }
    fn terminal_status(
        &mut self,
        review: &Review,
    ) -> Result<terminal_access::Observation, BackendError> {
        self.platform.terminal_status(review)
    }
    fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
}
/// Only redacted lifecycle metadata is exposed. A reservation is never
/// converted into an active session or reused as a login receipt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub recovery_required: bool,
    pub recorded_process: bool,
    pub resume_requested: bool,
    pub group_planned: bool,
    pub group_created: bool,
    pub group_removed: bool,
    pub resume_acknowledged: bool,
    pub stop_requested: bool,
    pub stop_acknowledged: bool,
    pub direct_child_exited: bool,
}
/// Historical local correlation; never authorizes an adopted native session.
#[derive(Clone, PartialEq, Eq)]
pub struct Correlation {
    pub local: LocalSession,
    pub account: AccountKey,
    pub scope: Scope,
    pub epoch: EpochId,
    pub attempt: super::AttemptId,
}
pub struct Recovery<P: Platform> {
    supervisor: Supervisor<ObservedHost<RecoveryHost<P>>>,
    historical: Lifecycle,
    correlation: Option<Correlation>,
}
impl<P: Platform> Recovery<P> {
    pub fn open(
        journal: Journal,
        owner: &OwnerId,
        epoch: EpochId,
        platform: P,
    ) -> Result<Self, Error> {
        if !journal.pending().map_err(Error::Journal)? {
            return Err(Error::NothingPending);
        }
        let review = journal
            .saved_review()
            .map_err(Error::Journal)?
            .ok_or(Error::NothingPending)?;
        if &review.verified.account.key.owner != owner
            || &review.verified.account.scope.owner != owner
            || review.verified.account.key.provider.as_str() != "claude"
        {
            return Err(Error::Owner);
        }
        let historical = journal.lifecycle(&review).map_err(Error::Journal)?;
        let correlation = journal
            .saved_local_session()
            .map_err(Error::Journal)?
            .map(|local| Correlation {
                local,
                account: review.verified.account.key.clone(),
                scope: review.verified.account.scope.clone(),
                epoch: review.epoch.clone(),
                attempt: review.attempt.clone(),
            });
        let now = platform.now_ms();
        let host = ObservedHost::new(RecoveryHost { platform });
        let supervisor =
            Supervisor::durable_terminal(host, epoch, now, journal).map_err(Error::Supervisor)?;
        Ok(Self {
            supervisor,
            historical,
            correlation,
        })
    }
    pub fn correlation(&self) -> Option<&Correlation> {
        self.correlation.as_ref()
    }
    pub fn status(&self) -> Status {
        Status {
            recovery_required: self.supervisor.status().recovery_required,
            recorded_process: self.historical.process.is_some(),
            resume_requested: self.historical.resume_requested,
            group_planned: self.historical.group_plan.is_some(),
            group_created: self.historical.group_created.is_some(),
            group_removed: self.historical.group_removed,
            resume_acknowledged: self.historical.resume_acknowledged,
            stop_requested: self.historical.stop_requested,
            stop_acknowledged: self.historical.stop_acknowledged,
            direct_child_exited: self.historical.direct_child_exited,
        }
    }
    /// Reconcile against the exact saved review using the native host's
    /// trusted clock, OS identity observation and independent terminal proof.
    /// No current account pin is required and no admission is enabled.
    pub fn reconcile(&mut self) -> Result<(), Error> {
        self.supervisor
            .recover_saved_on_host_clock()
            .map_err(Error::Supervisor)
    }
    pub fn resolved(&self) -> bool {
        !self.supervisor.status().recovery_required
    }
}
