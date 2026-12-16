//! F19d: pinned test job, approved profile, exact environment and result
//! attribution. No spawn, shell, sandbox, CAS materialization or LLM.
pub mod artifacts;
use super::{Error, Hash, Lease, Mirror, Pin, Release, Revision, field, id, valid};
use sha2::{Digest as _, Sha256};

const MAX_ARGS: usize = 64;
const MAX_ARG_BYTES: usize = 8192;
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
const MAX_TIMEOUT: u64 = 3_600_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Os {
    Windows,
    Linux,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Arch {
    X86_64,
    Aarch64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub os: Os,
    pub arch: Arch,
    /// Host resolves an exact approved executable, not an arbitrary shell.
    pub executable: Hash,
    pub toolchain: Hash,
    pub lockfile: Hash,
    pub args: Vec<String>,
    pub cwd_root: String,
    pub cwd_relative: Option<String>,
    /// Names only; values and credentials stay outside this contract.
    pub env_allowlist: Vec<String>,
    pub timeout_ms: u64,
    pub ram_bytes: u64,
    pub cpu_millis: u32,
    pub disk_bytes: u64,
    pub max_processes: u32,
}
impl Profile {
    pub fn fingerprint(&self) -> Result<Hash, Error> {
        if !id(&self.id)
            || !id(&self.cwd_root)
            || ![self.executable, self.toolchain, self.lockfile]
                .into_iter()
                .all(valid)
            || self.args.len() > MAX_ARGS
            || self.env_allowlist.len() > 32
            || !(1..=MAX_TIMEOUT).contains(&self.timeout_ms)
            || self.ram_bytes == 0
            || self.cpu_millis == 0
            || self.disk_bytes == 0
            || self.max_processes == 0
        {
            return Err(Error::Invalid);
        }
        if let Some(p) = &self.cwd_relative {
            super::check_path(&super::Path {
                root: self.cwd_root.clone(),
                relative: p.clone(),
            })?;
        }
        let mut bytes = 0_usize;
        for arg in &self.args {
            bytes = bytes.checked_add(arg.len()).ok_or(Error::Limit)?;
            if arg.contains('\0') || bytes > MAX_ARG_BYTES {
                return Err(Error::Limit);
            }
        }
        // Only a narrow candidate allowlist. No PATH override, dynamic
        // loader, token, password, key or provider-specific inherited env.
        let mut previous: Option<&str> = None;
        for name in &self.env_allowlist {
            if !matches!(
                name.as_str(),
                "LANG" | "LC_ALL" | "TZ" | "RUST_BACKTRACE" | "NO_COLOR" | "CI"
            ) || previous.is_some_and(|p| p >= name.as_str())
            {
                return Err(Error::Invalid);
            }
            previous = Some(name);
        }
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-remote-test-profile-v1");
        field(&mut h, self.id.as_bytes());
        field(
            &mut h,
            &[
                match self.os {
                    Os::Windows => 1,
                    Os::Linux => 2,
                },
                match self.arch {
                    Arch::X86_64 => 1,
                    Arch::Aarch64 => 2,
                },
            ],
        );
        for x in [self.executable, self.toolchain, self.lockfile] {
            field(&mut h, &x);
        }
        field(&mut h, &(self.args.len() as u64).to_be_bytes());
        for x in &self.args {
            field(&mut h, x.as_bytes());
        }
        field(&mut h, self.cwd_root.as_bytes());
        field(
            &mut h,
            self.cwd_relative.as_deref().unwrap_or("").as_bytes(),
        );
        field(&mut h, &(self.env_allowlist.len() as u64).to_be_bytes());
        for x in &self.env_allowlist {
            field(&mut h, x.as_bytes());
        }
        for n in [
            self.timeout_ms,
            self.ram_bytes,
            u64::from(self.cpu_millis),
            self.disk_bytes,
            u64::from(self.max_processes),
        ] {
            field(&mut h, &n.to_be_bytes());
        }
        // Fixed lab policy: no network or secrets, no implicit shell.
        field(&mut h, b"offline-no-secrets-direct-executable");
        Ok(h.finalize().into())
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Environment {
    pub os: Os,
    pub arch: Arch,
    pub executable: Hash,
    pub toolchain: Hash,
    pub lockfile: Hash,
    pub configuration: Hash,
    pub evidence: Hash,
    /// Verified by a future adapter, not trusted merely because true here.
    pub isolation_verified: bool,
    pub offline_verified: bool,
    pub resources_reserved: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub lease: Lease,
    pub profile: Hash,
    pub environment: Hash,
    pub environment_evidence: Hash,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Running,
    CancelRequested,
    Unknown,
    Finished,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Success,
    Failed,
    Timeout,
    Cancelled,
    InfrastructureError,
    Inconclusive,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Termination {
    Exit(i32),
    Timeout,
    Cancelled,
    InfrastructureError,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Counts {
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Artifact {
    pub sha256: Hash,
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub start: Start,
    pub evidence: Hash,
    pub termination: Termination,
    pub duration_ms: u64,
    pub counts: Option<Counts>,
    pub logs: Option<Artifact>,
    pub junit: Option<Artifact>,
    pub coverage: Option<Artifact>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultView {
    pub tested: Hash,
    pub mirror_head: Option<Hash>,
    pub current: Option<Hash>,
    pub outcome: Outcome,
    pub stale: bool,
    pub authoritative_head_known: bool,
    pub certifies_current: bool,
    pub report: Report,
}
pub struct Job {
    start: Start,
    phase: Phase,
    started_ms: u64,
    report: Option<(Outcome, Report)>,
}
impl Job {
    /// No model required. Host verifies approval, exact physical environment,
    /// executable identity, CAS overlay and resources before dispatch.
    pub fn start(
        mirror: &mut Mirror,
        now: u64,
        profile: &Profile,
        approved: Hash,
        confirmed: bool,
        environment: &Environment,
        pin: Pin,
    ) -> Result<Self, Error> {
        mirror.advance(now)?;
        let fingerprint = profile.fingerprint()?;
        if !confirmed || approved != fingerprint {
            return Err(Error::Evidence);
        }
        if environment.os != profile.os
            || environment.arch != profile.arch
            || environment.executable != profile.executable
            || environment.toolchain != profile.toolchain
            || environment.lockfile != profile.lockfile
            || !valid(environment.configuration)
            || !valid(environment.evidence)
            || !environment.isolation_verified
            || !environment.offline_verified
            || !environment.resources_reserved
        {
            return Err(Error::Evidence);
        }
        let head = mirror.head().ok_or(Error::State)?;
        if !head.manifest().roots().contains(&profile.cwd_root) {
            return Err(Error::Scope);
        }
        let lease = mirror.pin(now, pin, profile.timeout_ms)?;
        Ok(Self {
            start: Start {
                lease,
                profile: fingerprint,
                environment: environment.configuration,
                environment_evidence: environment.evidence,
            },
            phase: Phase::Running,
            started_ms: now,
            report: None,
        })
    }
    pub fn dispatch(&self) -> &Start {
        &self.start
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn tick(&mut self, mirror: &mut Mirror, now: u64) -> Result<(), Error> {
        mirror.advance(now)?;
        if self.phase == Phase::Running && mirror.check_lease(&self.start.lease).is_err() {
            self.phase = Phase::CancelRequested;
        }
        Ok(())
    }
    pub fn cancel(&mut self) -> Result<(), Error> {
        if self.phase != Phase::Running {
            return Err(Error::State);
        }
        self.phase = Phase::CancelRequested;
        Ok(())
    }
    pub fn lost(&mut self) -> Result<(), Error> {
        if !matches!(self.phase, Phase::Running | Phase::CancelRequested) {
            return Err(Error::State);
        }
        self.phase = Phase::Unknown;
        Ok(())
    }
    /// Result accepted only with exact start binding and confirmed cleanup.
    /// Late success following timeout/cancel/disconnect cannot certify head.
    /// Metadata-only completion is allowed only if no artifact is declared.
    /// Artifact-bearing reports must use finish_verified or finish_durable.
    pub fn finish(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        report: Report,
        release: Release,
    ) -> Result<(), Error> {
        self.finish_inner(mirror, now, report, release, false)
    }
    fn finish_inner(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        report: Report,
        release: Release,
        artifacts_verified: bool,
    ) -> Result<(), Error> {
        self.tick(mirror, now)?;
        if self.phase == Phase::Finished
            || report.start != self.start
            || release.lease != self.start.lease
            || !valid(report.evidence)
            || report.evidence == release.evidence
            || report.evidence == self.start.environment_evidence
            || report.duration_ms > now.checked_sub(self.started_ms).ok_or(Error::Clock)?
        {
            return Err(Error::Evidence);
        }
        let mut bytes = 0_u64;
        for a in [&report.logs, &report.junit, &report.coverage]
            .into_iter()
            .flatten()
        {
            if !valid(a.sha256) {
                return Err(Error::Evidence);
            }
            bytes = bytes.checked_add(a.bytes).ok_or(Error::Overflow)?;
            if bytes > MAX_OUTPUT {
                return Err(Error::Limit);
            }
        }
        if !artifacts_verified
            && (report.logs.is_some() || report.junit.is_some() || report.coverage.is_some())
        {
            return Err(Error::Evidence);
        }
        let outcome = match report.termination {
            Termination::Timeout => Outcome::Timeout,
            Termination::Cancelled => Outcome::Cancelled,
            Termination::InfrastructureError => Outcome::InfrastructureError,
            Termination::Exit(_) if self.phase != Phase::Running => Outcome::Inconclusive,
            Termination::Exit(0) => match report.counts {
                Some(c) if c.failed > 0 => Outcome::Failed,
                Some(c) if c.passed > 0 => Outcome::Success,
                _ => Outcome::Inconclusive,
            },
            Termination::Exit(_) => Outcome::Failed,
        };
        mirror.release(now, release)?;
        self.phase = Phase::Finished;
        self.report = Some((outcome, report));
        Ok(())
    }
    /// Physical byte verification gate for the trusted result receiver.
    /// The caller authenticates the peer and confirms process cleanup.
    /// The package does not assert sandboxing or semantic test counts.
    pub fn finish_verified(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        report: Report,
        release: Release,
        package: &artifacts::Package,
    ) -> Result<(), Error> {
        package.verify(&report)?;
        self.finish_inner(mirror, now, report, release, true)
    }
    /// Require the exact sealed report and reverify its retained bytes
    /// before releasing the lease. A missing, conflicting or corrupt record
    /// leaves the job unfinished; no implicit deletion or result replay.
    pub fn finish_durable(
        &mut self,
        mirror: &mut Mirror,
        now: u64,
        report: Report,
        release: Release,
        store: &artifacts::durable::Store,
        authorized: bool,
    ) -> Result<(), artifacts::durable::StoreError> {
        if !authorized || report.start != self.start || release.lease != self.start.lease {
            return Err(Error::Scope.into());
        }
        let package = store.load(&report, true)?.ok_or(Error::Evidence)?;
        self.finish_verified(mirror, now, report, release, &package)?;
        Ok(())
    }
    /// Staleness is evaluated against current head, never frozen when the
    /// result arrives. No automatic reuse for a different profile or input.
    pub fn view(
        &self,
        mirror: &Mirror,
        authoritative_head: Option<&Revision>,
    ) -> Result<ResultView, Error> {
        let (outcome, report) = self.report.as_ref().ok_or(Error::State)?;
        if mirror.scope != self.start.lease.scope
            || mirror.node != self.start.lease.node
            || mirror.incarnation != self.start.lease.incarnation
        {
            return Err(Error::Scope);
        }
        // The worker's live mirror may lag behind the source. Only an
        // independently observed authoritative head can certify freshness.
        // Host must authenticate it and obtain it at the time of this view.
        if authoritative_head.is_some_and(|r| {
            r.scope() != &self.start.lease.scope || r.sequence() < self.start.lease.sequence
        }) {
            return Err(Error::Stale);
        }
        let mirror_head = mirror.head().map(Revision::hash);
        let current = authoritative_head.map(Revision::hash);
        let stale = current.is_some_and(|h| h != self.start.lease.revision);
        Ok(ResultView {
            tested: self.start.lease.revision,
            mirror_head,
            current,
            outcome: *outcome,
            stale,
            authoritative_head_known: current.is_some(),
            // A conflicting local head cannot corroborate the claimed
            // authoritative revision. Keep the report, but do not certify.
            certifies_current: current == Some(self.start.lease.revision)
                && mirror_head == current
                && *outcome == Outcome::Success,
            report: report.clone(),
        })
    }
}
