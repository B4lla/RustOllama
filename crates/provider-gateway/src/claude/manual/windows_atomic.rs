//! Windows process custody using PROC_THREAD_ATTRIBUTE_JOB_LIST at creation.
//! The API is fixture-only: no real Claude launch, credentials, or terminal.
//! JOB_LIST removes the explicit create-then-assign sequence; catastrophic
//! process-creation/crash semantics and OS containment still require native
//! validation. A retained anonymous Job is not an account sandbox.
use super::{ProcessRef, Review};
use super::journal::{self, Journal};
use super::os_identity::{self, ProcessState};
use windows_spawn::{Child, Job, SuspendedChild};
#[cfg(test)]
use windows_spawn::{Command, CreationFlags, SpawnOptions, Stdio};
#[cfg(test)]
use super::SpawnProof;
#[cfg(test)]
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Create, Identity, Correlation, Resume, Stop, Query, State, Journal(journal::Error) }
impl From<journal::Error> for Error {
    fn from(e: journal::Error) -> Self { Self::Journal(e) }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase { Suspended, Running, StopRequested, StopAcknowledged, Uncertain }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direct { Alive, Exited, Unknown }

/// Job remains owned after TerminateJobObject, so cancellation is separate
/// from dropping the containment handle. No public raw handle or PID attach.
/// The present dependency does not expose a membership/accounting query;
/// neither direct child exit nor termination ACK proves whole-tree release.
pub struct AtomicCustody {
    job: Job,
    suspended: Option<SuspendedChild>,
    running: Option<Child>,
    review: Review,
    process: ProcessRef,
    phase: Phase,
    stop_attempted: bool,
}
impl AtomicCustody {
    /// Fixture only: verified exact test harness, no arbitrary provider flags.
    /// Reserve must precede creating the child; creation passes the Job in
    /// SpawnOptions, so there is no post-creation assignment in our code.
    #[cfg(test)]
    fn create_fixture(review: &Review, journal: &mut Journal, evidence: EvidenceId)
        -> Result<Self, Error> {
        if !journal.matches_review(review)? { return Err(Error::Correlation); }
        let history = journal.lifecycle(review)?;
        if history.process.is_some() || history.stop_requested || history.resume_requested {
            return Err(Error::State);
        }
        let exe = std::fs::canonicalize(std::env::current_exe().map_err(|_| Error::Create)?)
            .map_err(|_| Error::Create)?;
        if exe != review.verified.target.executable() { return Err(Error::Correlation); }
        let job = Job::create().map_err(|_| Error::Create)?;
        job.set_kill_on_close(true).map_err(|_| Error::Create)?;
        let mut command = Command::new(&exe);
        command.args(["--exact", "claude::manual::windows_atomic::tests::fixture_child", "--ignored"])
            .env_clear().env("RUST_AI_FIXTURE", "1")
            .current_dir(review.verified.target.workspace())
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        let child = command.spawn_suspended_with(
            SpawnOptions::new().job(&job).creation_flags(CreationFlags::NO_WINDOW))
            .map_err(|_| Error::Create)?;
        let sample = os_identity::sample_executable(child.id(), &exe).map_err(|_| Error::Identity)?;
        if sample.state == ProcessState::ZombieOrDead { return Err(Error::Identity); }
        let process = sample.process;
        // The child's RAII guard terminates it on drop if this write fails.
        // On crash the reservation is still present, not proof of no-spawn.
        journal.record_spawn(&SpawnProof { review: review.clone(), process: process.clone(),
            observed_target: review.verified.target.clone(), evidence })?;
        Ok(Self { job, suspended: Some(child), running: None, review: review.clone(),
            process, phase: Phase::Suspended, stop_attempted: false })
    }
    pub fn phase(&self) -> Phase { self.phase }
    pub fn process(&self) -> &ProcessRef { &self.process }
    fn matches(&self, journal: &Journal) -> Result<(), Error> {
        if !journal.matches_review(&self.review)? ||
            journal.lifecycle(&self.review)?.process.as_ref() != Some(&self.process) {
            return Err(Error::Correlation);
        }
        Ok(())
    }
    /// Fixture-only consuming transition: receipt is flushed before resume.
    /// Any ambiguous error prevents a second resume and requests termination.
    #[cfg(test)]
    fn resume_fixture(&mut self, journal: &mut Journal) -> Result<(), Error> {
        if self.phase != Phase::Suspended || self.stop_attempted { return Err(Error::State); }
        self.matches(journal)?;
        let history = journal.lifecycle(&self.review)?;
        if history.resume_requested || history.stop_requested || history.direct_child_exited {
            return Err(Error::State);
        }
        let sample = os_identity::sample_executable(self.process.pid,
            self.review.verified.target.executable()).map_err(|_| Error::Identity)?;
        if sample.process != self.process || sample.state == ProcessState::ZombieOrDead {
            return Err(Error::Identity);
        }
        journal.record_resume(&self.review)?;
        self.phase = Phase::Uncertain;
        let child = self.suspended.take().ok_or(Error::State)?;
        match child.resume() {
            Ok(child) => self.running = Some(child),
            Err(_) => {
                let _ = self.stop(journal);
                return Err(Error::Resume);
            }
        }
        if let Err(e) = journal.record_resume_ack(&self.review) {
            let _ = self.stop(journal);
            return Err(e.into());
        }
        self.phase = Phase::Running;
        Ok(())
    }
    pub fn direct(&mut self) -> Result<Direct, Error> {
        if let Some(child) = &mut self.running {
            return child.try_wait().map(|s| if s.is_some() { Direct::Exited } else { Direct::Alive })
                .map_err(|_| Error::Query);
        }
        if self.suspended.is_some() {
            return match os_identity::sample(self.process.pid) {
                Ok(s) if s.process == self.process => Ok(if s.state == ProcessState::ZombieOrDead {
                    Direct::Exited
                } else { Direct::Alive }),
                _ => Ok(Direct::Unknown),
            };
        }
        Ok(Direct::Unknown)
    }
    /// Stop is latched before the native effect. Even failed journaling must
    /// not suppress termination of our owned Job. Keep the Job open, and
    /// never return success on a repeated unknown-effect request.
    pub fn stop(&mut self, journal: &mut Journal) -> Result<(), Error> {
        if self.stop_attempted {
            return if self.phase == Phase::StopAcknowledged { Ok(()) } else { Err(Error::Stop) };
        }
        self.stop_attempted = true;
        self.phase = Phase::StopRequested;
        let persisted = self.matches(journal).and_then(|()|
            journal.record_stop(&self.review).map_err(Error::from));
        if self.job.terminate(1).is_err() {
            self.phase = Phase::Uncertain;
            return Err(Error::Stop);
        }
        if let Err(e) = persisted {
            self.phase = Phase::Uncertain;
            return Err(e);
        }
        if let Err(e) = journal.record_stop_ack(&self.review) {
            self.phase = Phase::Uncertain;
            return Err(e.into());
        }
        self.phase = Phase::StopAcknowledged;
        Ok(())
    }
}
// No custom Drop that can falsely report release: kill-on-close is configured
// on the owned Job, and SuspendedChild also rolls back if never resumed.

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope};
    use crate::claude::manual::{AttemptId, EpochId, Gate, Target, Verified};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use std::{fs, path::Path, time::{Duration, Instant}};
    fn ev(s: &str) -> EvidenceId { EvidenceId::parse(s).unwrap() }
    fn fixture(root: &Path) -> (Journal, Review) {
        let exe = fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let cwd = fs::canonicalize(root).unwrap();
        let owner = OwnerId::parse("fixture-owner").unwrap();
        let verified = Verified {
            target: Target::new(exe.clone(), cwd.clone(), "fixture".into(),
                super::super::native::binary_sha256(&exe).unwrap(), [2;32]).unwrap(),
            account: AccountSnapshot { key: AccountKey { owner: owner.clone(),
                provider: ProviderId::parse("claude").unwrap(), account: AccountId::parse("fixture").unwrap() },
                scope: Scope { owner, workspace: WorkspaceId::parse("fixture-workspace").unwrap(),
                    project: None, conversation: ConversationId::parse("fixture-chat").unwrap() },
                billing: Billing::Subscription, state: AccountState::Active, valid_until_ms: 100 },
            official_binary: ev("binary"), permitted_interactive_use: ev("terms"),
            subscription_no_extra_charge: ev("billing"), effective_config_review: ev("config"),
            workspace_review: ev("workspace"), observed_at_ms: 1, valid_until_ms: 80,
        };
        let mut gate = Gate::new(EpochId::parse("fixture-epoch").unwrap(), 1);
        let review = gate.preview(AttemptId::parse("fixture-attempt").unwrap(), verified, 20, 2).unwrap();
        let mut journal = Journal::open(&cwd).unwrap();
        journal.reserve(&review).unwrap();
        (journal, review)
    }
    #[test]
    #[ignore = "only spawned by atomic native custody fixture"]
    fn fixture_child() {}
    fn wait(c: &mut AtomicCustody) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if c.direct().unwrap() == Direct::Exited { return; }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("direct fixture child not observed exited");
    }
    #[test]
    fn job_at_creation_persists_identity_and_resume_before_execution() {
        let d = tempfile::tempdir().unwrap();
        let (mut j, r) = fixture(d.path());
        let mut c = AtomicCustody::create_fixture(&r, &mut j, ev("spawn")).unwrap();
        assert_eq!(c.phase(), Phase::Suspended);
        assert_eq!(j.lifecycle(&r).unwrap().process.as_ref(), Some(c.process()));
        assert!(!j.lifecycle(&r).unwrap().resume_requested);
        c.resume_fixture(&mut j).unwrap();
        let history = j.lifecycle(&r).unwrap();
        assert!(history.resume_requested && history.resume_acknowledged);
        assert_eq!(c.resume_fixture(&mut j), Err(Error::State));
        wait(&mut c);
        assert!(j.pending().unwrap()); // exit is not release
        c.stop(&mut j).unwrap();
        assert_eq!(c.phase(), Phase::StopAcknowledged);
        assert!(j.pending().unwrap()); // termination ACK is not release either
    }
    #[test]
    fn stop_before_resume_retains_job_and_blocks_execution() {
        let d = tempfile::tempdir().unwrap(); let (mut j, r) = fixture(d.path());
        let mut c = AtomicCustody::create_fixture(&r, &mut j, ev("spawn")).unwrap();
        c.stop(&mut j).unwrap(); c.stop(&mut j).unwrap();
        assert_eq!(c.resume_fixture(&mut j), Err(Error::State));
        assert!(j.lifecycle(&r).unwrap().stop_acknowledged);
        assert!(!j.lifecycle(&r).unwrap().resume_requested);
    }
    #[test]
    fn lost_resume_receipt_keeps_original_suspended_and_blocks_duplicate_intent() {
        let d = tempfile::tempdir().unwrap(); let (mut j, r) = fixture(d.path());
        let mut c = AtomicCustody::create_fixture(&r, &mut j, ev("spawn")).unwrap();
        j.record_resume(&r).unwrap();
        assert_eq!(c.resume_fixture(&mut j), Err(Error::State));
        c.stop(&mut j).unwrap();
        assert!(j.lifecycle(&r).unwrap().resume_requested);
        assert!(!j.lifecycle(&r).unwrap().resume_acknowledged);
    }
}
