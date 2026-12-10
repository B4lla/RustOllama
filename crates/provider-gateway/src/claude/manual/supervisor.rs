//! Serialized host-facing supervisor for a human-only Claude terminal.
//! The backend owns native handles, OS containment and authenticated evidence.
//! No backend implementation or model-driven input is provided by this module.
use super::{AttemptId, Confirmation, End, EpochId, Error as GateError, Gate, Handoff,
    Phase, ProcessRef, ReleaseProof, Review, SpawnProof, Verified};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Gate(GateError), Backend, Isolation, Correlation, Busy, Clock, Uncertain }
impl From<GateError> for Error {
    fn from(value: GateError) -> Self { Self::Gate(value) }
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
    fn valid(&self) -> bool {
        self.native_login_only && self.no_transcript_retention && self.no_model_input &&
            self.no_shell_or_headless && self.isolated_account_config && self.process_tree_contained &&
            ![&self.verified.official_binary, &self.verified.permitted_interactive_use,
                &self.verified.subscription_no_extra_charge, &self.verified.effective_config_review,
                &self.verified.workspace_review].contains(&&self.evidence)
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
pub enum BackendError { Unavailable, UnknownEffect }

/// A trusted native host implements this on a dedicated worker. It must keep
/// handles and containment after ambiguous I/O, authenticate evidence and
/// independently establish no-spawn or full tree release. No methods expose
/// stdout, input, auth files, env values or provider IDs.
pub trait Host {
    fn inspect(&mut self, reviewed: &Verified) -> Result<Isolation, BackendError>;
    /// Must revalidate the exact isolation and target atomically with launch
    /// as far as the OS permits. The user supplies login within native UI.
    fn launch(&mut self, handoff: &Handoff, isolation: &Isolation) -> Result<Launch, BackendError>;
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError>;
    /// Request termination of contained process/terminal. ACK is not release.
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError>;
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop { NotRequested, Requested, Acknowledged, Unknown }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Status {
    pub phase: Phase,
    pub stop: Stop,
    pub direct_child_exited: bool,
    pub can_accept_human_input: bool,
}
struct Active {
    preview: Preview,
    process: Option<ProcessRef>,
    stop: Stop,
    direct_child_exited: bool,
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
}
impl<H: Host> Supervisor<H> {
    pub fn new(host: H, epoch: EpochId, now: u64) -> Self {
        Self { gate: Gate::new(epoch, now), host, preview: None, active: None, last_now: now }
    }
    pub fn status(&self) -> Status {
        let phase = self.gate.phase();
        let stop = self.active.as_ref().map_or(Stop::NotRequested, |a| a.stop);
        let direct_child_exited = self.active.as_ref().is_some_and(|a| a.direct_child_exited);
        Status { phase, stop, direct_child_exited,
            can_accept_human_input: phase == Phase::Interactive &&
                stop == Stop::NotRequested && !direct_child_exited }
    }
    fn quarantine(&mut self) {
        if let Some(a) = &self.active { let _ = self.gate.lost(&a.preview.review); }
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            if let Some(p) = self.preview.take() { let _ = self.gate.withdraw(&p.review); }
            self.quarantine();
            return Err(Error::Clock);
        }
        self.last_now = now;
        Ok(())
    }
    pub fn preview(&mut self, attempt: AttemptId, verified: Verified, expires: u64, now: u64)
        -> Result<Preview, Error> {
        self.clock(now)?;
        if self.active.is_some() { return Err(Error::Busy); }
        if let Some(old) = self.preview.take() { self.gate.withdraw(&old.review)?; }
        let isolation = self.host.inspect(&verified).map_err(|_| Error::Backend)?;
        if !isolation.valid() || isolation.verified != verified { return Err(Error::Isolation); }
        let review = self.gate.preview(attempt, verified, expires, now)?;
        let p = Preview { review, isolation };
        self.preview = Some(p.clone());
        Ok(p)
    }
    pub fn withdraw(&mut self, preview: &Preview) -> Result<(), Error> {
        if self.preview.as_ref() != Some(preview) { return Err(Error::Correlation); }
        self.gate.withdraw(&preview.review)?;
        self.preview = None;
        Ok(())
    }
    pub fn launch(&mut self, preview: &Preview, confirmation: EvidenceId, now: u64)
        -> Result<(), Error> {
        self.clock(now)?;
        if self.active.is_some() { return Err(Error::Busy); }
        if self.preview.as_ref() != Some(preview) || confirmation == preview.isolation.evidence {
            return Err(Error::Correlation);
        }
        let live = self.host.inspect(&preview.review.verified).map_err(|_| Error::Backend)?;
        if !live.valid() || live != preview.isolation { return Err(Error::Isolation); }
        let handoff = self.gate.confirm(Confirmation { review: preview.review.clone(), evidence: confirmation },
            &live.verified, now)?;
        self.preview = None;
        self.active = Some(Active { preview: preview.clone(), process: None,
            stop: Stop::NotRequested, direct_child_exited: false });
        match self.host.launch(&handoff, &live) {
            Ok(Launch::Spawned(proof)) => {
                if proof.review != preview.review { self.quarantine(); return Err(Error::Correlation); }
                if let Some(a) = &mut self.active { a.process = Some(proof.process.clone()); }
                let post = self.host.inspect(&live.verified);
                // Even if inspection failed, retain the exact child and stop.
                let current = match &post { Ok(p) => &p.verified, Err(_) => &live.verified };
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
            _ => { self.quarantine(); Err(Error::Uncertain) }
        }
    }
    fn accept_release(&mut self, proof: &ReleaseProof, now: u64) -> Result<(), Error> {
        let a = self.active.as_ref().ok_or(Error::Correlation)?;
        if a.preview.review != proof.review || proof.evidence == a.preview.isolation.evidence ||
            (a.process.is_some() && proof.process != a.process) {
            self.quarantine(); return Err(Error::Correlation);
        }
        if let Err(e) = self.gate.release(proof, now) {
            self.quarantine();
            return Err(e.into());
        }
        self.active = None;
        Ok(())
    }
    fn request_stop_inner(&mut self) -> Result<(), Error> {
        let a = self.active.as_mut().ok_or(Error::Correlation)?;
        if a.stop != Stop::NotRequested { return Ok(()); }
        if self.gate.phase() != Phase::Uncertain { self.gate.request_stop(&a.preview.review)?; }
        // Latch before effect. A lost ACK never causes an automatic retry.
        a.stop = Stop::Requested;
        match self.host.stop(&a.preview.review, a.process.as_ref()) {
            Ok(()) => { a.stop = Stop::Acknowledged; Ok(()) }
            Err(_) => { a.stop = Stop::Unknown; self.quarantine(); Err(Error::Uncertain) }
        }
    }
    pub fn stop(&mut self, preview: &Preview, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self.active.as_ref().map(|a| &a.preview) != Some(preview) { return Err(Error::Correlation); }
        self.request_stop_inner()
    }
    /// Revocation, expiry or changed configuration stops new input; a direct
    /// exit alone still retains ownership and cannot open another account.
    pub fn tick(&mut self, now: u64) -> Result<Status, Error> {
        self.clock(now)?;
        let Some(a) = &self.active else { return Ok(self.status()); };
        let p = a.preview.clone();
        if self.gate.phase() == Phase::Interactive {
            let inspection = self.host.inspect(&p.review.verified);
            let fresh = matches!(inspection, Ok(ref i) if i.valid() && i == &p.isolation);
            if !fresh || self.gate.revalidate(&p.review.verified, now).is_err() {
                let _ = self.request_stop_inner();
            }
        }
        match self.host.observe(&p.review) {
            Ok(Observation::Released(proof)) => self.accept_release(&proof, now)?,
            Ok(Observation::Alive(process)) | Ok(Observation::DirectChildExited(process))
                if self.active.as_ref().and_then(|a| a.process.as_ref()) != Some(&process) => {
                    self.quarantine(); return Err(Error::Correlation);
                }
            Ok(Observation::DirectChildExited(_)) => {
                if let Some(a) = &mut self.active { a.direct_child_exited = true; }
                let _ = self.request_stop_inner();
            }
            Ok(Observation::Alive(_)) => {
                if self.active.as_ref().is_some_and(|a| a.direct_child_exited) {
                    self.quarantine(); return Err(Error::Correlation);
                }
            }
            _ => { self.quarantine(); return Err(Error::Uncertain); }
        }
        Ok(self.status())
    }
}
