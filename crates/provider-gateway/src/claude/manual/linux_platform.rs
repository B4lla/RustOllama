//! Composition of the physical PTY, retained cgroup, panel and durable
//! supervisor hooks. A real, independently reviewed atomic launcher and
//! exclusive delegation are mandatory. No std::process::Command fallback,
//! automatic login, shell, headless mode, or model-facing terminal route.
use super::host::Platform;
use super::journal::{CustodyJournal, Lifecycle};
use super::linux_cgroup::{Custody, ParentPin, Population};
use super::live_surface::{
    Clock, Phase, WriteProgress,
    linux_pty::{Master, Pair, Size, Slave},
    local_panel::{Key, LocalAction, LocalResult, Painter, Panel},
};
use super::native::Prepared;
use super::supervisor::{BackendError, Isolation, Launch, Observation};
use super::terminal_access::{self as terminal, Binding};
use super::{End, Handoff, ProcessRef, ReleaseProof, Review, SpawnProof, Verified};
use std::{os::fd::BorrowedFd, path::PathBuf};

/// Native boundary that must perform atomic contained creation, retain child
/// and terminal custody on every ambiguous result, and provide independent
/// OS evidence. No implementation is supplied by this module; implementing
/// it with ordinary spawn-then-stop/migrate or self-attested booleans is invalid.
pub trait AtomicLauncher {
    fn attest(
        &mut self,
        prepared: &Prepared,
        reviewed: &Verified,
        delegated_parent: &std::path::Path,
    ) -> Result<Isolation, BackendError>;
    /// Consume the PTY slave, use the retained cgroup descriptor and return
    /// only after the exact official binary is suspended, input sealed, and
    /// process identity physically established. Do not retain duplicate
    /// slave handles in the controller. An error may have native effects.
    fn prepare(
        &mut self,
        prepared: &Prepared,
        handoff: &Handoff,
        isolation: &Isolation,
        group: BorrowedFd<'_>,
        slave: Slave,
    ) -> Result<(SpawnProof, Binding), BackendError>;
    fn resume(
        &mut self,
        prepared: &Prepared,
        proof: &SpawnProof,
        isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError>;
    /// Must use owned handles, not a PID opened from the request.
    fn stop(&mut self, review: &Review) -> Result<(), BackendError>;
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError>;
    fn terminal_absence(&mut self, review: &Review) -> Result<terminal::Observation, BackendError>;
    fn reconcile(
        &mut self,
        _review: &Review,
        _history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        Ok(Observation::Unknown)
    }
}

struct Active<C: Clock + Clone> {
    review: Review,
    group: Custody,
    proof: Option<SpawnProof>,
    binding: Option<Binding>,
    panel: Option<Panel<Master<C>, C>>,
    resume_attempted: bool,
    resume_acknowledged: bool,
    stop_attempted: bool,
}
/// Exactly one live reservation, no automatic reselect. The trusted local
/// UI supplies a Painter and authenticated physical key events; the daemon
/// must not expose these methods to IPC/model automation.
pub struct LinuxPlatform<L: AtomicLauncher, C: Clock + Clone, V: Painter> {
    launcher: L,
    clock: C,
    painter: V,
    parent: PathBuf,
    size: Size,
    active: Option<Active<C>>,
    absence: Option<terminal::Observation>,
    released: Option<ReleaseProof>,
    parent_pin: Option<ParentPin>,
}
impl<L: AtomicLauncher, C: Clock + Clone, V: Painter> LinuxPlatform<L, C, V> {
    pub fn new(launcher: L, clock: C, painter: V, parent: PathBuf, size: Size) -> Self {
        Self {
            launcher,
            clock,
            painter,
            parent,
            size,
            active: None,
            absence: None,
            released: None,
            parent_pin: None,
        }
    }
    fn now(&self) -> u64 {
        self.clock.now_ms().unwrap_or(u64::MAX)
    }
    fn live(&self, review: &Review) -> Result<&Active<C>, BackendError> {
        let a = self.active.as_ref().ok_or(BackendError::Unavailable)?;
        if &a.review != review {
            return Err(BackendError::Unavailable);
        }
        Ok(a)
    }
    /// Trusted local input only. Physical authentication is a prerequisite,
    /// not something a sequence number or this Rust API establishes.
    fn human_key(
        &mut self,
        binding: &Binding,
        sequence: u64,
        key: Key,
    ) -> Result<WriteProgress, BackendError> {
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if !a.resume_acknowledged || a.stop_attempted || a.binding.as_ref() != Some(binding) {
            return Err(BackendError::Unavailable);
        }
        a.group
            .verify_member(&binding.review, &binding.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        let result = a
            .panel
            .as_mut()
            .ok_or(BackendError::Unavailable)?
            .key(binding, sequence, key)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.group
            .verify_member(&binding.review, &binding.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        Ok(result)
    }
    fn resize(&mut self, binding: &Binding, size: Size) -> Result<(), BackendError> {
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if !a.resume_acknowledged || a.stop_attempted || a.binding.as_ref() != Some(binding) {
            return Err(BackendError::Unavailable);
        }
        a.group
            .verify_member(&binding.review, &binding.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.panel
            .as_mut()
            .ok_or(BackendError::Unavailable)?
            .resize(binding, size, &mut self.painter)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.group
            .verify_member(&binding.review, &binding.process)
            .map_err(|_| BackendError::UnknownEffect)
    }
    fn close_panel(&mut self, review: &Review) -> Result<(), BackendError> {
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if &a.review != review {
            return Err(BackendError::Unavailable);
        }
        match (&mut a.panel, &a.binding) {
            (Some(panel), Some(binding)) => panel
                .revoke(binding, &mut self.painter)
                .map_err(|_| BackendError::UnknownEffect),
            (None, _) => self
                .painter
                .clear()
                .map_err(|_| BackendError::UnknownEffect),
            _ => Err(BackendError::UnknownEffect),
        }
    }
}
impl<L: AtomicLauncher, C: Clock + Clone, V: Painter> Platform for LinuxPlatform<L, C, V> {
    fn now_ms(&self) -> u64 {
        self.now()
    }
    fn attest(
        &mut self,
        prepared: &Prepared,
        reviewed: &Verified,
    ) -> Result<Isolation, BackendError> {
        reviewed
            .check(self.now())
            .map_err(|_| BackendError::Unavailable)?;
        // Keep the first observed parent across preview/confirmation and
        // physical creation; replacement of the pathname cannot silently
        // change the delegation. Independent launcher attestation remains.
        if self.parent_pin.is_none() {
            self.parent_pin =
                Some(ParentPin::open(&self.parent).map_err(|_| BackendError::Unavailable)?);
        }
        let pin = self.parent_pin.as_ref().ok_or(BackendError::Unavailable)?;
        pin.revalidate().map_err(|_| BackendError::Unavailable)?;
        let result = self.launcher.attest(prepared, reviewed, &self.parent)?;
        pin.revalidate().map_err(|_| BackendError::Unavailable)?;
        if &result.verified != reviewed || !result.valid() {
            return Err(BackendError::Unavailable);
        }
        if let Some(a) = &self.active {
            if &a.review.verified != reviewed || a.stop_attempted {
                return Err(BackendError::Unavailable);
            }
            if let Some(p) = &a.proof {
                a.group
                    .verify_member(&a.review, &p.process)
                    .map_err(|_| BackendError::UnknownEffect)?;
            }
        }
        Ok(result)
    }
    fn start(&mut self, _: &Prepared, _: &Handoff, _: &Isolation) -> Result<Launch, BackendError> {
        Err(BackendError::Unavailable)
    }
    fn prepare_durable(
        &mut self,
        prepared: &Prepared,
        handoff: &Handoff,
        isolation: &Isolation,
        journal: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        let review = handoff.review();
        if self.active.is_some()
            || journal.review() != review
            || prepared.target() != handoff.target()
            || !handoff.args().is_empty()
            || !isolation.valid()
            || isolation.verified != review.verified
        {
            return Err(BackendError::Unavailable);
        }
        review
            .verified
            .check(self.now())
            .map_err(|_| BackendError::Unavailable)?;
        if self.now() >= review.expires_at_ms {
            return Err(BackendError::Unavailable);
        }
        // A prior physical release is usable only for its own review. The
        // supervisor holds a new durable reservation before entering here.
        self.absence = None;
        self.released = None;
        // Allocate before the durable group effect; an allocation failure
        // does not expose a child. On later failure the master is dropped.
        let (master, slave) = Pair::allocate(self.clock.clone(), self.size)
            .map_err(|_| BackendError::Unavailable)?
            .split();
        let pin = self.parent_pin.as_ref().ok_or(BackendError::Unavailable)?;
        let group = Custody::create_pinned(pin, review, journal)
            .map_err(|_| BackendError::UnknownEffect)?;
        self.active = Some(Active {
            review: review.clone(),
            group,
            proof: None,
            binding: None,
            panel: None,
            resume_attempted: false,
            resume_acknowledged: false,
            stop_attempted: false,
        });
        // Recheck after filesystem/receipt effects, before the one launch.
        review
            .verified
            .check(self.now())
            .map_err(|_| BackendError::UnknownEffect)?;
        if self.now() >= review.expires_at_ms {
            return Err(BackendError::UnknownEffect);
        }
        let a = self.active.as_mut().ok_or(BackendError::UnknownEffect)?;
        let fd = a
            .group
            .launch_directory(review)
            .map_err(|_| BackendError::UnknownEffect)?;
        let (proof, binding) = self
            .launcher
            .prepare(prepared, handoff, isolation, fd, slave)?;
        if proof.review != *review
            || proof.observed_target != *prepared.target()
            || !binding.valid(review, &proof.process)
            || binding.surface == proof.evidence
            || binding.surface == isolation.evidence
        {
            return Err(BackendError::UnknownEffect);
        }
        a.group
            .bind_spawn(review, &proof.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.proof = Some(proof.clone());
        a.binding = Some(binding.clone());
        let (rows, cols) = self.size.dimensions();
        a.panel = Some(
            Panel::new(binding, master, self.clock.clone(), rows, cols)
                .map_err(|_| BackendError::UnknownEffect)?,
        );
        Ok(Launch::Spawned(proof))
    }
    fn resume_suspended(
        &mut self,
        prepared: &Prepared,
        proof: &SpawnProof,
        isolation: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        let now = self.now();
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if a.proof.as_ref() != Some(proof)
            || a.resume_attempted
            || a.stop_attempted
            || &a.review != &proof.review
            || prepared.target() != &proof.observed_target
            || isolation.verified != proof.review.verified
            || !isolation.valid()
            || now >= proof.review.expires_at_ms
            || proof.review.verified.check(now).is_err()
        {
            return Err(BackendError::Unavailable);
        }
        a.group
            .verify_member(&proof.review, &proof.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        if !matches!(a.panel.as_ref().map(Panel::status),Some(s) if s.phase==Phase::Sealed) {
            return Err(BackendError::UnknownEffect);
        }
        a.resume_attempted = true;
        let ack = self.launcher.resume(prepared, proof, isolation)?;
        if ack.review != proof.review
            || ack.process != proof.process
            || ack.observed_target != proof.observed_target
            || ack.evidence == proof.evidence
        {
            return Err(BackendError::UnknownEffect);
        }
        a.group
            .verify_member(&proof.review, &proof.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.resume_acknowledged = true;
        Ok(ack)
    }
    fn terminal_status(&mut self, review: &Review) -> Result<terminal::Observation, BackendError> {
        if self.active.is_none() {
            if let Some(o @ terminal::Observation::Absent { review: r, .. }) = &self.absence {
                if r == review {
                    return Ok(o.clone());
                }
            }
            return Ok(terminal::Observation::Unknown);
        }
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if &a.review != review {
            return Err(BackendError::Unavailable);
        }
        if let Some(panel) = &mut a.panel {
            panel
                .tick(&mut self.painter)
                .map_err(|_| BackendError::UnknownEffect)?;
            Ok(panel.observation())
        } else {
            Ok(terminal::Observation::Unknown)
        }
    }
    fn terminal_grant(
        &mut self,
        binding: &Binding,
        until_ms: u64,
    ) -> Result<terminal::Observation, BackendError> {
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if a.binding.as_ref() != Some(binding) || !a.resume_acknowledged || a.stop_attempted {
            return Err(BackendError::Unavailable);
        }
        a.group
            .verify_member(&binding.review, &binding.process)
            .map_err(|_| BackendError::UnknownEffect)?;
        a.panel
            .as_mut()
            .ok_or(BackendError::Unavailable)?
            .grant(binding, until_ms)
            .map_err(|_| BackendError::UnknownEffect)
    }
    fn local_terminal(
        &mut self,
        binding: &Binding,
        sequence: u64,
        action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        match action {
            LocalAction::Key(key) => self.human_key(binding, sequence, key).map(LocalResult::Key),
            LocalAction::Resize { rows, cols } => {
                let size = Size::new(rows, cols).map_err(|_| BackendError::Unavailable)?;
                self.resize(binding, size)?;
                Ok(LocalResult::Resized)
            }
        }
    }
    fn terminal_revoke(&mut self, review: &Review) -> Result<(), BackendError> {
        self.close_panel(review)
    }
    fn stop(&mut self, review: &Review, process: Option<&ProcessRef>) -> Result<(), BackendError> {
        let a = self.active.as_mut().ok_or(BackendError::Unavailable)?;
        if &a.review != review
            || process.is_some_and(|p| a.proof.as_ref().is_none_or(|s| &s.process != p))
            || a.stop_attempted
        {
            return Err(BackendError::UnknownEffect);
        }
        a.stop_attempted = true;
        // Close local input first even if the caller did not manage to
        // revoke. Retained group/native cleanup remain independent.
        let group = if a.group.launch_attempted() {
            Some(())
        } else {
            None
        };
        let panel = self.close_panel(review);
        let group = if group.is_some() {
            self.active
                .as_mut()
                .ok_or(BackendError::UnknownEffect)?
                .group
                .request_stop(review)
                .map_err(|_| BackendError::UnknownEffect)
        } else {
            Ok(())
        };
        let native = self.launcher.stop(review);
        group.and(native).and(panel)
    }
    fn observe(&mut self, review: &Review) -> Result<Observation, BackendError> {
        self.live(review)?;
        // Without the scoped journal, never acknowledge group release.
        match self.launcher.observe(review)? {
            Observation::Released(_) => Ok(Observation::Unknown),
            other => Ok(other),
        }
    }
    fn observe_durable(
        &mut self,
        review: &Review,
        journal: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        if journal.review() != review {
            return Err(BackendError::Unavailable);
        }
        if let Some(proof) = &self.released {
            // A physical release may have reached the supervisor just as
            // an expiry, clock or observation check rejected its receipt.
            // Retain the same observation, not a second unlink/stop/launch.
            let history = journal.history().map_err(|_| BackendError::UnknownEffect)?;
            if self.active.is_some()
                || &proof.review != review
                || history.group_plan.is_none()
                || history.group_created.is_none()
                || !history.group_removed
                || !self.absence.as_ref().is_some_and(|o| {
                    o.absent(review, &proof.evidence, proof.reconciliation.as_ref())
                })
            {
                return Err(BackendError::UnknownEffect);
            }
            return Ok(Observation::Released(proof.clone()));
        }
        self.live(review)?;
        let observation = self.launcher.observe(review)?;
        let Observation::Released(proof) = observation else {
            return Ok(observation);
        };
        if &proof.review != review {
            return Err(BackendError::UnknownEffect);
        }
        let a = self.active.as_mut().ok_or(BackendError::UnknownEffect)?;
        if let Some(p) = &a.proof {
            if proof.end != End::ProcessTreeReleased || proof.process.as_ref() != Some(&p.process) {
                return Err(BackendError::UnknownEffect);
            }
        } else if a.group.launch_attempted() && proof.reconciliation.is_none() {
            return Err(BackendError::UnknownEffect);
        }
        if let (Some(panel), Some(binding)) = (&mut a.panel, &a.binding) {
            if !panel
                .closed_for_release(binding, &mut self.painter)
                .map_err(|_| BackendError::UnknownEffect)?
            {
                return Ok(Observation::Unknown);
            }
        } else {
            self.painter
                .clear()
                .map_err(|_| BackendError::UnknownEffect)?;
        }
        let absence = self.launcher.terminal_absence(review)?;
        if !absence.absent(review, &proof.evidence, proof.reconciliation.as_ref()) {
            return Ok(Observation::Unknown);
        }
        if a.group
            .population(review)
            .map_err(|_| BackendError::UnknownEffect)?
            != Population::Empty
        {
            return Ok(Observation::Unknown);
        }
        a.group
            .remove_empty(review, journal)
            .map_err(|_| BackendError::UnknownEffect)?;
        self.absence = Some(absence);
        self.released = Some(proof.clone());
        self.active = None;
        Ok(Observation::Released(proof))
    }
    fn reconcile(
        &mut self,
        review: &Review,
        history: &Lifecycle,
    ) -> Result<Observation, BackendError> {
        // Do not infer historical release from missing groups or local PTY
        // state. Independent native recovery must establish the exact scope.
        if self.active.is_some() {
            return Err(BackendError::UnknownEffect);
        }
        let observation = self.launcher.reconcile(review, history)?;
        if let Observation::Released(proof) = &observation {
            let absence = self.launcher.terminal_absence(review)?;
            if &proof.review != review
                || proof.reconciliation.is_none()
                || !absence.absent(review, &proof.evidence, proof.reconciliation.as_ref())
            {
                return Ok(Observation::Unknown);
            }
            self.absence = Some(absence);
        }
        Ok(observation)
    }
}
