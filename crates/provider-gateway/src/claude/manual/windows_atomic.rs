//! Windows process custody using PROC_THREAD_ATTRIBUTE_JOB_LIST at creation.
//! The API is fixture-only: no real Claude launch, credentials, or terminal.
//! JOB_LIST removes the explicit create-then-assign sequence; catastrophic
//! process-creation/crash semantics and OS containment still require native
//! validation. A retained anonymous Job is not an account sandbox.
#[cfg(test)]
use super::SpawnProof;
use super::journal::{self, Journal};
use super::os_identity::{self, ProcessState};
use super::{ProcessRef, Review};
#[cfg(test)]
use ai_domain::EvidenceId;
use windows_spawn::{Child, Job, SuspendedChild};
use std::os::windows::io::{AsHandle,AsRawHandle};
use win32job::{Job as ObservationJob,ExtendedLimitInfo};
#[cfg(test)]
use windows_spawn::{Command, CreationFlags, SpawnOptions, Stdio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Create,
    Identity,
    Correlation,
    Resume,
    Stop,
    Query,
    State,
    Membership,
    Journal(journal::Error),
}
impl From<journal::Error> for Error {
    fn from(e: journal::Error) -> Self {
        Self::Journal(e)
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Suspended,
    Running,
    StopRequested,
    StopAcknowledged,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direct {
    Alive,
    Exited,
    Unknown,
}

/// The outer Job is passed at CreateProcess time. The private nested Job
/// is assigned to the still-suspended child by its original process handle,
/// before any resume. Both kill on close; neither permits breakaway.
/// The inner Job supplies bounded OS membership samples unavailable in the
/// windows-spawn 0.1.0 Job API. No handle or arbitrary PID is exported.
pub(super) struct TrackedJob{
    outer:Job,inner:ObservationJob,root:Option<u32>,
}
impl TrackedJob{
    pub(super) fn create()->Result<Self,Error>{
        let outer=Job::create().map_err(|_|Error::Create)?;
        outer.set_kill_on_close(true).map_err(|_|Error::Create)?;
        let mut info=ExtendedLimitInfo::new();info.limit_kill_on_job_close();
        let inner=ObservationJob::create_with_limit_info(&info).map_err(|_|Error::Create)?;
        let this=Self{outer,inner,root:None};
        if !this.members()?.is_empty(){return Err(Error::Membership);}
        Ok(this)
    }
    pub(super) fn outer(&self)->&Job{&self.outer}
    pub(super) fn attach(&mut self,child:&SuspendedChild)->Result<(),Error>{
        if self.root.is_some()||child.id()==0||!self.members()?.is_empty(){return Err(Error::State);}
        // This is the original creation handle, not a process reopened by PID.
        // On any failure the caller drops the still-suspended child and
        // both jobs, never falling back to an uncontained resume.
        self.inner.assign_process(child.as_handle().as_raw_handle() as isize)
            .map_err(|_|Error::Membership)?;
        self.root=Some(child.id());
        self.require_single_root(child.id())
    }
    fn members(&self)->Result<Vec<usize>,Error>{
        let mut members=self.inner.query_process_id_list().map_err(|_|Error::Query)?;
        if members.len()>1024||members.iter().any(|id|*id==0){return Err(Error::Membership);}
        members.sort_unstable();
        if members.windows(2).any(|p|p[0]==p[1]){return Err(Error::Membership);}
        Ok(members)
    }
    pub(super) fn require_single_root(&self,pid:u32)->Result<(),Error>{
        if self.root!=Some(pid)||self.members()?.as_slice()!=[pid as usize]||
            self.members()?.as_slice()!=[pid as usize]{return Err(Error::Membership);}
        Ok(())
    }
    pub(super) fn terminate(&self)->Result<(),Error>{
        self.outer.terminate(1).map_err(|_|Error::Stop)
    }
    pub(super) fn member_count(&self)->Result<usize,Error>{Ok(self.members()?.len())}
    /// Two independent empty samples while both handles remain owned.
    /// This is live Job membership only, not a terminal or crash-release proof.
    pub(super) fn wait_empty(&self,limit:std::time::Duration)->Result<(),Error>{
        let start=std::time::Instant::now();
        let mut empty=false;
        while start.elapsed()<limit{
            let now_empty=self.member_count()?==0;
            if empty&&now_empty{return Ok(());}
            empty=now_empty;
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        Err(Error::Membership)
    }
}

/// Job remains owned after TerminateJobObject, so cancellation is separate
/// from dropping the containment handle. No public raw handle or PID attach.
/// The nested Job provides membership samples; neither direct child exit
/// nor termination ACK alone proves whole-tree release.
pub struct AtomicCustody {
    job: TrackedJob,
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
    fn create_fixture(
        review: &Review,
        journal: &mut Journal,
        evidence: EvidenceId,
    ) -> Result<Self, Error> {
        if !journal.matches_review(review)? {
            return Err(Error::Correlation);
        }
        let history = journal.lifecycle(review)?;
        if history.process.is_some() || history.stop_requested || history.resume_requested {
            return Err(Error::State);
        }
        let custody = Self::create_fixture_effect(review)?;
        journal.record_spawn(&custody.spawn_proof(evidence))?;
        Ok(custody)
    }
    // Raw native effect, still restricted to the test harness. The supervisor
    // bridge owns the journal; it must not write duplicate lifecycle receipts.
    #[cfg(test)]
    fn create_fixture_effect(review: &Review) -> Result<Self, Error> {
        let exe = std::fs::canonicalize(std::env::current_exe().map_err(|_| Error::Create)?)
            .map_err(|_| Error::Create)?;
        if exe != review.verified.target.executable() {
            return Err(Error::Correlation);
        }
        let mut job = TrackedJob::create()?;
        let mut command = Command::new(&exe);
        command
            .args([
                "--exact",
                "claude::manual::windows_atomic::tests::fixture_child",
                "--ignored",
            ])
            .env_clear()
            .env("RUST_AI_FIXTURE", "1")
            .current_dir(review.verified.target.workspace())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = command
            .spawn_suspended_with(
                SpawnOptions::new()
                    .job(job.outer())
                    .creation_flags(CreationFlags::NO_WINDOW),
            )
            .map_err(|_| Error::Create)?;
        job.attach(&child)?;
        let sample =
            os_identity::sample_executable(child.id(), &exe).map_err(|_| Error::Identity)?;
        if sample.state == ProcessState::ZombieOrDead {
            return Err(Error::Identity);
        }
        let process = sample.process;
        Ok(Self {
            job,
            suspended: Some(child),
            running: None,
            review: review.clone(),
            process,
            phase: Phase::Suspended,
            stop_attempted: false,
        })
    }
    #[cfg(test)]
    fn spawn_proof(&self, evidence: EvidenceId) -> SpawnProof {
        SpawnProof {
            review: self.review.clone(),
            process: self.process.clone(),
            observed_target: self.review.verified.target.clone(),
            evidence,
        }
    }
    pub fn member_count(&self) -> Result<usize, Error> { self.job.member_count() }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn process(&self) -> &ProcessRef {
        &self.process
    }
    fn matches(&self, journal: &Journal) -> Result<(), Error> {
        if !journal.matches_review(&self.review)?
            || journal.lifecycle(&self.review)?.process.as_ref() != Some(&self.process)
        {
            return Err(Error::Correlation);
        }
        Ok(())
    }
    /// Fixture-only consuming transition: receipt is flushed before resume.
    /// Any ambiguous error prevents a second resume and requests termination.
    #[cfg(test)]
    fn resume_fixture(&mut self, journal: &mut Journal) -> Result<(), Error> {
        if self.phase != Phase::Suspended || self.stop_attempted {
            return Err(Error::State);
        }
        self.matches(journal)?;
        let history = journal.lifecycle(&self.review)?;
        if history.resume_requested || history.stop_requested || history.direct_child_exited {
            return Err(Error::State);
        }
        journal.record_resume(&self.review)?;
        if let Err(e) = self.resume_effect() {
            let _ = self.stop(journal);
            return Err(e);
        }
        if let Err(e) = journal.record_resume_ack(&self.review) {
            let _ = self.stop(journal);
            return Err(e.into());
        }
        self.phase = Phase::Running;
        Ok(())
    }
    #[cfg(test)]
    fn resume_effect(&mut self) -> Result<(), Error> {
        if self.phase != Phase::Suspended || self.stop_attempted {
            return Err(Error::State);
        }
        self.phase = Phase::Uncertain;
        let sample = os_identity::sample_executable(
            self.process.pid,
            self.review.verified.target.executable(),
        )
        .map_err(|_| Error::Identity)?;
        if sample.process != self.process || sample.state == ProcessState::ZombieOrDead {
            return Err(Error::Identity);
        }
        self.job.require_single_root(self.process.pid)?;
        let child = self.suspended.take().ok_or(Error::State)?;
        self.running = Some(child.resume().map_err(|_| Error::Resume)?);
        self.phase = Phase::Running;
        Ok(())
    }
    pub fn direct(&mut self) -> Result<Direct, Error> {
        if let Some(child) = &mut self.running {
            return child
                .try_wait()
                .map(|s| {
                    if s.is_some() {
                        Direct::Exited
                    } else {
                        Direct::Alive
                    }
                })
                .map_err(|_| Error::Query);
        }
        if self.suspended.is_some() {
            return match os_identity::sample(self.process.pid) {
                Ok(s) if s.process == self.process => {
                    Ok(if s.state == ProcessState::ZombieOrDead {
                        Direct::Exited
                    } else {
                        Direct::Alive
                    })
                }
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
            return if self.phase == Phase::StopAcknowledged {
                Ok(())
            } else {
                Err(Error::Stop)
            };
        }
        let persisted = self
            .matches(journal)
            .and_then(|()| journal.record_stop(&self.review).map_err(Error::from));
        self.stop_effect()?;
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
    fn stop_effect(&mut self) -> Result<(), Error> {
        if self.stop_attempted {
            return if self.phase == Phase::StopAcknowledged {
                Ok(())
            } else {
                Err(Error::Stop)
            };
        }
        self.stop_attempted = true;
        self.phase = Phase::StopRequested;
        if self.job.terminate().is_err() {
            self.phase = Phase::Uncertain;
            return Err(Error::Stop);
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
    use crate::claude::manual::{AttemptId, EpochId, Gate, Target, Verified};
    use crate::{AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use std::{
        fs,
        path::Path,
        time::{Duration, Instant},
    };
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn fixture(root: &Path) -> (Journal, Review) {
        let exe = fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let cwd = fs::canonicalize(root).unwrap();
        let owner = OwnerId::parse("fixture-owner").unwrap();
        let verified = Verified {
            target: Target::new(
                exe.clone(),
                cwd.clone(),
                "fixture".into(),
                super::super::native::binary_sha256(&exe).unwrap(),
                [2; 32],
            )
            .unwrap(),
            account: AccountSnapshot {
                key: AccountKey {
                    owner: owner.clone(),
                    provider: ProviderId::parse("claude").unwrap(),
                    account: AccountId::parse("fixture").unwrap(),
                },
                scope: Scope {
                    owner,
                    workspace: WorkspaceId::parse("fixture-workspace").unwrap(),
                    project: None,
                    conversation: ConversationId::parse("fixture-chat").unwrap(),
                },
                billing: Billing::Subscription,
                state: AccountState::Active,
                valid_until_ms: 100,
            },
            official_binary: ev("binary"),
            permitted_interactive_use: ev("terms"),
            subscription_no_extra_charge: ev("billing"),
            effective_config_review: ev("config"),
            workspace_review: ev("workspace"),
            observed_at_ms: 1,
            valid_until_ms: 80,
        };
        let mut gate = Gate::new(EpochId::parse("fixture-epoch").unwrap(), 1);
        let review = gate
            .preview(
                AttemptId::parse("fixture-attempt").unwrap(),
                verified,
                20,
                2,
            )
            .unwrap();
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
            if c.direct().unwrap() == Direct::Exited {
                return;
            }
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
        let d = tempfile::tempdir().unwrap();
        let (mut j, r) = fixture(d.path());
        let mut c = AtomicCustody::create_fixture(&r, &mut j, ev("spawn")).unwrap();
        c.stop(&mut j).unwrap();
        c.stop(&mut j).unwrap();
        assert_eq!(c.resume_fixture(&mut j), Err(Error::State));
        assert!(j.lifecycle(&r).unwrap().stop_acknowledged);
        assert!(!j.lifecycle(&r).unwrap().resume_requested);
    }
    #[test]
    fn lost_resume_receipt_keeps_original_suspended_and_blocks_duplicate_intent() {
        let d = tempfile::tempdir().unwrap();
        let (mut j, r) = fixture(d.path());
        let mut c = AtomicCustody::create_fixture(&r, &mut j, ev("spawn")).unwrap();
        j.record_resume(&r).unwrap();
        assert_eq!(c.resume_fixture(&mut j), Err(Error::State));
        c.stop(&mut j).unwrap();
        assert!(j.lifecycle(&r).unwrap().resume_requested);
        assert!(!j.lifecycle(&r).unwrap().resume_acknowledged);
    }
}

#[cfg(test)]
mod supervisor_bridge {
    //! Real native fixture through the staged supervisor. No fake production
    //! capability: isolation flags below are test attestations for null I/O.
    use super::*;
    use crate::claude::manual::host::{Platform, PreparedHost};
    use crate::claude::manual::native::{Prepared, Profile, Profiles};
    use crate::claude::manual::observed::ObservedHost;
    use crate::claude::manual::supervisor::{
        self as sup, BackendError, Isolation, Launch, Observation,
    };
    use crate::claude::manual::{AttemptId, EpochId, Handoff, Phase as GatePhase, Verified};
    use crate::{AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope};
    use ai_domain::{ConversationId, OwnerId, WorkspaceId};
    use std::{
        cell::Cell,
        fs,
        path::PathBuf,
        rc::Rc,
        time::{Duration, Instant},
    };

    struct FixturePlatform {
        now: Rc<Cell<u64>>,
        expected: Verified,
        custody: Option<AtomicCustody>,
        spawn: EvidenceId,
        resume: EvidenceId,
        isolate: EvidenceId,
    }
    impl FixturePlatform {
        fn exact(&self, prepared: &Prepared, reviewed: &Verified) -> bool {
            reviewed == &self.expected
                && prepared.target() == &reviewed.target
                && self.now.get() < reviewed.valid_until_ms
        }
    }
    impl Platform for FixturePlatform {
        fn now_ms(&self) -> u64 {
            self.now.get()
        }
        fn attest(
            &mut self,
            prepared: &Prepared,
            reviewed: &Verified,
        ) -> Result<Isolation, BackendError> {
            if !self.exact(prepared, reviewed) {
                return Err(BackendError::Unavailable);
            }
            Ok(Isolation {
                verified: reviewed.clone(),
                native_login_only: true,
                no_transcript_retention: true,
                no_model_input: true,
                no_shell_or_headless: true,
                isolated_account_config: true,
                process_tree_contained: true,
                evidence: self.isolate.clone(),
            })
        }
        fn start(
            &mut self,
            _: &Prepared,
            _: &Handoff,
            _: &Isolation,
        ) -> Result<Launch, BackendError> {
            Err(BackendError::Unavailable)
        }
        fn prepare_suspended(
            &mut self,
            prepared: &Prepared,
            handoff: &Handoff,
            _: &Isolation,
        ) -> Result<Launch, BackendError> {
            if self.custody.is_some()
                || !self.exact(prepared, &handoff.review().verified)
                || self.now.get() >= handoff.review().expires_at_ms
            {
                return Err(BackendError::Unavailable);
            }
            let custody = AtomicCustody::create_fixture_effect(handoff.review())
                .map_err(|_| BackendError::UnknownEffect)?;
            let proof = custody.spawn_proof(self.spawn.clone());
            self.custody = Some(custody);
            Ok(Launch::Spawned(proof))
        }
        fn resume_suspended(
            &mut self,
            prepared: &Prepared,
            proof: &SpawnProof,
            _: &Isolation,
        ) -> Result<SpawnProof, BackendError> {
            if !self.exact(prepared, &proof.review.verified)
                || self.now.get() >= proof.review.expires_at_ms
            {
                return Err(BackendError::Unavailable);
            }
            let c = self.custody.as_mut().ok_or(BackendError::Unavailable)?;
            if c.review != proof.review
                || c.process != proof.process
                || proof.evidence != self.spawn
            {
                return Err(BackendError::UnknownEffect);
            }
            c.resume_effect().map_err(|_| BackendError::UnknownEffect)?;
            Ok(c.spawn_proof(self.resume.clone()))
        }
        fn observe(&mut self, review: &Review) -> Result<Observation, BackendError> {
            let c = self.custody.as_mut().ok_or(BackendError::Unavailable)?;
            if &c.review != review {
                return Err(BackendError::UnknownEffect);
            }
            match c.direct().map_err(|_| BackendError::UnknownEffect)? {
                Direct::Alive => Ok(Observation::Alive(c.process.clone())),
                Direct::Exited => Ok(Observation::DirectChildExited(c.process.clone())),
                Direct::Unknown => Ok(Observation::Unknown),
            }
        }
        fn reconcile(
            &mut self,
            _: &Review,
            _: &journal::Lifecycle,
        ) -> Result<Observation, BackendError> {
            // No job accounting query or independent terminal/tree proof.
            Ok(Observation::Unknown)
        }
        fn stop(
            &mut self,
            review: &Review,
            process: Option<&ProcessRef>,
        ) -> Result<(), BackendError> {
            let c = self.custody.as_mut().ok_or(BackendError::UnknownEffect)?;
            if &c.review != review || process.is_some_and(|p| p != &c.process) {
                return Err(BackendError::UnknownEffect);
            }
            c.stop_effect().map_err(|_| BackendError::UnknownEffect)
        }
    }
    type Supervisor = sup::Supervisor<ObservedHost<PreparedHost<FixturePlatform>>>;
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn directory(root: &std::path::Path, name: &str) -> PathBuf {
        let p = root.join(name);
        fs::create_dir(&p).unwrap();
        fs::canonicalize(p).unwrap()
    }
    fn setup() -> (
        tempfile::TempDir,
        Supervisor,
        Verified,
        Rc<Cell<u64>>,
        PathBuf,
    ) {
        let d = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(d.path()).unwrap();
        let cwd = directory(&root, "workspace");
        let home = directory(&root, "profile");
        let config = directory(&home, "config");
        let temp = directory(&home, "temp");
        let journal_path = directory(&root, "journal");
        let exe = fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let owner = OwnerId::parse("fixture-owner").unwrap();
        let key = AccountKey {
            owner: owner.clone(),
            provider: ProviderId::parse("claude").unwrap(),
            account: AccountId::parse("fixture").unwrap(),
        };
        let v = Verified {
            target: super::super::Target::new(
                exe.clone(),
                cwd,
                "fixture".into(),
                super::super::native::binary_sha256(&exe).unwrap(),
                [2; 32],
            )
            .unwrap(),
            account: AccountSnapshot {
                key: key.clone(),
                scope: Scope {
                    owner,
                    workspace: WorkspaceId::parse("workspace").unwrap(),
                    project: None,
                    conversation: ConversationId::parse("chat").unwrap(),
                },
                billing: Billing::Subscription,
                state: AccountState::Active,
                valid_until_ms: 100,
            },
            official_binary: ev("binary"),
            permitted_interactive_use: ev("terms"),
            subscription_no_extra_charge: ev("billing"),
            effective_config_review: ev("config"),
            workspace_review: ev("workspace"),
            observed_at_ms: 1,
            valid_until_ms: 80,
        };
        let mut profiles = Profiles::new();
        profiles
            .register(Profile::new(key, &home, &config, &temp).unwrap())
            .unwrap();
        let now = Rc::new(Cell::new(1));
        let platform = FixturePlatform {
            now: now.clone(),
            expected: v.clone(),
            custody: None,
            spawn: ev("native-spawn"),
            resume: ev("native-resume"),
            isolate: ev("fixture-isolation"),
        };
        let host = ObservedHost::new(PreparedHost::new(platform, profiles));
        let journal = Journal::open(&journal_path).unwrap();
        let supervisor =
            sup::Supervisor::durable_staged(host, EpochId::parse("fixture").unwrap(), 1, journal)
                .unwrap();
        (d, supervisor, v, now, journal_path)
    }
    fn prepare(s: &mut Supervisor, v: Verified, now: &Cell<u64>) -> sup::Preview {
        now.set(2);
        let p = s
            .preview(AttemptId::parse("attempt").unwrap(), v, 30, 2)
            .unwrap();
        now.set(3);
        s.launch(&p, ev("confirm"), 3).unwrap();
        assert!(s.status().awaiting_resume);
        assert!(!s.status().can_accept_human_input);
        p
    }
    #[test]
    fn native_staged_supervisor_cancels_suspended_child_without_resume() {
        let (_d, mut s, v, now, journal_path) = setup();
        let p = prepare(&mut s, v, &now);
        now.set(4);
        s.stop(&p, 4).unwrap();
        assert!(!s.status().awaiting_resume);
        assert_eq!(s.resume_prepared(&p, 4), Err(sup::Error::Busy));
        let data = fs::read_to_string(journal_path.join("claude-manual.lifecycle")).unwrap();
        assert!(data.contains(" spawn ") && data.contains(" stop-ack "));
        assert!(!data.contains(" resume "));
        assert!(journal_path.join("claude-manual.pending").exists());
    }
    #[test]
    fn native_staged_supervisor_rejects_recovery_without_full_release() {
        let (_d, mut s, v, now, journal_path) = setup();
        let p = prepare(&mut s, v, &now);
        now.set(4);
        s.stop(&p, 4).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            let _ = s.tick(4);
            if s.status().direct_child_exited {
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_ne!(s.status().phase, GatePhase::Idle);
        assert!(journal_path.join("claude-manual.pending").exists());
    }
    #[test]
    fn native_staged_supervisor_records_resume_before_fixture_runs() {
        let (_d, mut s, v, now, journal_path) = setup();
        let p = prepare(&mut s, v, &now);
        now.set(4);
        // Fixture child may exit before post-resume observation; either an
        // accepted running state or conservative Unknown is legitimate.
        let result = s.resume_prepared(&p, 4);
        let data = fs::read_to_string(journal_path.join("claude-manual.lifecycle")).unwrap();
        assert!(data.contains(" resume "));
        if result.is_ok() {
            assert!(data.contains(" resume-ack "));
            assert_eq!(s.status().phase, GatePhase::Interactive);
        } else {
            assert!(!s.status().can_accept_human_input);
        }
        assert_eq!(s.resume_prepared(&p, 4), Err(sup::Error::Busy));
        assert!(journal_path.join("claude-manual.pending").exists());
    }
}
