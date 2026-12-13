//! One dedicated physical Codex logout child, after durable revocation and
//! independent cleanup of every inference/onboarding worker for that profile.
//! Cancellation leaves the journal claim held; no implicit retry or re-login.
use super::{
    Error as ProcessError, MAX_IO_MS, READ_BYTES, auth_tree::Tree, canonical, field, hash_file,
    onboarding, overlap,
};
use crate::lifecycle::Digest;
use crate::{
    codex::{
        profile_journal::{self, AnchorStore, Journal},
        wire_v2::{
            self,
            auth::AccountView,
            logout::{self, Phase, Review, Sequence},
        },
    },
    framing,
};
use ai_domain::EvidenceId;
use sha2::{Digest as _, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
    time::{Instant, timeout_at},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Process(ProcessError),
    Journal(profile_journal::Error),
    Protocol(logout::Error),
}
impl From<ProcessError> for Error {
    fn from(e: ProcessError) -> Self {
        Self::Process(e)
    }
}
impl From<profile_journal::Error> for Error {
    fn from(e: profile_journal::Error) -> Self {
        Self::Journal(e)
    }
}
impl From<logout::Error> for Error {
    fn from(e: logout::Error) -> Self {
        Self::Protocol(e)
    }
}

/// All paths are canonical and bound to the reviewed profile by the host;
/// no inspection of credential files or export of authentication material.
pub struct Prepared {
    review: Review,
    executable: PathBuf,
    binary: Digest,
    profile: PathBuf,
    cwd: PathBuf,
    system_root: Option<PathBuf>,
}
impl Prepared {
    pub fn new(
        review: Review,
        executable: &Path,
        binary: Digest,
        profile: &Path,
        cwd: &Path,
        system_root: Option<&Path>,
    ) -> Result<Self, Error> {
        let executable = canonical(executable, true)?;
        let profile = canonical(profile, false)?;
        let cwd = canonical(cwd, false)?;
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(ProcessError::Path.into());
        }
        #[cfg(not(windows))]
        if system_root.is_some() {
            return Err(ProcessError::Path.into());
        }
        #[cfg(windows)]
        if system_root.is_none() {
            return Err(ProcessError::Path.into());
        }
        let system_root = system_root.map(|p| canonical(p, false)).transpose()?;
        if overlap(&profile, &cwd)
            || executable.starts_with(&profile)
            || executable.starts_with(&cwd)
            || system_root
                .as_ref()
                .is_some_and(|p| overlap(p, &profile) || overlap(p, &cwd))
        {
            return Err(ProcessError::Path.into());
        }
        let prepared = Self {
            review,
            executable,
            binary,
            profile,
            cwd,
            system_root,
        };
        prepared.verify_files()?;
        Ok(prepared)
    }
    pub fn review(&self) -> &Review {
        &self.review
    }
    pub fn executable(&self) -> &Path {
        &self.executable
    }
    pub fn binary(&self) -> Digest {
        self.binary
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }
    /// Domain-separated exact physical logout intent, not the login/run fingerprint.
    pub fn fingerprint(&self) -> Result<Digest, Error> {
        let mut h = Sha256::new();
        field(
            &mut h,
            b"rust-ai/codex-logout-child/v1;app-server;env-clear;stdio",
        );
        for bytes in [
            &self.review.profile,
            &self.review.release,
            &self.review.schema,
            &self.review.policy,
            &self.review.identity,
            &self.binary,
        ] {
            field(&mut h, bytes);
        }
        for s in [
            self.review.account.owner.as_str(),
            self.review.account.provider.as_str(),
            self.review.account.account.as_str(),
            self.review.evidence.as_str(),
        ] {
            field(&mut h, s.as_bytes());
        }
        for v in [
            self.review.generation,
            self.review.observed_ms,
            self.review.expires_ms,
        ] {
            field(&mut h, &v.to_le_bytes());
        }
        for path in [&self.executable, &self.profile, &self.cwd] {
            field(&mut h, path.to_str().ok_or(ProcessError::Path)?.as_bytes());
        }
        if let Some(root) = &self.system_root {
            field(&mut h, root.to_str().ok_or(ProcessError::Path)?.as_bytes());
        }
        Ok(h.finalize().into())
    }
    fn verify_files(&self) -> Result<(), Error> {
        if canonical(&self.executable, true)? != self.executable
            || canonical(&self.profile, false)? != self.profile
            || canonical(&self.cwd, false)? != self.cwd
        {
            return Err(ProcessError::Path.into());
        }
        if let Some(root) = &self.system_root {
            if canonical(root, false)? != *root {
                return Err(ProcessError::Path.into());
            }
        }
        if self.binary == [0; 32] || hash_file(&self.executable)? != self.binary {
            return Err(ProcessError::ChangedExecutable.into());
        }
        Ok(())
    }
}

