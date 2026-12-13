//! Serialized host-facing supervisor for a human-only Claude terminal.
//! The backend owns native handles, OS containment and authenticated evidence.
//! No backend implementation or model-driven input is provided by this module.
use super::journal::{self, CustodyJournal, Journal};
use super::live_surface::local_panel::{LocalAction, LocalResult};
use super::terminal_access::{self as terminal, Access, Binding};
use super::{
    AttemptId, Confirmation, End, EpochId, Error as GateError, Gate, Handoff, Phase, ProcessRef,
    ReleaseProof, Review, SpawnProof, Verified,
};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Gate(GateError),
    Backend,
    Isolation,
    Correlation,
    Busy,
    Clock,
    Uncertain,
    Journal(journal::Error),
    RecoveryRequired,
}
impl From<GateError> for Error {
    fn from(value: GateError) -> Self {
        Self::Gate(value)
    }
}

impl From<journal::Error> for Error {
    fn from(value: journal::Error) -> Self {
        Self::Journal(value)
    }
}

/// Explicit host proof of terminal properties. In particular a generic PTY
/// with retained raw scrollback is not an eligible backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Isolation {
    pub verified: Verified,
    pub native_login_only: bool,
    pub no_transcript_retention: bool,
    pub no_model_input: bool,
    pub no_shell_or_headless: bool,
    pub isolated_account_config: bool,
    pub process_tree_contained: bool,
    pub evidence: EvidenceId,
}
impl Isolation {
    pub(super) fn valid(&self) -> bool {
        self.native_login_only
            && self.no_transcript_retention
            && self.no_model_input
            && self.no_shell_or_headless
            && self.isolated_account_config
            && self.process_tree_contained
            && ![
                &self.verified.official_binary,
                &self.verified.permitted_interactive_use,
                &self.verified.subscription_no_extra_charge,
                &self.verified.effective_config_review,
                &self.verified.workspace_review,
            ]
            .contains(&&self.evidence)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    pub review: Review,
    pub isolation: Isolation,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Launch {
    Spawned(SpawnProof),
    /// Backend establishes that no child or terminal remains.
    Absent(ReleaseProof),
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Observation {
    Alive(ProcessRef),
    DirectChildExited(ProcessRef),
    Released(ReleaseProof),
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendError {
    Unavailable,
    UnknownEffect,
}

/// A trusted native host implements this on a dedicated worker. It must keep
/// handles and containment after ambiguous I/O, authenticate evidence and
/// independently establish no-spawn or full tree release. No methods expose
/// stdout, input, auth files, env values or provider IDs.
pub trait Host {
    fn inspect(&mut self, reviewed: &Verified) -> Result<Isolation, BackendError>;
    /// Must revalidate the exact isolation and target atomically with launch
    /// as far as the OS permits. The user supplies login within native UI.
    fn launch(&mut self, handoff: &Handoff, isolation: &Isolation) -> Result<Launch, BackendError>;
    /// Opt-in two-stage backend. Never fall back to launch() if unsupported.
    /// Returned Spawned means the process is still suspended and contained;
    /// terminal input MUST remain physically disabled.
    fn prepare_suspended(
        &mut self,
        _handoff: &Handoff,
        _isolation: &Isolation,
    ) -> Result<Launch, BackendError> {
        Err(BackendError::Unavailable)
    }
    /// Scoped custody receipts; legacy hosts retain their staged hooks.
    fn prepare_durable(
        &mut self,
        handoff: &Handoff,
        isolation: &Isolation,
        _custody: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        self.prepare_suspended(handoff, isolation)
    }
    fn observe_durable(
        &mut self,
        review: &Review,
        _custody: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        self.observe(review)
    }
    /// Resume the exact retained process once, without accepting a bare PID
    /// as ownership. Must keep human input disabled until supervisor status
    /// is Interactive and enforce fresh authorization at the actual effect.
    fn resume_suspended(
        &mut self,
        _proof: &SpawnProof,
        _isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        Err(BackendError::Unavailable)
    }
    /// Required for staged mode. Trusted monotonic time sampled after I/O.
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        Err(BackendError::Unavailable)
    }
    /// Opt-in human terminal control; no data plane. Native host must
    /// enforce expiry and disable input independently if owner is lost.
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
    /// Idempotent review-scoped input revocation (not process termination).
    /// Called even when the exact surface could not be established.
    fn terminal_revoke(&mut self, _review: &Review) -> Result<(), BackendError> {
        Err(BackendError::Unavailable)
    }
    /// Trusted local terminal gesture; not an IPC, tool, or model action.
    /// The caller must already authenticate the native event. Default deny.
    fn local_terminal(
        &mut self,
        _binding: &Binding,
        _sequence: u64,
        _action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError>;
    /// Recovery receives historical identity, never an authorization to adopt
    /// or signal that PID. Native host must verify its OS/boot/tree identity.
    fn reconcile(
        &mut self,
        review: &Review,
        _history: &journal::Lifecycle,
    ) -> Result<Observation, BackendError> {
        self.observe(review)
    }
    /// Request termination of contained process/terminal. ACK is not release.
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError>;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    NotRequested,
    Requested,
    Acknowledged,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub stop: Stop,
    pub direct_child_exited: bool,
    pub can_accept_human_input: bool,
    pub durable: bool,
    pub recovery_required: bool,
    pub awaiting_resume: bool,
    pub terminal_required: bool,
    pub terminal_access: Option<Access>,
}
struct Active {
    preview: Preview,
    process: Option<ProcessRef>,
    stop: Stop,
    direct_child_exited: bool,
    suspended: Option<SpawnProof>,
    terminal: Option<Binding>,
    terminal_access: Option<Access>,
}
/// Single owner, no exposed mutable Gate or backend. Dropping this object is
/// NOT evidence of cleanup; the host must retain durable ownership externally.
/// Call tick on a trusted monotonic clock even when the human UI is hidden.
pub struct Supervisor<H: Host> {
    gate: Gate,
    host: H,
    preview: Option<Preview>,
    active: Option<Active>,
    last_now: u64,
    journal: Option<Journal>,
    recovery_required: bool,
    storage_fault: bool,
    staged: bool,
    terminal_required: bool,
}
impl<H: Host> Supervisor<H> {
    pub fn new(host: H, epoch: EpochId, now: u64) -> Self {
        Self {
            gate: Gate::new(epoch, now),
            host,
            preview: None,
            active: None,
            last_now: now,
            journal: None,
            recovery_required: false,
            storage_fault: false,
            staged: false,
            terminal_required: false,
        }
    }
    /// Durable constructor: existing reservation blocks admission; corrupt
    /// marker fails closed. Keep the journal's exclusive lock for this worker.
    pub fn durable(host: H, epoch: EpochId, now: u64, journal: Journal) -> Result<Self, Error> {
        let recovery_required = journal.pending()?;
        let mut s = Self::new(host, epoch, now);
        s.journal = Some(journal);
        s.recovery_required = recovery_required;
        Ok(s)
    }
    /// Staged admission always requires the durable journal. A backend
    /// without staged methods cannot silently run a legacy one-step launch.
    pub fn durable_staged(
        host: H,
        epoch: EpochId,
        now: u64,
        journal: Journal,
    ) -> Result<Self, Error> {
        let sampled = host.staged_now_ms().map_err(|_| Error::Backend)?;
        if sampled < now {
            return Err(Error::Clock);
        }
        let mut s = Self::durable(host, epoch, sampled, journal)?;
        s.staged = true;
        Ok(s)
    }
    /// Strict terminal mode has no fallback to raw replay or a generic PTY.
    /// Requires durable staged launch and native surface enforcement.
    pub fn durable_terminal(
        host: H,
        epoch: EpochId,
        now: u64,
        journal: Journal,
    ) -> Result<Self, Error> {
        let mut s = Self::durable_staged(host, epoch, now, journal)?;
        s.terminal_required = true;
        Ok(s)
    }
    fn staged_clock(&mut self, floor: u64) -> Result<u64, Error> {
        let sampled = self.host.staged_now_ms().map_err(|_| Error::Backend)?;
        if sampled < floor {
            return Err(Error::Clock);
        }
        self.clock(sampled)?;
        Ok(sampled)
    }
    fn admission_ready(&mut self) -> Result<(), Error> {
        if self.recovery_required || self.storage_fault {
            return Err(Error::RecoveryRequired);
        }
        if let Some(j) = &self.journal {
            match j.pending() {
                Ok(false) => {}
                Ok(true) => {
                    if let Some(p) = self.preview.take() {
                        self.gate.withdraw(&p.review)?;
                    }
                    self.recovery_required = true;
                    return Err(Error::RecoveryRequired);
                }
                Err(e) => {
                    self.storage_fault = true;
                    return Err(e.into());
                }
            }
        }
        Ok(())
    }
    /// Read persisted historical review and independently reconcile physical release.
    /// A legacy digest-only marker requires an external original review.
    /// Recovery-only callers use the host's monotonic clock, never a value
    /// received from a client or a persisted timestamp from another boot.
    pub(super) fn recover_saved_on_host_clock(&mut self) -> Result<(), Error> {
        let now = self.host.staged_now_ms().map_err(|_| Error::Backend)?;
        self.recover_saved(now)
    }
    pub fn recover_saved(&mut self, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if !self.recovery_required || self.storage_fault || self.active.is_some() {
            return Err(Error::RecoveryRequired);
        }
        let review = self
            .journal
            .as_ref()
            .ok_or(Error::RecoveryRequired)?
            .saved_review()?
            .ok_or(Error::Correlation)?;
        self.recover(&review, now)
    }
    /// Retrieve original review from authenticated durable host storage.
    /// Independently observe physical release; no spawn, adoption or replay.
    pub fn recover(&mut self, review: &Review, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self.active.is_some()
            || self.preview.is_some()
            || self.storage_fault
            || !self.recovery_required
        {
            return Err(Error::RecoveryRequired);
        }
        let j = self.journal.as_ref().ok_or(Error::RecoveryRequired)?;
        if !j.matches_review(review)? {
            return Err(Error::Correlation);
        }
        let history = j.lifecycle(review)?;
        let proof = match self.host.reconcile(review, &history) {
            Ok(Observation::Released(proof)) => proof,
            _ => return Err(Error::Uncertain),
        };
        if &proof.review != review
            || proof.reconciliation.is_none()
            || proof.reconciliation.as_ref() == Some(&proof.evidence)
        {
            return Err(Error::Correlation);
        }
        if let Some(expected) = &history.process {
            if proof.end != End::ProcessTreeReleased || proof.process.as_ref() != Some(expected) {
                return Err(Error::Correlation);
            }
        }
        if self.terminal_required && !self.terminal_absent(&proof) {
            return Err(Error::Uncertain);
        }
        let j = self.journal.as_mut().ok_or(Error::RecoveryRequired)?;
        if let Err(e) = j.clear_after_release(&proof) {
            self.storage_fault = true;
            return Err(e.into());
        }
        self.recovery_required = false;
        Ok(())
    }
    pub(super) fn owns_preview(&self, preview: &Preview) -> bool {
        self.active.as_ref().is_some_and(|a| &a.preview == preview)
    }
    pub fn status(&self) -> Status {
        let recovery_required = self.recovery_required || self.storage_fault;
        let phase = if recovery_required {
            Phase::Uncertain
        } else {
            self.gate.phase()
        };
        let stop = self.active.as_ref().map_or(Stop::NotRequested, |a| a.stop);
        let direct_child_exited = self.active.as_ref().is_some_and(|a| a.direct_child_exited);
        let terminal_access = self.active.as_ref().and_then(|a| a.terminal_access);
        let terminal_granted = matches!(terminal_access, Some(Access::HumanOnly { until_ms }) if self.last_now < until_ms);
        Status {
            phase,
            stop,
            direct_child_exited,
            can_accept_human_input: phase == Phase::Interactive
                && stop == Stop::NotRequested
                && !direct_child_exited
                && (!self.terminal_required || terminal_granted),
            durable: self.journal.is_some(),
            recovery_required,
            awaiting_resume: phase == Phase::Starting
                && stop == Stop::NotRequested
                && !direct_child_exited
                && self.active.as_ref().is_some_and(|a| a.suspended.is_some()),
            terminal_required: self.terminal_required,
            terminal_access,
        }
    }
    fn quarantine(&mut self) {
        if let Some(a) = &self.active {
            let _ = self.gate.lost(&a.preview.review);
        }
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            if let Some(p) = self.preview.take() {
                let _ = self.gate.withdraw(&p.review);
            }
            self.quarantine();
            return Err(Error::Clock);
        }
        self.last_now = now;
        Ok(())
    }
    pub fn preview(
        &mut self,
        attempt: AttemptId,
        verified: Verified,
        expires: u64,
        now: u64,
    ) -> Result<Preview, Error> {
        self.clock(now)?;
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        self.admission_ready()?;
        if let Some(old) = self.preview.take() {
            self.gate.withdraw(&old.review)?;
        }
        let isolation = self.host.inspect(&verified).map_err(|_| Error::Backend)?;
        if !isolation.valid() || isolation.verified != verified {
            return Err(Error::Isolation);
        }
        let review = self.gate.preview(attempt, verified, expires, now)?;
        let p = Preview { review, isolation };
        self.preview = Some(p.clone());
        Ok(p)
    }
    pub fn withdraw(&mut self, preview: &Preview) -> Result<(), Error> {
        if self.preview.as_ref() != Some(preview) {
            return Err(Error::Correlation);
        }
        self.gate.withdraw(&preview.review)?;
        self.preview = None;
        Ok(())
    }
    pub fn launch(
        &mut self,
        preview: &Preview,
        confirmation: EvidenceId,
        now: u64,
    ) -> Result<(), Error> {
        self.clock(now)?;
        if self.active.is_some() {
            return Err(Error::Busy);
        }
        self.admission_ready()?;
        if self.staged {
            self.staged_clock(now)?;
        }
        if self.preview.as_ref() != Some(preview) || confirmation == preview.isolation.evidence {
            return Err(Error::Correlation);
        }
        let live = self
            .host
            .inspect(&preview.review.verified)
            .map_err(|_| Error::Backend)?;
        if !live.valid() || live != preview.isolation {
            return Err(Error::Isolation);
        }
        let now = if self.staged {
            self.staged_clock(now)?
        } else {
            now
        };
        let handoff = self.gate.confirm(
            Confirmation {
                review: preview.review.clone(),
                evidence: confirmation,
            },
            &live.verified,
            now,
        )?;
        self.preview = None;
        self.active = Some(Active {
            preview: preview.clone(),
            process: None,
            stop: Stop::NotRequested,
            direct_child_exited: false,
            suspended: None,
            terminal: None,
            terminal_access: None,
        });
        // Consume confirmation, sync reservation, then permit native effect.
        // On failed reserve, latch closed and never attempt backend launch.
        if let Some(j) = &mut self.journal {
            if let Err(e) = j.reserve(handoff.review()) {
                self.storage_fault = true;
                self.quarantine();
                return Err(e.into());
            }
        }
        if self.staged {
            return self.prepare_stage(&handoff, &live, now);
        }
        match self.host.launch(&handoff, &live) {
            Ok(Launch::Spawned(proof)) => {
                if proof.review != preview.review
                    || proof.process.pid == 0
                    || proof.process.start_identity == 0
                {
                    self.quarantine();
                    let _ = self.request_stop_inner();
                    return Err(Error::Correlation);
                }
                if let Some(a) = &mut self.active {
                    a.process = Some(proof.process.clone());
                }
                if let Some(j) = &mut self.journal {
                    if let Err(e) = j.record_spawn(&proof) {
                        self.storage_fault = true;
                        self.quarantine();
                        let _ = self.request_stop_inner();
                        return Err(e.into());
                    }
                }
                let post = self.host.inspect(&live.verified);
                // Even if inspection failed, retain the exact child and stop.
                let current = match &post {
                    Ok(p) => &p.verified,
                    Err(_) => &live.verified,
                };
                if let Err(e) = self.gate.spawned(proof, current, now) {
                    let _ = self.request_stop_inner();
                    return Err(e.into());
                }
                if !matches!(post, Ok(p) if p.valid() && p == live) {
                    let _ = self.request_stop_inner();
                    return Err(Error::Isolation);
                }
                Ok(())
            }
            Ok(Launch::Absent(proof)) if proof.end == End::NoSpawn && proof.process.is_none() => {
                self.accept_release(&proof, now)?;
                Err(Error::Backend)
            }
            _ => {
                self.quarantine();
                Err(Error::Uncertain)
            }
        }
    }
    fn fail_stage(&mut self, error: Error) -> Error {
        self.quarantine();
        let _ = self.request_stop_inner();
        error
    }
    fn prepare_stage(
        &mut self,
        handoff: &Handoff,
        live: &Isolation,
        now: u64,
    ) -> Result<(), Error> {
        // A slow journal flush must not leave a stale permission at creation.
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if let Err(e) = self.gate.revalidate(&live.verified, now) {
            return Err(self.fail_stage(e.into()));
        }
        let prepared = {
            let journal = self.journal.as_mut().ok_or(Error::RecoveryRequired)?;
            match CustodyJournal::new(journal, handoff.review()) {
                Ok(mut custody) => Ok(self.host.prepare_durable(handoff, live, &mut custody)),
                Err(error) => Err(error),
            }
        };
        let prepared = match prepared {
            Ok(result) => result,
            Err(error) => {
                self.storage_fault = true;
                return Err(self.fail_stage(error.into()));
            }
        };
        let proof = match prepared {
            Ok(Launch::Spawned(proof)) => proof,
            Ok(Launch::Absent(proof)) if proof.end == End::NoSpawn && proof.process.is_none() => {
                let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
                self.accept_release(&proof, now)?;
                return Err(Error::Backend);
            }
            _ => return Err(self.fail_stage(Error::Uncertain)),
        };
        if proof.review != *handoff.review()
            || proof.process.pid == 0
            || proof.process.start_identity == 0
        {
            return Err(self.fail_stage(Error::Correlation));
        }
        if let Some(a) = &mut self.active {
            a.process = Some(proof.process.clone());
        }
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if let Err(e) = self.gate.suspended(&proof, &live.verified, now) {
            return Err(self.fail_stage(e.into()));
        }
        let result = self
            .journal
            .as_mut()
            .ok_or(Error::RecoveryRequired)?
            .record_spawn(&proof);
        if let Err(e) = result {
            self.storage_fault = true;
            return Err(self.fail_stage(e.into()));
        }
        // The native child identity is already durable. Recheck the
        // live authorization/configuration after creation and journal I/O,
        // before reporting a suspended process ready for human interaction.
        // On drift retain custody and request stop, not another launch.
        if self.terminal_required {
            let post = match self.host.inspect(&proof.review.verified) {
                Ok(i) if i.valid() && i == *live => i,
                _ => return Err(self.fail_stage(Error::Isolation)),
            };
            let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
            if let Err(e) = self.gate.revalidate(&post.verified, now) {
                return Err(self.fail_stage(e.into()));
            }
            let binding = match self.host.terminal_status(&proof.review) {
                Ok(terminal::Observation::Bound {
                    binding,
                    access: Access::Sealed,
                }) if binding.valid(&proof.review, &proof.process)
                    && binding.surface != proof.evidence
                    && binding.surface != live.evidence =>
                {
                    binding
                }
                _ => return Err(self.fail_stage(Error::Isolation)),
            };
            if let Some(a) = &mut self.active {
                a.terminal = Some(binding);
                a.terminal_access = Some(Access::Sealed);
            }
        }
        // Keep stage proof only after its receipt is flushed.
        if let Some(a) = &mut self.active {
            a.suspended = Some(proof);
        }
        Ok(())
    }
    /// Second step for the same consumed preview, only in the live worker.
    /// This is not a Claude conversation-resume API. No recovered reservation
    /// can call this method, and no retry is permitted after intent is saved.
    pub fn resume_prepared(&mut self, preview: &Preview, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if !self.staged || !self.status().awaiting_resume {
            return Err(Error::Busy);
        }
        let a = self.active.as_ref().ok_or(Error::Correlation)?;
        if &a.preview != preview {
            return Err(Error::Correlation);
        }
        let proof = a.suspended.clone().ok_or(Error::Correlation)?;
        let history = match self
            .journal
            .as_ref()
            .ok_or(Error::RecoveryRequired)?
            .lifecycle(&proof.review)
        {
            Ok(h) => h,
            Err(e) => {
                self.storage_fault = true;
                return Err(self.fail_stage(e.into()));
            }
        };
        if history.group_removed
            || (history.group_plan.is_some() && history.group_created.is_none())
            || history.process.as_ref() != Some(&proof.process)
            || history.spawn_evidence.as_ref() != Some(&proof.evidence)
            || history.resume_requested
            || history.stop_requested
            || history.direct_child_exited
        {
            return Err(self.fail_stage(Error::Correlation));
        }
        let live = match self.host.inspect(&proof.review.verified) {
            Ok(i) if i.valid() && i == preview.isolation => i,
            _ => return Err(self.fail_stage(Error::Isolation)),
        };
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if let Err(e) = self.gate.revalidate(&live.verified, now) {
            return Err(self.fail_stage(e.into()));
        }
        if self.terminal_required && !self.terminal_sealed(&proof.review) {
            return Err(self.fail_stage(Error::Isolation));
        }
        if let Err(e) = self
            .journal
            .as_mut()
            .ok_or(Error::RecoveryRequired)?
            .record_resume(&proof.review)
        {
            self.storage_fault = true;
            return Err(self.fail_stage(e.into()));
        }
        // Consume in-memory capability before effect. A lost ACK cannot
        // cause a second native resume, even within the same incarnation.
        if let Some(a) = &mut self.active {
            a.suspended = None;
        }
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if let Err(e) = self.gate.revalidate(&live.verified, now) {
            return Err(self.fail_stage(e.into()));
        }
        let ack = match self.host.resume_suspended(&proof, &live) {
            Ok(ack)
                if ack.review == proof.review
                    && ack.process == proof.process
                    && ack.observed_target == proof.observed_target
                    && ack.evidence != proof.evidence
                    && ack.evidence != live.evidence =>
            {
                ack
            }
            _ => return Err(self.fail_stage(Error::Uncertain)),
        };
        if let Err(e) = self
            .journal
            .as_mut()
            .ok_or(Error::RecoveryRequired)?
            .record_resume_ack(&proof.review)
        {
            self.storage_fault = true;
            return Err(self.fail_stage(e.into()));
        }
        let post = match self.host.inspect(&proof.review.verified) {
            Ok(i) if i.valid() && i == live => i,
            _ => return Err(self.fail_stage(Error::Isolation)),
        };
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if self.terminal_required && !self.terminal_sealed(&proof.review) {
            return Err(self.fail_stage(Error::Isolation));
        }
        if let Err(e) = self.gate.spawned(ack, &post.verified, now) {
            return Err(self.fail_stage(e.into()));
        }
        if self.terminal_required {
            let binding = self
                .active
                .as_ref()
                .and_then(|a| a.terminal.clone())
                .ok_or(Error::Correlation)?;
            let until = post
                .verified
                .valid_until_ms
                .min(post.verified.account.valid_until_ms);
            // Gate is Interactive, but Status denies input until exact grant
            // ACK. Host enforces deadline even if this worker stalls or dies.
            if !matches!(self.host.terminal_grant(&binding, until), Ok(o) if o.granted(&binding, until))
            {
                return Err(self.fail_stage(Error::Isolation));
            }
            let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
            if now >= until {
                return Err(self.fail_stage(Error::Isolation));
            }
            if let Some(a) = &mut self.active {
                a.terminal_access = Some(Access::HumanOnly { until_ms: until });
            }
        }
        Ok(())
    }
    /// Only the current confirmed interactive preview may receive a local
    /// terminal gesture. Re-check live authorization/configuration and
    /// exact native binding before each effect. Never return terminal bytes.
    pub(super) fn local_terminal(
        &mut self,
        preview: &Preview,
        sequence: u64,
        action: LocalAction,
        now: u64,
    ) -> Result<LocalResult, Error> {
        if sequence == 0 || !action.valid() {
            return Err(Error::Correlation);
        }
        self.clock(now).map_err(|e| self.fail_stage(e))?;
        if !self.terminal_required || !self.status().can_accept_human_input {
            return Err(Error::Busy);
        }
        let (binding, until) = {
            let a = self.active.as_ref().ok_or(Error::Correlation)?;
            if &a.preview != preview {
                return Err(Error::Correlation);
            }
            match (&a.terminal, a.terminal_access) {
                (Some(b), Some(Access::HumanOnly { until_ms })) => (b.clone(), until_ms),
                _ => return Err(Error::Isolation),
            }
        };
        let live = match self.host.inspect(&preview.review.verified) {
            Ok(i) if i.valid() && i == preview.isolation => i,
            _ => return Err(self.fail_stage(Error::Isolation)),
        };
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if now >= until || self.gate.revalidate(&live.verified, now).is_err() {
            return Err(self.fail_stage(Error::Isolation));
        }
        if !matches!(self.host.terminal_status(&preview.review),Ok(o) if o.granted(&binding,until))
        {
            return Err(self.fail_stage(Error::Isolation));
        }
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if now >= until {
            return Err(self.fail_stage(Error::Isolation));
        }
        let result = match self.host.local_terminal(&binding, sequence, action) {
            Ok(result) => result,
            Err(_) => return Err(self.fail_stage(Error::Uncertain)),
        };
        let now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        if now >= until {
            return Err(self.fail_stage(Error::Uncertain));
        }
        Ok(result)
    }
    fn terminal_sealed(&mut self, review: &Review) -> bool {
        let Some(binding) = self.active.as_ref().and_then(|a| a.terminal.clone()) else {
            return false;
        };
        matches!(self.host.terminal_status(review), Ok(o) if o.sealed(&binding))
    }
    fn terminal_absent(&mut self, proof: &ReleaseProof) -> bool {
        matches!(self.host.terminal_status(&proof.review), Ok(o)
            if o.absent(&proof.review, &proof.evidence, proof.reconciliation.as_ref()))
    }
    fn accept_release(&mut self, proof: &ReleaseProof, now: u64) -> Result<(), Error> {
        let a = self.active.as_ref().ok_or(Error::Correlation)?;
        if a.preview.review != proof.review
            || proof.evidence == a.preview.isolation.evidence
            || (a.process.is_some() && proof.process != a.process)
        {
            self.quarantine();
            return Err(Error::Correlation);
        }
        // Live release requires durable removal of any planned group.
        if let Some(j) = &self.journal {
            match j.lifecycle(&proof.review) {
                Ok(h) if h.group_plan.is_some() && !h.group_removed => {
                    return Err(self.fail_stage(Error::Uncertain));
                }
                Ok(_) => {}
                Err(e) => {
                    self.storage_fault = true;
                    return Err(self.fail_stage(e.into()));
                }
            }
        }
        if self.terminal_required && !self.terminal_absent(proof) {
            return Err(self.fail_stage(Error::Uncertain));
        }
        if let Err(e) = self.gate.release(proof, now) {
            self.quarantine();
            return Err(e.into());
        }
        self.active = None;
        if let Some(j) = &mut self.journal {
            if let Err(e) = j.clear_after_release(proof) {
                self.storage_fault = true;
                return Err(e.into());
            }
        }
        Ok(())
    }
    fn request_stop_inner(&mut self) -> Result<(), Error> {
        let a = self.active.as_mut().ok_or(Error::Correlation)?;
        if a.stop != Stop::NotRequested {
            // Legacy lab retains its old idempotent API. Strict mode must
            // never turn a lost stop/revoke ACK into a successful response.
            if self.terminal_required
                && (a.stop != Stop::Acknowledged || self.gate.phase() == Phase::Uncertain)
            {
                return Err(Error::Uncertain);
            }
            return Ok(());
        }
        if self.gate.phase() != Phase::Uncertain {
            self.gate.request_stop(&a.preview.review)?;
        }
        // Latch before effect. A lost ACK never causes an automatic retry.
        a.stop = Stop::Requested;
        // Revoke native input before stop, even if terminal creation/ACK was
        // ambiguous. Failed revocation must not prevent process termination.
        a.terminal_access = None;
        let terminal_failed =
            self.terminal_required && self.host.terminal_revoke(&a.preview.review).is_err();
        // Never skip an urgent stop solely because storage failed. Latch
        // uncertainty; stop is not repeated and release still requires proof.
        if let Some(j) = &mut self.journal {
            if j.record_stop(&a.preview.review).is_err() {
                self.storage_fault = true;
            }
        }
        match self.host.stop(&a.preview.review, a.process.as_ref()) {
            Ok(()) => {
                a.stop = Stop::Acknowledged;
                if let Some(j) = &mut self.journal {
                    if j.record_stop_ack(&a.preview.review).is_err() {
                        self.storage_fault = true;
                    }
                }
                if terminal_failed {
                    self.quarantine();
                    Err(Error::Uncertain)
                } else {
                    Ok(())
                }
            }
            Err(_) => {
                a.stop = Stop::Unknown;
                self.quarantine();
                Err(Error::Uncertain)
            }
        }
    }
    pub fn stop(&mut self, preview: &Preview, now: u64) -> Result<(), Error> {
        if self.active.as_ref().map(|a| &a.preview) != Some(preview) {
            return Err(Error::Correlation);
        }
        if let Err(e) = self.clock(now) {
            // Clock failure must not block owned-handle emergency cleanup.
            let _ = self.request_stop_inner();
            return Err(e);
        }
        self.request_stop_inner()
    }
    /// Revocation, expiry or changed configuration stops new input; a direct
    /// exit alone still retains ownership and cannot open another account.
    pub fn tick(&mut self, now: u64) -> Result<Status, Error> {
        if let Err(e) = self.clock(now) {
            if self.active.is_some() {
                let _ = self.request_stop_inner();
            }
            return Err(e);
        }
        let Some(a) = &self.active else {
            return Ok(self.status());
        };
        let p = a.preview.clone();
        let mut now = if self.staged {
            self.staged_clock(now).map_err(|e| self.fail_stage(e))?
        } else {
            now
        };
        if let Some(j) = &self.journal {
            if !matches!(j.lifecycle(&p.review), Ok(_)) {
                self.storage_fault = true;
                self.quarantine();
                let _ = self.request_stop_inner();
                // Continue observing owned native effects even when storage is
                // corrupt; admission stays latched closed until external repair.
            }
        }
        if self.gate.phase() == Phase::Interactive
            || (self.staged && self.gate.phase() == Phase::Starting)
        {
            let inspection = self.host.inspect(&p.review.verified);
            if self.staged {
                now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
            }
            let fresh = matches!(inspection, Ok(ref i) if i.valid() && i == &p.isolation);
            if !fresh || self.gate.revalidate(&p.review.verified, now).is_err() {
                let _ = self.request_stop_inner();
            }
        }
        if self.terminal_required
            && matches!(self.gate.phase(), Phase::Starting | Phase::Interactive)
            && self
                .active
                .as_ref()
                .is_some_and(|a| a.stop == Stop::NotRequested)
        {
            let expected = self
                .active
                .as_ref()
                .and_then(|a| a.terminal.clone().zip(a.terminal_access));
            let exact = match expected {
                Some((binding, Access::Sealed)) => {
                    matches!(self.host.terminal_status(&p.review), Ok(o) if o.sealed(&binding))
                }
                Some((binding, Access::HumanOnly { until_ms })) if now < until_ms => {
                    matches!(self.host.terminal_status(&p.review), Ok(o) if o.granted(&binding, until_ms))
                }
                _ => false,
            };
            if !exact {
                return Err(self.fail_stage(Error::Isolation));
            }
        }
        let observation = if let Some(journal) = &mut self.journal {
            match CustodyJournal::new(journal, &p.review) {
                Ok(mut custody) if !self.storage_fault => {
                    self.host.observe_durable(&p.review, &mut custody)
                }
                Ok(_) => self.host.observe(&p.review),
                Err(_) => {
                    self.storage_fault = true;
                    self.host.observe(&p.review)
                }
            }
        } else {
            self.host.observe(&p.review)
        };
        if self.staged {
            now = self.staged_clock(now).map_err(|e| self.fail_stage(e))?;
        }
        // An expired input grant must prevent all future input, but it
        // must not discard a physical release already observed on this tick.
        // accept_release independently checks terminal absence, ownership
        // and durable cleanup, without granting any new authorization.
        if !matches!(&observation,Ok(Observation::Released(_))) &&
            self.terminal_required && self.active.as_ref().is_some_and(|a|
                matches!(a.terminal_access, Some(Access::HumanOnly { until_ms }) if now >= until_ms)) {
            return Err(self.fail_stage(Error::Isolation));
        }
        match observation {
            Ok(Observation::Released(proof)) => self.accept_release(&proof, now)?,
            Ok(Observation::Alive(process)) | Ok(Observation::DirectChildExited(process))
                if self.active.as_ref().and_then(|a| a.process.as_ref()) != Some(&process) =>
            {
                self.quarantine();
                let _ = self.request_stop_inner();
                return Err(Error::Correlation);
            }
            Ok(Observation::DirectChildExited(process)) => {
                if let Some(a) = &mut self.active {
                    if !a.direct_child_exited {
                        a.direct_child_exited = true;
                        if let Some(j) = &mut self.journal {
                            if j.record_exit(&p.review, &process).is_err() {
                                self.storage_fault = true;
                            }
                        }
                    }
                }
                let _ = self.request_stop_inner();
            }
            Ok(Observation::Alive(_)) => {
                if self.active.as_ref().is_some_and(|a| a.direct_child_exited) {
                    self.quarantine();
                    return Err(Error::Correlation);
                }
            }
            _ => {
                self.quarantine();
                if self.staged {
                    let _ = self.request_stop_inner();
                }
                return Err(Error::Uncertain);
            }
        }
        if self.storage_fault {
            return Err(Error::RecoveryRequired);
        }
        Ok(self.status())
    }
}
