//! F14: human-operated official CLI handoff, separate from the SDK query.
//! No login, shell, prompt injection, transcript capture or provider API.
//! Host observations and review are not self-authenticating.
use crate::{AccountSnapshot, AccountState, Billing, Scope};
use ai_domain::{EvidenceId, Id};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Attempt {}
pub type AttemptId = Id<Attempt>;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Epoch {}
pub type EpochId = Id<Epoch>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    InvalidPath,
    MissingEvidence,
    Billing,
    Identity,
    Expired,
    Busy,
    Sequence,
    State,
    Clock,
    Correlation,
    Uncertain,
    Limit,
}

/// Paths must already have been canonicalized and verified by the trusted host.
/// No PATH lookup, shell, flags, environment, session ID or credential accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    executable: PathBuf,
    workspace: PathBuf,
    release: String,
    executable_sha256: [u8; 32],
    effective_config_sha256: [u8; 32],
}
impl Target {
    pub fn new(
        executable: PathBuf,
        workspace: PathBuf,
        release: String,
        executable_sha256: [u8; 32],
        effective_config_sha256: [u8; 32],
    ) -> Result<Self, Error> {
        if !valid_absolute(&executable)
            || !valid_absolute(&workspace)
            || executable == workspace
            || release.is_empty()
            || release.len() > 128
            || !release
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b".-+_".contains(&b))
        {
            return Err(Error::InvalidPath);
        }
        if executable_sha256 == [0; 32] || effective_config_sha256 == [0; 32] {
            return Err(Error::MissingEvidence);
        }
        Ok(Self {
            executable,
            workspace,
            release,
            executable_sha256,
            effective_config_sha256,
        })
    }
    pub fn executable(&self) -> &Path {
        &self.executable
    }
    pub fn workspace(&self) -> &Path {
        &self.workspace
    }
    pub fn release(&self) -> &str {
        &self.release
    }
}
fn valid_absolute(path: &Path) -> bool {
    path.is_absolute()
        && path.as_os_str().len() <= 4096
        && !path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        && !path.to_string_lossy().chars().any(char::is_control)
}

/// Observed facts from distinct host verification steps. None is inferred from
/// the executable name or a successful process exit. Config includes inherited
/// settings/hooks, environment routing and billing/extra-usage configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Verified {
    pub target: Target,
    pub account: AccountSnapshot,
    pub official_binary: EvidenceId,
    pub permitted_interactive_use: EvidenceId,
    pub subscription_no_extra_charge: EvidenceId,
    pub effective_config_review: EvidenceId,
    pub workspace_review: EvidenceId,
    pub observed_at_ms: u64,
    pub valid_until_ms: u64,
}
impl Verified {
    fn check(&self, now: u64) -> Result<(), Error> {
        if self.account.billing != Billing::Subscription {
            return Err(Error::Billing);
        }
        if self.account.state != AccountState::Active
            || self.account.key.owner != self.account.scope.owner
            || self.account.key.provider.as_str() != "claude"
        {
            return Err(Error::Identity);
        }
        if self.observed_at_ms > now
            || now >= self.valid_until_ms
            || now >= self.account.valid_until_ms
            || self.valid_until_ms > self.account.valid_until_ms
        {
            return Err(Error::Expired);
        }
        let evidence = [
            &self.official_binary,
            &self.permitted_interactive_use,
            &self.subscription_no_extra_charge,
            &self.effective_config_review,
            &self.workspace_review,
        ];
        if evidence
            .iter()
            .enumerate()
            .any(|(i, e)| evidence[..i].contains(e))
        {
            return Err(Error::MissingEvidence);
        }
        Ok(())
    }
}