/// Principal-only authenticated host boundary, not a provider payload.
/// Must verify exact path/identity, release/schema/config, ACLs, central
/// revocation, exclusive ownership, no other child/descendants or effects,
/// and prohibit any registry admission until durable reconciliation.
pub trait Host {
    fn revalidate(&mut self, prepared: &Prepared, now: u64) -> bool;
    fn verify_initialized(
        &mut self,
        prepared: &Prepared,
        response: &wire_v2::startup::InitializeResponse,
    ) -> bool;
    fn verify_identity(&mut self, prepared: &Prepared, account: AccountView<'_>) -> bool;
    /// Independent evidence that native credentials are no longer usable
    /// locally, the child tree is gone, effects resolved and central
    /// revocation remains effective. Does not assert server-wide token revocation.
    fn verify_exit(
        &mut self,
        prepared: &Prepared,
        exit: onboarding::Exit,
        now: u64,
    ) -> Result<EvidenceId, Error>;
}

struct Guard<'a, H, C, S> {
    prepared: &'a Prepared,
    journal: &'a mut Journal,
    store: &'a mut S,
    host: &'a mut H,
    clock: &'a mut C,
    last: u64,
    wall: Instant,
    child: Option<Child>,
    tree: Tree,
}
impl<H: Host, C: FnMut() -> u64, S: AnchorStore> Guard<'_, H, C, S> {
    fn live(&mut self) -> Result<u64, Error> {
        let now = (self.clock)();
        if now < self.last || Instant::now() >= self.wall || !self.prepared.review.valid_at(now) {
            return Err(ProcessError::Timeout.into());
        }
        self.journal.require_published(self.store)?;
        self.journal.check_logout(now, &self.prepared.review)?;
        if !self.host.revalidate(self.prepared, now) {
            return Err(ProcessError::Review.into());
        }
        if let Some(child) = &mut self.child {
            self.tree.check(child)?;
        }
        self.last = now;
        Ok(now)
    }
    async fn write(&mut self, input: &mut ChildStdin, bytes: &[u8]) -> Result<(), Error> {
        self.live()?;
        timeout_at(self.wall, async {
            input.write_all(bytes).await?;
            input.flush().await
        })
        .await
        .map_err(|_| ProcessError::Timeout)?
        .map_err(|_| ProcessError::Io)?;
        self.live()?;
        Ok(())
    }
    async fn read(&mut self, output: &mut ChildStdout, bytes: &mut [u8]) -> Result<usize, Error> {
        self.live()?;
        let n = timeout_at(self.wall, output.read(bytes))
            .await
            .map_err(|_| ProcessError::Timeout)?
            .map_err(|_| ProcessError::Io)?;
        self.live()?;
        if n == 0 {
            return Err(ProcessError::Disconnected.into());
        }
        Ok(n)
    }
}