/// Preview is bound to the exact target/account/scope/epoch and is single-use.
/// A separate authenticated human confirmation is required by the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub epoch: EpochId,
    pub attempt: AttemptId,
    pub serial: u64,
    pub verified: Verified,
    pub expires_at_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Confirmation {
    pub review: Review,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProcessRef {
    pub pid: u32,
    /// Host-observed OS process start identity, not a wall-clock guess.
    pub start_identity: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpawnProof {
    pub review: Review,
    pub process: ProcessRef,
    pub observed_target: Target,
    pub evidence: EvidenceId,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    Starting,
    Interactive,
    StopRequired,
    Uncertain,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum End {
    NoSpawn,
    ProcessTreeReleased,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReleaseProof {
    pub review: Review,
    pub process: Option<ProcessRef>,
    pub end: End,
    pub evidence: EvidenceId,
    /// Required for uncertain termination or unknown spawn effects.
    pub reconciliation: Option<EvidenceId>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Handoff {
    review: Review,
}
impl Handoff {
    pub fn target(&self) -> &Target {
        &self.review.verified.target
    }
    pub fn scope(&self) -> &Scope {
        &self.review.verified.account.scope
    }
    pub fn review(&self) -> &Review {
        &self.review
    }
    /// Empty argv is deliberate: no headless mode, automatic resume, custom
    /// auth, bypass permission flags, prompt or slash command.
    pub fn args(&self) -> &[&str] {
        &[]
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Presentation {
    pub phase: Phase,
    pub human_terminal_only: bool,
    pub native_permissions_only: bool,
    pub structured_events_available: bool,
    pub automatic_resume_available: bool,
    pub quota_available: bool,
    pub compaction_control_available: bool,
}

/// One interactive handoff globally in this lab, no automatic account switch.
/// All methods must be serialized by the host. A durable epoch and a journal
/// are necessary before this can guard physical effects across restarts.
pub struct Gate {
    epoch: EpochId,
    next_serial: u64,
    last_now: u64,
    phase: Phase,
    previewed: Option<Review>,
    review: Option<Review>,
    process: Option<ProcessRef>,
}
impl Gate {
    pub fn new(epoch: EpochId, now: u64) -> Self {
        Self {
            epoch,
            next_serial: 1,
            last_now: now,
            phase: Phase::Idle,
            previewed: None,
            review: None,
            process: None,
        }
    }
    pub fn presentation(&self) -> Presentation {
        Presentation {
            phase: self.phase,
            human_terminal_only: true,
            native_permissions_only: true,
            structured_events_available: false,
            automatic_resume_available: false,
            quota_available: false,
            compaction_control_available: false,
        }
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            self.previewed = None;
            if self.phase != Phase::Idle {
                self.phase = Phase::Uncertain;
            }
            return Err(Error::Clock);
        }
        self.last_now = now;
        Ok(())
    }
    pub fn preview(
        &mut self,
        attempt: AttemptId,
        verified: Verified,
        expires_at_ms: u64,
        now: u64,
    ) -> Result<Review, Error> {
        self.clock(now)?;
        if self.phase != Phase::Idle {
            return Err(Error::Busy);
        }
        verified.check(now)?;
        if expires_at_ms <= now || expires_at_ms > verified.valid_until_ms {
            return Err(Error::Expired);
        }
        let review = Review {
            epoch: self.epoch.clone(),
            attempt,
            serial: self.next_serial,
            verified,
            expires_at_ms,
        };
        self.previewed = Some(review.clone());
        Ok(review)
    }
    pub fn confirm(
        &mut self,
        confirmation: Confirmation,
        live: &Verified,
        now: u64,
    ) -> Result<Handoff, Error> {
        self.clock(now)?;
        if self.phase != Phase::Idle {
            return Err(Error::Busy);
        }
        let review = confirmation.review;
        if review.epoch != self.epoch || review.serial != self.next_serial {
            return Err(Error::Sequence);
        }
        if self.previewed.as_ref() != Some(&review) {
            return Err(Error::Correlation);
        }
        if &review.verified != live {
            return Err(Error::Identity);
        }
        live.check(now)?;
        if now >= review.expires_at_ms || review.expires_at_ms > live.valid_until_ms {
            return Err(Error::Expired);
        }
        // Confirmation may not double as one of the source attestations.
        if [
            &live.official_binary,
            &live.permitted_interactive_use,
            &live.subscription_no_extra_charge,
            &live.effective_config_review,
            &live.workspace_review,
        ]
        .contains(&&confirmation.evidence)
        {
            return Err(Error::MissingEvidence);
        }
        self.next_serial = self.next_serial.checked_add(1).ok_or(Error::Limit)?;
        self.previewed = None;
        self.phase = Phase::Starting;
        self.review = Some(review.clone());
        Ok(Handoff { review })
    }
    /// Retain the identity of an owned, contained suspended process. This
    /// does not grant human input or report a running provider session.
    pub fn suspended(
        &mut self,
        proof: &SpawnProof,
        live: &Verified,
        now: u64,
    ) -> Result<(), Error> {
        self.clock(now)?;
        if self.phase != Phase::Starting || self.process.is_some() {
            return Err(Error::State);
        }
        if self.review.as_ref() != Some(&proof.review) {
            self.phase = Phase::Uncertain;
            return Err(Error::Correlation);
        }
        if proof.process.pid == 0 || proof.process.start_identity == 0 {
            self.phase = Phase::Uncertain;
            return Err(Error::Identity);
        }
        self.process = Some(proof.process.clone());
        if &proof.review.verified != live
            || proof.observed_target != live.target
            || live.check(now).is_err()
            || now >= proof.review.expires_at_ms
        {
            self.phase = Phase::StopRequired;
            return Err(Error::Identity);
        }
        Ok(())
    }
    pub fn spawned(&mut self, proof: SpawnProof, live: &Verified, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self.phase != Phase::Starting {
            return Err(Error::State);
        }
        if self.review.as_ref() != Some(&proof.review) {
            self.phase = Phase::Uncertain;
            return Err(Error::Correlation);
        }
        if proof.process.pid == 0 || proof.process.start_identity == 0 {
            self.phase = Phase::Uncertain;
            return Err(Error::Identity);
        }
        if self.process.as_ref().is_some_and(|p| p != &proof.process) {
            self.phase = Phase::Uncertain;
            return Err(Error::Correlation);
        }
        // Retain a known process even if policy changed after the spawn.
        self.process = Some(proof.process);
        if &proof.review.verified != live
            || proof.observed_target != live.target
            || live.check(now).is_err()
            || now >= proof.review.expires_at_ms
        {
            self.phase = Phase::StopRequired;
            return Err(Error::Identity);
        }
        self.phase = Phase::Interactive;
        Ok(())
    }
    /// A drift, revocation or expiry requests host stop; it does not kill a
    /// process or prove that native settings have not changed between samples.
    pub fn revalidate(&mut self, live: &Verified, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if !matches!(self.phase, Phase::Starting | Phase::Interactive) {
            return Err(Error::State);
        }
        let review = self.review.as_ref().ok_or(Error::State)?;
        if &review.verified != live || live.check(now).is_err() {
            self.phase = Phase::StopRequired;
            return Err(Error::Identity);
        }
        if self.phase == Phase::Starting && now >= review.expires_at_ms {
            self.phase = Phase::StopRequired;
            return Err(Error::Expired);
        }
        Ok(())
    }
    /// Withdraw a preview without admitting a handoff. No process effect.
    pub fn withdraw(&mut self, review: &Review) -> Result<(), Error> {
        if self.phase != Phase::Idle || self.previewed.as_ref() != Some(review) {
            return Err(Error::Correlation);
        }
        self.next_serial = self.next_serial.checked_add(1).ok_or(Error::Limit)?;
        self.previewed = None;
        Ok(())
    }
    pub fn request_stop(&mut self, review: &Review) -> Result<(), Error> {
        if self.review.as_ref() != Some(review) {
            return Err(Error::Correlation);
        }
        if !matches!(
            self.phase,
            Phase::Starting | Phase::Interactive | Phase::StopRequired
        ) {
            return Err(Error::State);
        }
        self.phase = Phase::StopRequired;
        Ok(())
    }
    pub fn lost(&mut self, review: &Review) -> Result<(), Error> {
        if self.review.as_ref() != Some(review) {
            return Err(Error::Correlation);
        }
        self.phase = Phase::Uncertain;
        Ok(())
    }
    /// The caller must attest physical absence or full process-tree release.
    /// A zero exit code is not completion of any model task. No replay.
    pub fn release(&mut self, proof: &ReleaseProof, now: u64) -> Result<(), Error> {
        self.clock(now)?;
        if self.review.as_ref() != Some(&proof.review) {
            return Err(Error::Correlation);
        }
        if self.phase == Phase::Uncertain && proof.reconciliation.is_none() {
            return Err(Error::Uncertain);
        }
        if proof.reconciliation.as_ref() == Some(&proof.evidence) {
            return Err(Error::MissingEvidence);
        }
        match (&self.process, &proof.process, proof.end) {
            (None, None, End::NoSpawn) if self.phase != Phase::Interactive => {}
            (Some(expected), Some(observed), End::ProcessTreeReleased) if expected == observed => {}
            // Lost spawn acknowledgment: only independent reconciliation can
            // establish identity and full release, never adopt a running PID.
            (None, Some(observed), End::ProcessTreeReleased)
                if self.phase == Phase::Uncertain
                    && observed.pid != 0
                    && observed.start_identity != 0 => {}
            _ => return Err(Error::Correlation),
        }
        self.phase = Phase::Idle;
        self.review = None;
        self.process = None;
        Ok(())
    }
}

/// Dedicated host boundary for native human terminal lifecycle.
pub mod supervisor;

/// Cooperative crash-conservative reservation marker.
pub mod journal;
/// Local filesystem preflight, without spawning or reading credentials.
pub mod native;

/// Native preflight composition without selecting a physical backend.
pub mod host;

/// Read-only native OS identity and cgroup observation primitives.
pub mod os_identity;

/// Optional host decorator that requires physical OS identity observations.
pub mod observed;

/// Windows Job Object custody lab, not a provider launch backend.
#[cfg(all(windows, feature = "claude-windows-job-lab"))]
pub mod windows_job;

/// Atomic Windows job-at-creation fixture; never a production provider launch.
#[cfg(all(windows, feature = "claude-windows-atomic-lab"))]
pub mod windows_atomic;

/// Claude-specific human terminal policy and opaque surface control.
pub mod terminal_access;

/// Bounded ephemeral local terminal data plane; native adapters are separate.
pub mod live_surface;

/// Read-only conservative local configuration review.
pub mod config_review;

/// A2 product policy and release-specific capability catalogue.
pub mod capability_policy;

/// Claude-specific native account pin and authorization host adapter.
pub mod authorization;

/// Strict route dispatcher for trusted local Claude requests.
pub mod dispatch;

/// Historical reservation recovery without selecting or authorizing a new account.
pub mod recovery;

/// Retained native cgroup v2 custody; not a sandbox or launcher.
#[cfg(all(target_os = "linux", feature = "claude-linux-cgroup-lab"))]
pub mod linux_cgroup;

/// Linux platform composition; requires an independently trusted atomic launcher.
#[cfg(all(target_os = "linux", feature = "claude-linux-platform-lab"))]
pub mod linux_platform;