/// The durable claim is committed BEFORE spawn. The future owns the child
/// with kill_on_drop; a timeout, cancellation, crash or protocol mismatch
/// leaves LoggingOut held. Only independently reviewed reconciliation may
/// clear it. No raw handles escape or are reused by the inference Pool.
#[cfg(any(test, feature = "codex-legacy-lab"))]
pub async fn execute(
    prepared: Prepared,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    decoder: &wire_v2::Decoder,
    host: &mut impl Host,
    timeout_ms: u64,
    clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    execute_tree(
        prepared,
        journal,
        store,
        decoder,
        host,
        timeout_ms,
        Tree::default(),
        clock,
    )
    .await
}
/// Linux dedicated cgroup path; direct legacy path remains independently reviewed.
#[cfg(target_os = "linux")]
pub async fn execute_with_cgroup(
    prepared: Prepared,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    decoder: &wire_v2::Decoder,
    host: &mut impl Host,
    timeout_ms: u64,
    group: super::cgroup::Group,
    clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    if !group.has_gate() {
        return Err(ProcessError::Review.into());
    }
    execute_tree(
        prepared,
        journal,
        store,
        decoder,
        host,
        timeout_ms,
        Tree::with_group(group),
        clock,
    )
    .await
}
/// Windows dedicated anonymous job, tied to the exact logout fingerprint.
#[cfg(windows)]
pub async fn execute_with_job(
    prepared: Prepared,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    decoder: &wire_v2::Decoder,
    host: &mut impl Host,
    timeout_ms: u64,
    job: super::job::Group,
    clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    if !job.has_gate() {
        return Err(ProcessError::Review.into());
    }
    execute_tree(
        prepared,
        journal,
        store,
        decoder,
        host,
        timeout_ms,
        Tree::with_job(job),
        clock,
    )
    .await
}
async fn execute_tree(
    prepared: Prepared,
    journal: &mut Journal,
    store: &mut impl AnchorStore,
    decoder: &wire_v2::Decoder,
    host: &mut impl Host,
    timeout_ms: u64,
    mut tree: Tree,
    mut clock: impl FnMut() -> u64,
) -> Result<EvidenceId, Error> {
    tree.prepare(prepared.fingerprint()?)?;
    if timeout_ms == 0 || timeout_ms > MAX_IO_MS {
        return Err(ProcessError::Limit.into());
    }
    let now = clock();
    let mut seq = Sequence::new(&prepared.review, decoder, now)?;
    prepared.verify_files()?;
    if !host.revalidate(&prepared, now) {
        return Err(ProcessError::Review.into());
    }
    let wall =
        Instant::now() + Duration::from_millis(timeout_ms.min(prepared.review.expires_ms - now));
    journal.commit_begin_logout(store, now, &prepared.review)?;
    let mut guard = Guard {
        prepared: &prepared,
        journal,
        store,
        host,
        clock: &mut clock,
        last: now,
        wall,
        child: None,
        tree,
    };
    prepared.verify_files()?;
    guard.live()?;
    guard.tree.prepare(prepared.fingerprint()?)?;
    let mut command = guard.tree.command(
        &prepared.executable,
        prepared.binary,
        &prepared.profile,
        &prepared.cwd,
    )?;
    guard.live()?;
    command
        .current_dir(&prepared.cwd)
        .env_clear()
        .env("CODEX_HOME", &prepared.profile)
        .env("HOME", &prepared.profile)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    {
        command.env("USERPROFILE", &prepared.profile);
        if let Some(root) = &prepared.system_root {
            command.env("SystemRoot", root);
        }
    }
    let mut child = command.spawn().map_err(|_| ProcessError::Io)?;
    guard.tree.attach(&mut child)?;
    let mut input = child.stdin.take().ok_or(ProcessError::Io)?;
    let mut output = child.stdout.take().ok_or(ProcessError::Io)?;
    guard.child = Some(child);
    guard.live()?;
    guard
        .tree
        .release_gate(
            guard.child.as_mut().ok_or(ProcessError::State)?,
            &mut input,
            &mut output,
            wall,
        )
        .await?;
    guard.live()?;
    let mut frames =
        framing::Decoder::new(framing::MAX_FRAME_BYTES).map_err(|_| ProcessError::Limit)?;
    let mut bytes = [0; READ_BYTES];
    guard
        .write(&mut input, &onboarding::initialize_frame()?)
        .await?;
    let init = loop {
        let n = guard.read(&mut output, &mut bytes).await?;
        let mut reply = None;
        frames
            .push(&bytes[..n], |line| {
                if reply.is_some() {
                    return Err(framing::Error::Consumer);
                }
                reply = Some(onboarding::init_reply(line).map_err(|_| framing::Error::Consumer)?);
                Ok(())
            })
            .map_err(|_| ProcessError::Review)?;
        if let Some(reply) = reply {
            if frames.pending_bytes() != 0 {
                return Err(ProcessError::Review.into());
            }
            break reply;
        }
    };
    if canonical(Path::new(init.codex_home()), false)? != prepared.profile
        || !guard.host.verify_initialized(&prepared, &init)
    {
        return Err(ProcessError::Review.into());
    }
    guard
        .write(&mut input, &onboarding::initialized_frame()?)
        .await?;
    for (waiting, done) in [
        (Phase::Reading, Phase::Confirmed),
        (Phase::LoggingOut, Phase::Ack),
        (Phase::Checking, Phase::SignedOut),
    ] {
        let frame = seq.next()?;
        guard.write(&mut input, &frame).await?;
        while seq.phase() == waiting {
            let n = guard.read(&mut output, &mut bytes).await?;
            frames
                .push(&bytes[..n], |line| {
                    seq.receive(line, |a| guard.host.verify_identity(&prepared, a))
                        .map_err(|_| framing::Error::Consumer)
                })
                .map_err(|_| ProcessError::Review)?;
        }
        if seq.phase() != done || frames.pending_bytes() != 0 {
            return Err(ProcessError::Review.into());
        }
    }
    // Readback is not physical cleanup. Reap direct child, then require
    // independent evidence (including descendants and persistent profile).
    guard.live()?;
    drop(input);
    drop(output);
    let mut child = guard.child.take().ok_or(ProcessError::State)?;
    let code = guard.tree.stop(&mut child, wall).await?;
    let now = guard.live()?;
    let evidence = guard
        .host
        .verify_exit(&prepared, onboarding::Exit { code }, now)?;
    let now = guard.live()?;
    guard.tree.verify_cleanup_barrier()?;
    guard
        .journal
        .commit_finish_logout(guard.store, now, &prepared.review, &evidence)?;
    Ok(evidence)
}
