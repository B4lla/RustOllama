//! F13 supervised direct-child stdio laboratory.
//! A reviewed executable and dedicated profile are not an OS sandbox.
//! No authentication, account discovery, secret access or automatic launch.
//! The caller owns the trusted clock, lifecycle serialization and process tree.
pub mod admission;
mod auth_tree;
pub mod bootstrap;
#[cfg(target_os = "linux")]
pub mod cgroup;
pub mod compact;
#[cfg(windows)]
pub mod job;
pub mod logout;
pub mod managed;
pub mod onboarding;
pub mod retirement;
pub mod reuse;
use super::dispatch::transport::{Decoded, Error as WireError, Transport};
use super::{
    Digest, Error as LifeError, Lease, Observation, Pool, Start, State, Stop, Surface, Uncertain,
    WorkerId,
};
use crate::{AccountSnapshot, Negotiated, ThreadBinding, codex};
use ai_domain::{EvidenceId, RunId};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
};

const MAX_EXECUTABLE: u64 = 512 * 1024 * 1024;
const MAX_IO_MS: u64 = 30_000;
const READ_BYTES: usize = 8192;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Lifecycle(LifeError),
    Wire(WireError),
    Path,
    ChangedExecutable,
    Review,
    State,
    Timeout,
    Io,
    Disconnected,
    Limit,
}
impl From<LifeError> for Error {
    fn from(e: LifeError) -> Self {
        Self::Lifecycle(e)
    }
}
impl From<WireError> for Error {
    fn from(e: WireError) -> Self {
        Self::Wire(e)
    }
}

fn canonical(path: &Path, file: bool) -> Result<PathBuf, Error> {
    if !path.is_absolute() {
        return Err(Error::Path);
    }
    let metadata = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    if metadata.file_type().is_symlink()
        || (file && !metadata.is_file())
        || (!file && !metadata.is_dir())
    {
        return Err(Error::Path);
    }
    let path = fs::canonicalize(path).map_err(|_| Error::Path)?;
    if path.to_str().is_none() {
        return Err(Error::Path);
    }
    Ok(path)
}
fn hash_file(path: &Path) -> Result<Digest, Error> {
    let mut file = File::open(path).map_err(|_| Error::Path)?;
    let metadata = file.metadata().map_err(|_| Error::Path)?;
    if !metadata.is_file() || metadata.len() > MAX_EXECUTABLE {
        return Err(Error::Limit);
    }
    let mut buffer = [0; 65536];
    let mut total = 0u64;
    let mut hash = Sha256::new();
    loop {
        let n = file.read(&mut buffer).map_err(|_| Error::Io)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > MAX_EXECUTABLE {
            return Err(Error::Limit);
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().into())
}
fn field(hash: &mut Sha256, data: &[u8]) {
    hash.update((data.len() as u64).to_le_bytes());
    hash.update(data);
}
fn overlap(a: &Path, b: &Path) -> bool {
    a.starts_with(b) || b.starts_with(a)
}

/// Exact immutable launch intent. Never log paths or environment values.
/// Profile and workspace must already exist and be disjoint.
pub struct Prepared {
    start: Start,
    executable: PathBuf,
    expected: Digest,
    profile: PathBuf,
    cwd: PathBuf,
    system_root: Option<PathBuf>,
    fingerprint: Digest,
}
impl Prepared {
    pub fn new(
        start: Start,
        executable: &Path,
        expected: Digest,
        profile: &Path,
        cwd: &Path,
        system_root: Option<&Path>,
    ) -> Result<Self, Error> {
        if start.surface != Surface::CodexAppServer || expected == [0; 32] {
            return Err(Error::Review);
        }
        let executable = canonical(executable, true)?;
        #[cfg(windows)]
        if !executable
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("exe"))
        {
            return Err(Error::Path);
        }
        let profile = canonical(profile, false)?;
        let cwd = canonical(cwd, false)?;
        if overlap(&profile, &cwd)
            || executable.starts_with(&profile)
            || executable.starts_with(&cwd)
        {
            return Err(Error::Path);
        }
        #[cfg(not(windows))]
        if system_root.is_some() {
            return Err(Error::Path);
        }
        #[cfg(windows)]
        if system_root.is_none() {
            return Err(Error::Path);
        }
        let system_root = system_root.map(|p| canonical(p, false)).transpose()?;
        if system_root
            .as_ref()
            .is_some_and(|p| overlap(p, &profile) || overlap(p, &cwd))
        {
            return Err(Error::Path);
        }
        if hash_file(&executable)? != expected {
            return Err(Error::ChangedExecutable);
        }
        let mut h = Sha256::new();
        field(
            &mut h,
            b"rust-ai/codex-launch/v1;app-server;env-clear;stdio;stderr-null",
        );
        field(&mut h, &start.worker.epoch);
        field(&mut h, &start.worker.id.to_le_bytes());
        field(&mut h, start.run.as_str().as_bytes());
        field(&mut h, &start.deadline_ms.to_le_bytes());
        field(&mut h, &start.release);
        field(&mut h, &start.profile_root);
        field(&mut h, &expected);
        for p in [&executable, &profile, &cwd] {
            field(&mut h, p.to_str().ok_or(Error::Path)?.as_bytes());
        }
        if let Some(p) = &system_root {
            field(&mut h, p.to_str().ok_or(Error::Path)?.as_bytes());
        }
        let fingerprint = h.finalize().into();
        Ok(Self {
            start,
            executable,
            expected,
            profile,
            cwd,
            system_root,
            fingerprint,
        })
    }
    pub fn fingerprint(&self) -> Digest {
        self.fingerprint
    }

    /// Read-only metadata for independent physical boundary verification.
    pub fn executable(&self) -> &Path { &self.executable }
    pub fn binary(&self) -> Digest { self.expected }
    pub fn profile(&self) -> &Path { &self.profile }
    pub fn cwd(&self) -> &Path { &self.cwd }


    fn verify_files(&self) -> Result<(), Error> {
        if canonical(&self.executable, true)? != self.executable
            || canonical(&self.profile, false)? != self.profile
            || canonical(&self.cwd, false)? != self.cwd
        {
            return Err(Error::Path);
        }
        if let Some(root) = &self.system_root {
            if canonical(root, false)? != *root {
                return Err(Error::Path);
            }
        }
        if hash_file(&self.executable)? != self.expected {
            return Err(Error::ChangedExecutable);
        }
        Ok(())
    }
}

/// Authenticated host review of the exact launch fingerprint and account
/// profile. These fields are metadata; the host must verify ACLs, canonical
/// aliases, account ownership, distribution and release/binary association.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchReview {
    pub fingerprint: Digest,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub release_verified: bool,
    pub profile_verified: bool,
}
fn claim(
    pool: &mut Pool,
    now: u64,
    prepared: &Prepared,
    review: &LaunchReview,
    account: &AccountSnapshot,
    negotiated: &Negotiated,
) -> Result<(), Error> {
    pool.advance(now)?;
    let w = pool.worker(prepared.start.worker)?;
    if !matches!(&w.state, State::Starting(s) if s == &prepared.start) || w.launch_claimed {
        return Err(Error::State);
    }
    if !review.confirmed
        || !review.release_verified
        || !review.profile_verified
        || review.fingerprint != prepared.fingerprint
        || now >= review.expires_ms
        || review.expires_ms > prepared.start.deadline_ms
        || w.review.evidence == review.evidence
    {
        return Err(Error::Review);
    }
    w.review.check(&w.thread, account, negotiated, now, true)?;
    pool.worker_mut(prepared.start.worker)?.launch_claimed = true;
    Ok(())
}
fn quarantine_start(pool: &mut Pool, start: &Start) {
    if let Ok(w) = pool.worker_mut(start.worker) {
        if matches!(&w.state, State::Starting(s) if s == start) && w.launch_claimed {
            Pool::quarantine(w, Uncertain::Ambiguous);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadProgress {
    Idle,
    Frames(usize),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirectExit {
    pub worker: WorkerId,
    pub code: Option<i32>,
}

/// Exact stop incarnation for independent process-tree cleanup review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExitScope {
    pub stop: Stop,
    pub run: RunId,
    pub thread: ThreadBinding,
    pub release: Digest,
    pub profile: Digest,
    pub identity: Digest,
    pub policy: Digest,
}
impl ExitScope {
    fn current(pool: &Pool, stop: Stop) -> Result<Self, Error> {
        let w = pool.worker(stop.worker)?;
        if !matches!(&w.state, State::Stopping(current) if current == &stop)
            || w.review.surface != Surface::CodexAppServer
        {
            return Err(Error::State);
        }
        Ok(Self {
            stop,
            run: w.last_run.clone(),
            thread: w.thread.clone(),
            release: w.review.release,
            profile: w.review.profile_root,
            identity: w.review.native_identity,
            policy: w.review.policy_revision,
        })
    }
}

/// Trusted host observation after direct exit. The host must actually
/// verify its OS job/process group and every outstanding callback/handle.
/// Cleanup is deliberately separate from effects reconciliation.
pub struct ExitReview {
    pub scope: ExitScope,
    pub direct: DirectExit,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub process_tree_gone: bool,
    pub handles_released: bool,
    pub callbacks_drained: bool,
}
impl ExitReview {
    fn accept(
        self,
        pool: &mut Pool,
        scope: &ExitScope,
        direct: DirectExit,
        exited_ms: u64,
        now: u64,
    ) -> Result<(), Error> {
        pool.advance(now)?;
        if &self.scope != scope
            || self.direct != direct
            || direct.worker != scope.stop.worker
            || ExitScope::current(pool, scope.stop)? != *scope
            || self.observed_ms < exited_ms
            || self.observed_ms > now
            || now >= self.expires_ms
            || self.expires_ms > scope.stop.deadline_ms
            || !self.process_tree_gone
            || !self.handles_released
            || !self.callbacks_drained
        {
            return Err(Error::Review);
        }
        pool.exit(
            now,
            super::Exit {
                worker: direct.worker,
                resources_released: true,
                evidence: self.evidence,
            },
        )?;
        Ok(())
    }
}

/// Owns only the direct child and its pipes. kill_on_drop is best effort;
/// no descendant/ACL/network isolation or authenticated recovery is implied.
pub struct Process {
    start: Start,
    child: Child,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    connection: Option<codex::ConnectionId>,
    bootstrap_attempted: bool,
    parked: Option<reuse::Parked>,
    interrupted_io: bool,
    closed: bool,
    tree: auth_tree::Tree,
}
impl Process {
    /// Called within the host's Tokio runtime. Re-hash immediately before
    /// claiming; clock is sampled afterwards to avoid a stale launch permit.
    /// No PATH/API-key inheritance and no arbitrary argv or shell wrapper.
    #[cfg(any(test, feature = "codex-legacy-lab"))]
    pub fn launch(
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        clock: impl FnOnce() -> u64,
    ) -> Result<Self, Error> {
        Self::launch_tree(
            pool,
            prepared,
            review,
            account,
            negotiated,
            auth_tree::Tree::default(),
            clock,
        )
    }
    #[cfg(any(test, feature = "codex-legacy-lab"))]
    fn launch_tree(
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        tree: auth_tree::Tree,
        clock: impl FnOnce() -> u64,
    ) -> Result<Self, Error> {
        Self::launch_tree_checked(pool, prepared, review, account, negotiated, tree, || {
            Ok(clock())
        })
    }
    fn launch_tree_checked(
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        mut tree: auth_tree::Tree,
        authorize: impl FnOnce() -> Result<u64, Error>,
    ) -> Result<Self, Error> {
        tree.prepare(prepared.fingerprint())?;
        prepared.verify_files()?;
        let mut command = tree.command(
            &prepared.executable,
            prepared.expected,
            &prepared.profile,
            &prepared.cwd,
        )?;
        claim(pool, authorize()?, &prepared, &review, account, negotiated)?;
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
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(_) => {
                quarantine_start(pool, &prepared.start);
                return Err(Error::Io);
            }
        };
        if let Err(e) = tree.attach(&mut child) {
            quarantine_start(pool, &prepared.start);
            let _ = tree.signal(&mut child);
            return Err(e);
        }
        let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
            quarantine_start(pool, &prepared.start);
            let _ = tree.signal(&mut child);
            return Err(Error::Io);
        };
        Ok(Self {
            start: prepared.start,
            child,
            input: Some(input),
            output: Some(output),
            connection: None,
            bootstrap_attempted: false,
            parked: None,
            interrupted_io: false,
            closed: false,
            tree,
        })
    }
    /// Linux opt-in path: attach the owned child to a dedicated cgroup v2
    /// before bootstrap/RPC. This is post-spawn attachment, not atomic
    /// creation in a cgroup; host must verify the trusted executable cannot
    /// fork/effect/escape before attachment. Never claim a sandbox here.
    #[cfg(all(target_os = "linux", any(test, feature = "codex-legacy-lab")))]
    pub fn launch_with_cgroup(
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        group: cgroup::Group,
        clock: impl FnOnce() -> u64,
    ) -> Result<Self, Error> {
        Self::launch_tree(
            pool,
            prepared,
            review,
            account,
            negotiated,
            auth_tree::Tree::with_group(group),
            clock,
        )
    }
    /// Windows opt-in: anonymous kill-on-close Job Object, attached before
    /// any protocol I/O. Post-spawn assignment is not containment at exec.
    #[cfg(all(windows, any(test, feature = "codex-legacy-lab")))]
    pub fn launch_with_job(
        pool: &mut Pool,
        prepared: Prepared,
        review: LaunchReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        job: job::Group,
        clock: impl FnOnce() -> u64,
    ) -> Result<Self, Error> {
        Self::launch_tree(
            pool,
            prepared,
            review,
            account,
            negotiated,
            auth_tree::Tree::with_job(job),
            clock,
        )
    }
    pub fn worker(&self) -> WorkerId {
        self.start.worker
    }

    #[cfg(target_os = "linux")]
    pub fn has_cgroup(&self) -> bool {
        self.tree.has_group()
    }
    #[cfg(any(target_os = "linux", windows))]
    pub fn has_pre_exec_gate(&self) -> bool {
        self.tree.has_pre_exec_gate()
    }
    #[cfg(windows)]
    pub fn has_job(&self) -> bool {
        self.tree.has_job()
    }
    /// Positive empty-job readback before close, not a proof of all effects.
    #[cfg(windows)]
    pub fn job_empty_observed(&self) -> bool {
        self.tree.job_empty_observed()
    }

    // Best-effort failure path. Do not mask an original protocol error;
    // a later reviewed stop must still prove group empty.
    fn signal_failure(&mut self) {
        let _ = self.tree.signal(&mut self.child);
    }

    fn check_group(&mut self) -> Result<(), Error> {
        self.tree.check(&mut self.child)
    }

    /// This does not discover identity: host must independently observe it
    /// and supply exact evidence. Pre-ready account handshake is not included.
    fn ready(
        &mut self,
        pool: &mut Pool,
        now: u64,
        observation: Observation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
    ) -> Result<Lease, Error> {
        if self.closed || self.interrupted_io {
            return Err(Error::State);
        }
        if !matches!(self.child.try_wait(), Ok(None)) {
            quarantine_start(pool, &self.start);
            self.closed = true;
            return Err(Error::Disconnected);
        }
        if let Err(e) = self.check_group() {
            quarantine_start(pool, &self.start);
            self.closed = true;
            self.signal_failure();
            return Err(e);
        }
        Ok(pool.ready(now, &self.start, observation, account, negotiated)?)
    }

    fn active(
        &mut self,
        pool: &mut Pool,
        now: u64,
        transport: &mut Transport,
    ) -> Result<(), Error> {
        if transport.lease().worker != self.start.worker {
            return Err(Error::State);
        }
        if self.parked.is_some() || self.connection.as_ref() != Some(transport.connection()) {
            return Err(Error::State);
        }
        if let Err(e) = transport.check_active(pool, now) {
            return Err(self.reject_dispatch(pool, transport, e.into()));
        }
        if self.closed || self.interrupted_io || !matches!(self.child.try_wait(), Ok(None)) {
            return Err(self.io_failed(pool, transport, Error::Disconnected));
        }
        if let Err(e) = self.check_group() {
            return Err(self.io_failed(pool, transport, e));
        }
        Ok(())
    }

    fn budget(deadline: u64, now: u64, requested: u64) -> Result<Duration, Error> {
        if requested == 0 || requested > MAX_IO_MS {
            return Err(Error::Limit);
        }
        let left = deadline
            .checked_sub(now)
            .filter(|n| *n > 0)
            .ok_or(Error::Timeout)?;
        Ok(Duration::from_millis(left.min(requested)))
    }
    fn io_failed(&mut self, pool: &mut Pool, transport: &mut Transport, error: Error) -> Error {
        self.closed = true;
        self.interrupted_io = false;
        transport.mark_io_failure(pool);
        // Request direct-child termination; explicit stop/reap and independent
        // reconciliation are still mandatory. Do not treat kill as proof of exit.
        self.input.take();
        self.output.take();
        self.signal_failure();
        error
    }
    fn reject_dispatch(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        error: Error,
    ) -> Error {
        // A stale caller for a previous lease must not kill a newer worker.
        let quarantined = pool.worker(self.start.worker).is_ok_and(|w| {
            w.last_run == transport.lease().run && matches!(w.state, State::Quarantined(_))
        });
        if quarantined {
            self.io_failed(pool, transport, error)
        } else {
            error
        }
    }
    /// Explicit principal review for the current lease before a new pinned effect.
    /// The daemon must call this before dispatch/approval; pinned polling also
    /// enforces it automatically on both sides of physical I/O.
    pub fn revalidate_pinned_auth(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        now: u64,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
    ) -> Result<(), Error> {
        if transport.lease().worker != self.start.worker
            || self.parked.is_some()
            || self.connection.as_ref() != Some(transport.connection())
        {
            return Err(Error::State);
        }
        // Check the authority before active() so expired leases also reach
        // the principal fault callback. Never kill a successor on stale input.
        if let Err(e) = transport.check_pinned_auth(pool, now, decoder, host) {
            return Err(self.reject_dispatch(pool, transport, e.into()));
        }
        self.active(pool, now, transport)
    }

    async fn write_staged(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        bytes: &[u8],
        duration: Duration,
    ) -> Result<(), Error> {
        if bytes.is_empty() || bytes.len() > crate::framing::MAX_FRAME_BYTES {
            return Err(self.io_failed(pool, transport, Error::Limit));
        }
        // If this future is cancelled while waiting, the next operation
        // observes interrupted_io; there is no resend of partial bytes.
        self.interrupted_io = true;
        let result = match self.input.as_mut() {
            Some(input) => {
                tokio::time::timeout(duration, async {
                    input.write_all(bytes).await?;
                    input.flush().await
                })
                .await
            }
            None => return Err(self.io_failed(pool, transport, Error::State)),
        };
        match result {
            Ok(Ok(())) => {
                self.interrupted_io = false;
                Ok(())
            }
            Ok(Err(_)) => Err(self.io_failed(pool, transport, Error::Io)),
            Err(_) => Err(self.io_failed(pool, transport, Error::Timeout)),
        }
    }

    /// Stage only a dispatcher-generated frame, then perform bounded physical
    /// write under the same mutable host ownership. Clock sampled again on
    /// completion. Provider effects may still occur during a partial write.
    pub async fn send(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        operation: codex::Operation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        params: Option<Map<String, Value>>,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.active(pool, now, transport)?;
        Self::budget(transport.lease().deadline_ms, now, timeout_ms)?;
        let mut bytes = Vec::new();
        let ticket = match transport.send(
            pool, now, operation, account, negotiated, policy, params, &mut bytes,
        ) {
            Ok(ticket) => ticket,
            Err(e) => return Err(self.reject_dispatch(pool, transport, e.into())),
        };
        let now = clock();
        if let Err(e) = pool.revalidate(now, transport.lease(), account, negotiated, policy) {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        let duration = match Self::budget(transport.lease().deadline_ms, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        self.active(pool, clock(), transport)?;
        Ok(ticket)
    }
    pub async fn initialized(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.active(pool, now, transport)?;
        Self::budget(transport.lease().deadline_ms, now, timeout_ms)?;
        let mut bytes = Vec::new();
        if let Err(e) = transport.initialized(pool, now, account, negotiated, policy, &mut bytes) {
            return Err(self.reject_dispatch(pool, transport, e.into()));
        }
        let now = clock();
        if let Err(e) = pool.revalidate(now, transport.lease(), account, negotiated, policy) {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        let duration = match Self::budget(transport.lease().deadline_ms, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        self.active(pool, clock(), transport)?;
        Ok(())
    }

    /// Principal-reviewed request path. Recheck the exact lease and host
    /// authorization after staging and after physical I/O. A staged ticket
    /// is never replayed if authority or the operation deadline is lost.
    async fn send_reviewed_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        operation: codex::Operation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        params: Map<String, Value>,
        deadline: u64,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = deadline.min(transport.lease().deadline_ms);
        Self::budget(deadline, now, timeout_ms)?;
        let mut bytes = Vec::new();
        let ticket = match transport.send(
            pool,
            now,
            operation,
            account,
            negotiated,
            policy,
            Some(params),
            &mut bytes,
        ) {
            Ok(ticket) => ticket,
            Err(e) => return Err(self.reject_dispatch(pool, transport, e.into())),
        };
        let now = clock();
        if let Err(e) = pool.revalidate(now, transport.lease(), account, negotiated, policy) {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let duration = match Self::budget(deadline, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        if let Err(e) = Self::budget(deadline, now, timeout_ms) {
            return Err(self.io_failed(pool, transport, e));
        }
        Ok(ticket)
    }

    /// Start or resume only the narrow, reviewed read-only thread profile.
    pub async fn open_thread_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        review: codex::wire_v2::threads::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = transport.lease().deadline_ms.min(review.expires_ms);
        Self::budget(deadline, now, timeout_ms)?;
        let (operation, params) =
            transport.prepare_thread(pool, now, review, account, negotiated, policy)?;
        let result = self
            .send_reviewed_pinned(
                pool, transport, operation, account, negotiated, policy, params, deadline, decoder,
                host, timeout_ms, clock,
            )
            .await;
        match result {
            Ok(ticket) => Ok(ticket),
            Err(error) => Err(self.io_failed(pool, transport, error)),
        }
    }

    /// Explicit new-thread workspace-write lab. No existing history upgrade,
    /// no network, extra root or session grants. Host proves containment.
    pub async fn open_write_thread_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        review: codex::wire_v2::threads::Review,
        write: codex::wire_v2::threads::WriteReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = transport
            .lease()
            .deadline_ms
            .min(write.expires_ms)
            .min(review.expires_ms);
        Self::budget(deadline, now, timeout_ms)?;
        let (operation, params) = transport.prepare_thread_mode(
            pool,
            now,
            review,
            Some(write),
            account,
            negotiated,
            policy,
        )?;
        match self
            .send_reviewed_pinned(
                pool, transport, operation, account, negotiated, policy, params, deadline, decoder,
                host, timeout_ms, clock,
            )
            .await
        {
            Ok(ticket) => Ok(ticket),
            Err(e) => Err(self.io_failed(pool, transport, e)),
        }
    }

    /// Explicit native-owned automatic compaction configuration at start
    /// or resume. No global setting change; normal read-only default remains.
    pub async fn open_thread_auto_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        review: codex::wire_v2::threads::Review,
        write: Option<codex::wire_v2::threads::WriteReview>,
        auto: codex::wire_v2::auto_compact::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = transport
            .lease()
            .deadline_ms
            .min(auto.expires_ms)
            .min(review.expires_ms)
            .min(write.as_ref().map_or(u64::MAX, |r| r.expires_ms));
        Self::budget(deadline, now, timeout_ms)?;
        let (operation, params) = transport.prepare_thread_options(
            pool,
            now,
            review,
            write,
            Some(auto),
            account,
            negotiated,
            policy,
        )?;
        match self
            .send_reviewed_pinned(
                pool, transport, operation, account, negotiated, policy, params, deadline, decoder,
                host, timeout_ms, clock,
            )
            .await
        {
            Ok(ticket) => Ok(ticket),
            Err(e) => Err(self.io_failed(pool, transport, e)),
        }
    }
    /// Typed auto-owned turn, with fresh effective profile and identity
    /// before both staging and physical write. No manual auto RPC loop.
    pub async fn send_text_auto_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        text: &str,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        self.send_text_auto_pinned_until(
            pool,
            transport,
            text,
            account,
            negotiated,
            policy,
            u64::MAX,
            decoder,
            host,
            timeout_ms,
            clock,
        )
        .await
    }

    pub(crate) async fn send_text_auto_pinned_until(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        text: &str,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        review_expires_ms: u64,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let expires = transport
            .auto_compaction()
            .ok_or(Error::Review)?
            .expires_ms();
        let deadline = transport
            .lease()
            .deadline_ms
            .min(expires)
            .min(review_expires_ms);
        Self::budget(deadline, now, timeout_ms)?;
        let mut bytes = Vec::new();
        let ticket = match transport.send_auto_text(
            pool, now, text, account, negotiated, policy, decoder, host, &mut bytes,
        ) {
            Ok(ticket) => ticket,
            Err(e) => return Err(self.reject_dispatch(pool, transport, e.into())),
        };
        let now = clock();
        if let Err(e) = pool.revalidate(now, transport.lease(), account, negotiated, policy) {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let duration = match Self::budget(deadline, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        if let Err(e) = Self::budget(deadline, now, timeout_ms) {
            return Err(self.io_failed(pool, transport, e));
        }
        Ok(ticket)
    }

    /// No arbitrary thread id, provider, tier or policy override. This
    /// proof still does not replace Book::bind_native or effect review.
    pub async fn send_text_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        text: &str,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        self.send_text_pinned_until(
            pool,
            transport,
            text,
            account,
            negotiated,
            policy,
            u64::MAX,
            decoder,
            host,
            timeout_ms,
            clock,
        )
        .await
    }

    pub(crate) async fn send_text_pinned_until(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        text: &str,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        review_expires_ms: u64,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let proof = transport.verified_native(pool, now, account, negotiated, policy)?;
        if !transport.history_ready() {
            return Err(Error::Review);
        }
        let params = codex::wire_v2::requests::start_text(proof.wire_id(), text)?;
        let deadline = transport.lease().deadline_ms.min(review_expires_ms);
        self.send_reviewed_pinned(
            pool,
            transport,
            codex::Operation::StartTurn,
            account,
            negotiated,
            policy,
            params,
            deadline,
            decoder,
            host,
            timeout_ms,
            clock,
        )
        .await
    }

    /// One explicit usage read for the loaded thread; no automatic polling.
    pub async fn read_quota_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let proof = transport.verified_native(pool, now, account, negotiated, policy)?;
        let params = codex::wire_v2::requests::rate_limits(proof.wire_id())?;
        let deadline = transport.lease().deadline_ms;
        self.send_reviewed_pinned(
            pool,
            transport,
            codex::Operation::RateLimits,
            account,
            negotiated,
            policy,
            params,
            deadline,
            decoder,
            host,
            timeout_ms,
            clock,
        )
        .await
    }

    /// Explicit local transcript capture; metadata-only remains default.
    pub fn enable_history_text_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        now: u64,
        review: codex::wire_v2::history_text::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
    ) -> Result<(), Error> {
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        transport.enable_history_text(pool, now, review, account, negotiated, policy)?;
        Ok(())
    }

    /// Send the next history page request; callers poll_pinned for the reply.
    /// No background pagination, replay, or implicit user message.
    pub async fn read_history_page_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Option<codex::Ticket>, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = transport.history_request_deadline();
        Self::budget(deadline, now, timeout_ms)?;
        let Some((operation, params)) =
            transport.prepare_history(pool, now, account, negotiated, policy)?
        else {
            return Ok(None);
        };
        match self
            .send_reviewed_pinned(
                pool, transport, operation, account, negotiated, policy, params, deadline, decoder,
                host, timeout_ms, clock,
            )
            .await
        {
            Ok(ticket) => Ok(Some(ticket)),
            Err(error) => Err(self.io_failed(pool, transport, error)),
        }
    }

    /// Reverse lookup must round-trip to the active native turn; no caller
    /// supplied arbitrary target or automatic retry.
    pub async fn interrupt_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let proof = transport.verified_native(pool, now, account, negotiated, policy)?;
        let turn = transport.native_turn().ok_or(Error::State)?;
        let raw = host.wire_turn(turn)?;
        if host.turn(&raw)? != *turn {
            return Err(Error::Review);
        }
        let params = codex::wire_v2::requests::interrupt(proof.wire_id(), &raw)?;
        let deadline = transport.lease().deadline_ms;
        self.send_reviewed_pinned(
            pool,
            transport,
            codex::Operation::Interrupt,
            account,
            negotiated,
            policy,
            params,
            deadline,
            decoder,
            host,
            timeout_ms,
            clock,
        )
        .await
    }

    /// Read one chunk and use the pinned decoder, including the thread
    /// configuration reply; no fallback to a permissive decoder.
    pub async fn poll_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
        decoder: &mut codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<ReadProgress, Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let duration = Self::budget(transport.lease().deadline_ms, now, timeout_ms)?;
        let mut bytes = [0; READ_BYTES];
        self.interrupted_io = true;
        let result = match self.output.as_mut() {
            Some(output) => tokio::time::timeout(duration, output.read(&mut bytes)).await,
            None => return Err(self.io_failed(pool, transport, Error::State)),
        };
        self.interrupted_io = false;
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        match result {
            Err(_) => Ok(ReadProgress::Idle),
            Ok(Ok(0)) => {
                let _ = transport.disconnected(pool, now);
                Err(self.io_failed(pool, transport, Error::Disconnected))
            }
            Ok(Ok(n)) => {
                let connection = transport.connection().clone();
                match transport.receive_pinned(
                    pool,
                    now,
                    &connection,
                    &bytes[..n],
                    decoder,
                    host,
                    evidence,
                ) {
                    Ok(n) => Ok(ReadProgress::Frames(n)),
                    Err(e) => Err(self.io_failed(pool, transport, e.into())),
                }
            }
            Ok(Err(_)) => Err(self.io_failed(pool, transport, Error::Io)),
        }
    }

    /// Deliver only a one-shot approval generated by Transport. If the
    /// physical write is interrupted, the worker remains unresolved.
    pub async fn answer_approval(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        challenge: &super::dispatch::transport::approval::Challenge,
        decision: super::dispatch::transport::approval::Decision,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy_revision: Digest,
        policy: &ai_tool_broker::Policy,
        grant: Option<ai_tool_broker::Approval>,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.active(pool, now, transport)?;
        Self::budget(
            transport.lease().deadline_ms.min(challenge.expires_ms()),
            now,
            timeout_ms,
        )?;
        let mut bytes = Vec::new();
        if let Err(e) = transport.answer_approval(
            pool,
            now,
            challenge,
            decision,
            account,
            negotiated,
            policy_revision,
            policy,
            grant,
            &mut bytes,
        ) {
            return Err(self.reject_dispatch(pool, transport, e.into()));
        }
        let now = clock();
        if let Err(e) =
            pool.revalidate(now, transport.lease(), account, negotiated, policy_revision)
        {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        let duration = match Self::budget(
            transport.lease().deadline_ms.min(challenge.expires_ms()),
            now,
            timeout_ms,
        ) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        self.active(pool, clock(), transport)?;
        Ok(())
    }

    /// Pinned one-shot response: fresh authentication and independent effect
    /// review before staging and immediately before physical write.
    pub async fn answer_approval_pinned(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        challenge: &super::dispatch::transport::approval::Challenge,
        decision: super::dispatch::transport::approval::Decision,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy_revision: Digest,
        policy: &ai_tool_broker::Policy,
        grant: Option<ai_tool_broker::Approval>,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        let deadline = transport.lease().deadline_ms.min(challenge.expires_ms());
        Self::budget(deadline, now, timeout_ms)?;
        let mut bytes = Vec::new();
        if let Err(e) = transport.answer_approval_pinned(
            pool,
            now,
            challenge,
            decision,
            account,
            negotiated,
            policy_revision,
            policy,
            grant,
            decoder,
            host,
            &mut bytes,
        ) {
            return Err(self.reject_dispatch(pool, transport, e.into()));
        }
        let now = clock();
        if let Err(e) =
            pool.revalidate(now, transport.lease(), account, negotiated, policy_revision)
        {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        if let Err(e) = transport.check_pinned_auth(pool, now, decoder, host) {
            return Err(self.io_failed(pool, transport, e.into()));
        }
        if decision == super::dispatch::transport::approval::Decision::AcceptOnce {
            if let Err(e) = host.revalidate_approval(challenge, now) {
                return Err(self.io_failed(pool, transport, e.into()));
            }
        }
        let duration = match Self::budget(deadline, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.io_failed(pool, transport, e)),
        };
        self.write_staged(pool, transport, &bytes, duration).await?;
        let now = clock();
        self.revalidate_pinned_auth(pool, transport, now, decoder, host)?;
        if let Err(e) = Self::budget(deadline, now, timeout_ms) {
            return Err(self.io_failed(pool, transport, e));
        }
        Ok(())
    }

    /// Read at most one fixed-size chunk; idle poll does not invent a
    /// terminal or reset the lifecycle deadline. Decoder/sink remain trusted.
    pub async fn poll(
        &mut self,
        pool: &mut Pool,
        transport: &mut Transport,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
        decode: impl FnMut(codex::Incoming, &str) -> Result<Decoded, WireError>,
        evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<ReadProgress, Error> {
        let now = clock();
        self.active(pool, now, transport)?;
        let duration = Self::budget(transport.lease().deadline_ms, now, timeout_ms)?;
        let mut bytes = [0; READ_BYTES];
        self.interrupted_io = true;
        let result = match self.output.as_mut() {
            Some(output) => tokio::time::timeout(duration, output.read(&mut bytes)).await,
            None => return Err(self.io_failed(pool, transport, Error::State)),
        };
        self.interrupted_io = false;
        let now = clock();
        self.active(pool, now, transport)?;
        match result {
            Err(_) => Ok(ReadProgress::Idle),
            Ok(Ok(0)) => {
                let _ = transport.disconnected(pool, now);
                Err(self.io_failed(pool, transport, Error::Disconnected))
            }
            Ok(Ok(n)) => {
                let connection = transport.connection().clone();
                match transport.receive(pool, now, &connection, &bytes[..n], decode, evidence) {
                    Ok(n) => Ok(ReadProgress::Frames(n)),
                    Err(e) => Err(self.io_failed(pool, transport, e.into())),
                }
            }
            Ok(Err(_)) => Err(self.io_failed(pool, transport, Error::Io)),
        }
    }

    /// Exact stop intent only. Reaping the direct child is NOT proof that
    /// descendants or resources are gone; never calls Pool::exit itself.
    /// Stop the exact child, then require independent process-tree cleanup.
    /// On absent/expired/mismatched evidence the Pool retains ownership;
    /// no journal release, reconciliation, or automatic retry is implied.
    pub async fn stop_reviewed(
        &mut self,
        pool: &mut Pool,
        stop: Stop,
        mut clock: impl FnMut() -> u64,
        review: impl FnOnce(&ExitScope, DirectExit, u64) -> Result<ExitReview, Error>,
    ) -> Result<DirectExit, Error> {
        let now = clock();
        pool.advance(now)?;
        if stop.worker != self.start.worker {
            return Err(Error::State);
        }
        let scope = ExitScope::current(pool, stop)?;
        if scope.release != self.start.release || scope.profile != self.start.profile_root {
            return Err(Error::Review);
        }
        let direct = self.stop(pool, now, stop).await?;
        let exited_ms = clock();
        pool.advance(exited_ms)?;
        if exited_ms < now || exited_ms >= stop.deadline_ms {
            return Err(Error::Timeout);
        }
        let receipt = review(&scope, direct, exited_ms)?;
        self.tree.verify_cleanup_barrier()?;
        receipt.accept(pool, &scope, direct, exited_ms, clock())?;
        Ok(direct)
    }

    /// Signal the owned direct child and close its pipes immediately.
    /// This does not certify process-tree exit. Stop/reap remains mandatory.
    /// Safe to repeat for the same stopping incarnation, never another run.
    pub fn request_stop(&mut self, pool: &mut Pool, now: u64, stop: Stop) -> Result<(), Error> {
        pool.advance(now)?;
        if stop.worker != self.start.worker
            || !matches!(&pool.worker(stop.worker)?.state, State::Stopping(current) if current == &stop)
        {
            return Err(Error::State);
        }
        Self::budget(stop.deadline_ms, now, MAX_IO_MS)?;
        self.closed = true;
        self.parked.take();
        self.input.take();
        self.output.take();
        self.tree.signal(&mut self.child)
    }

    /// Emergency physical signal for an exact locally owned worker. Used
    /// only after central revocation/expiry when a stop intent could not
    /// be issued. No Pool exit, release, or evidence is synthesized.
    pub(super) fn emergency_stop(&mut self, worker: WorkerId) -> Result<(), Error> {
        if worker != self.start.worker {
            return Err(Error::State);
        }
        self.closed = true;
        self.parked.take();
        self.input.take();
        self.output.take();
        self.tree.signal(&mut self.child)
    }

    pub async fn stop(
        &mut self,
        pool: &mut Pool,
        now: u64,
        stop: Stop,
    ) -> Result<DirectExit, Error> {
        self.request_stop(pool, now, stop)?;
        let duration = Self::budget(stop.deadline_ms, now, MAX_IO_MS)?;
        let wall = tokio::time::Instant::now() + duration;
        let code = self.tree.stop(&mut self.child, wall).await?;
        Ok(DirectExit {
            worker: stop.worker,
            code,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::super::{AccessReview, Admission, Limits};
    use super::*;
    use crate::{
        AccountId, AccountKey, AccountState, Billing, Binding, Capabilities, Mode, ModelId,
        NegotiationId, ProviderId, Scope, Selection, ThreadBinding, ThreadId, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, RunId, Support, Version, WorkspaceId};

    pub(super) fn fixture() -> (Pool, Start, AccountSnapshot, Negotiated) {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let key = AccountKey {
            owner,
            provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse("account").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: key.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let n = Negotiated {
            account: key.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(
            Selection {
                scope,
                account: key,
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &a,
            &n,
            0,
        )
        .unwrap();
        let thread = ThreadBinding::new(
            ThreadId::parse("thread").unwrap(),
            b.clone(),
            ThreadOrigin::New,
        )
        .unwrap();
        let review = AccessReview {
            binding: b,
            surface: Surface::CodexAppServer,
            release: [2; 32],
            profile_root: [3; 32],
            native_identity: [4; 32],
            policy_revision: [5; 32],
            evidence: EvidenceId::parse("review").unwrap(),
            reviewed_at_ms: 0,
            expires_at_ms: 100,
            distribution_authorized: true,
        };
        let mut p = Pool::new(
            [1; 32],
            Limits {
                workers: 1,
                startup_ms: 20,
                run_ms: 30,
                idle_ms: 10,
                stop_ms: 10,
            },
            0,
        )
        .unwrap();
        let Admission::Start(start) = p
            .admit(
                1,
                RunId::parse("run").unwrap(),
                thread,
                review,
                &a,
                &n,
                true,
            )
            .unwrap()
        else {
            panic!("start");
        };
        (p, start, a, n)
    }
    fn spec(start: Start) -> Prepared {
        // Private unit fixture: tests the claim only, not executable or I/O.
        Prepared {
            start,
            executable: PathBuf::from("fixture"),
            expected: [8; 32],
            profile: PathBuf::from("profile"),
            cwd: PathBuf::from("workspace"),
            system_root: None,
            fingerprint: [9; 32],
        }
    }
    fn review() -> LaunchReview {
        LaunchReview {
            fingerprint: [9; 32],
            evidence: EvidenceId::parse("launch").unwrap(),
            expires_ms: 20,
            confirmed: true,
            release_verified: true,
            profile_verified: true,
        }
    }
    #[test]
    fn exhausted_revocation_index_quarantines_existing_worker_and_blocks_admission() {
        let (mut pool, start, account, negotiated) = fixture();
        for i in 0..super::super::MAX_RUN_IDS {
            let mut other = account.key.clone();
            other.account = AccountId::parse(&format!("other-{i}")).unwrap();
            pool.revoke(2, &other).unwrap();
        }
        let view = pool.views()[0].clone();
        let access = pool.worker(start.worker).unwrap().review.clone();
        assert_eq!(
            pool.revoke(3, &account.key),
            Err(super::super::Error::Limit)
        );
        assert!(pool.admission_blocked());
        assert_eq!(pool.views()[0].phase, super::super::Phase::Quarantined);
        assert!(pool.views()[0].requires_reconciliation);
        assert!(pool.stage().admission_blocked());
        assert!(
            pool.admit(
                4,
                RunId::parse("next").unwrap(),
                view.thread,
                access,
                &account,
                &negotiated,
                true
            )
            .is_err()
        );
    }
    #[test]
    fn revocation_preserves_the_in_flight_physical_stop() {
        let (mut pool, start, account, _) = fixture();
        let stop = pool.stop(2, start.worker).unwrap();
        assert_eq!(pool.revoke(3, &account.key).unwrap(), vec![start.worker]);
        assert_eq!(ExitScope::current(&pool, stop).unwrap().stop, stop);
        assert!(pool.views()[0].requires_reconciliation);
    }
    #[test]
    fn cleanup_requires_exact_stop_and_independent_tree_evidence() {
        let (mut pool, start, _, _) = fixture();
        let stop = pool.stop(2, start.worker).unwrap();
        let scope = ExitScope::current(&pool, stop).unwrap();
        let direct = DirectExit {
            worker: start.worker,
            code: Some(0),
        };
        let receipt = |tree, attempt| {
            let mut observed = scope.clone();
            observed.stop.attempt = attempt;
            ExitReview {
                scope: observed,
                direct,
                evidence: EvidenceId::parse("cleanup").unwrap(),
                observed_ms: 3,
                expires_ms: stop.deadline_ms,
                process_tree_gone: tree,
                handles_released: true,
                callbacks_drained: true,
            }
        };
        assert!(
            receipt(false, stop.attempt)
                .accept(&mut pool, &scope, direct, 3, 3)
                .is_err()
        );
        assert!(
            receipt(true, stop.attempt + 1)
                .accept(&mut pool, &scope, direct, 3, 3)
                .is_err()
        );
        assert_eq!(pool.views().len(), 1);
        receipt(true, stop.attempt)
            .accept(&mut pool, &scope, direct, 3, 3)
            .unwrap();
        assert!(pool.views().is_empty());
        assert_eq!(pool.retired().count(), 1);
        assert!(pool.retired().next().unwrap().reconciliation.is_none());
        assert!(
            receipt(true, stop.attempt)
                .accept(&mut pool, &scope, direct, 3, 3)
                .is_err()
        );
    }
    #[test]
    fn cleanup_evidence_cannot_extend_stop_deadline() {
        let (mut pool, start, _, _) = fixture();
        let stop = pool.stop(2, start.worker).unwrap();
        let scope = ExitScope::current(&pool, stop).unwrap();
        let direct = DirectExit {
            worker: start.worker,
            code: None,
        };
        let review = ExitReview {
            scope: scope.clone(),
            direct,
            evidence: EvidenceId::parse("cleanup").unwrap(),
            observed_ms: 3,
            expires_ms: stop.deadline_ms + 1,
            process_tree_gone: true,
            handles_released: true,
            callbacks_drained: true,
        };
        assert!(review.accept(&mut pool, &scope, direct, 3, 3).is_err());
        assert_eq!(pool.views().len(), 1);
    }
    #[test]
    fn claimed_launch_cannot_be_abandoned_as_never_started() {
        let (mut pool, start, account, negotiated) = fixture();
        let prepared = spec(start.clone());
        let thread = pool.views()[0].thread.clone();
        claim(&mut pool, 2, &prepared, &review(), &account, &negotiated).unwrap();
        assert_eq!(
            pool.abandon_unlaunched(
                3,
                start.worker,
                &thread,
                &start.run,
                EvidenceId::parse("absence").unwrap()
            ),
            Err(super::super::Error::Denied)
        );
        assert_eq!(pool.views().len(), 1);
        assert_eq!(pool.retired().count(), 0);
    }
    #[test]
    fn exact_launch_claim_is_single_use() {
        let (mut p, start, a, n) = fixture();
        let s = spec(start);
        assert!(claim(&mut p, 2, &s, &review(), &a, &n).is_ok());
        assert_eq!(claim(&mut p, 2, &s, &review(), &a, &n), Err(Error::State));
    }
    #[test]
    fn launch_review_and_account_are_rechecked() {
        let (mut p, start, mut a, n) = fixture();
        let s = spec(start);
        let mut r = review();
        r.fingerprint = [1; 32];
        assert_eq!(claim(&mut p, 2, &s, &r, &a, &n), Err(Error::Review));
        a.state = AccountState::Revoked;
        assert!(claim(&mut p, 2, &s, &review(), &a, &n).is_err());
        assert!(!p.worker(s.start.worker).unwrap().launch_claimed);
    }
    #[test]
    fn old_or_overlong_review_never_claims() {
        let (mut p, start, a, n) = fixture();
        let s = spec(start);
        let mut r = review();
        r.expires_ms = 22;
        assert_eq!(claim(&mut p, 2, &s, &r, &a, &n), Err(Error::Review));
        assert_eq!(claim(&mut p, 20, &s, &review(), &a, &n), Err(Error::Review));
    }
    #[test]
    fn file_hash_and_path_overlap_are_checked() {
        let temp = tempfile::tempdir().unwrap();
        let binary = temp.path().join("codex.exe");
        fs::write(&binary, b"fixture").unwrap();
        let profile = temp.path().join("profile");
        fs::create_dir(&profile).unwrap();
        let cwd = temp.path().join("cwd");
        fs::create_dir(&cwd).unwrap();
        let sys = temp.path().join("system");
        fs::create_dir(&sys).unwrap();
        let system = if cfg!(windows) {
            Some(sys.as_path())
        } else {
            None
        };
        let (_, start, _, _) = fixture();
        let digest = hash_file(&binary).unwrap();
        assert!(matches!(
            Prepared::new(start.clone(), &binary, digest, &profile, &profile, system),
            Err(Error::Path)
        ));
        assert!(matches!(
            Prepared::new(start.clone(), &binary, [99; 32], &profile, &cwd, system),
            Err(Error::ChangedExecutable)
        ));
        let prepared = Prepared::new(start, &binary, digest, &profile, &cwd, system).unwrap();
        fs::write(&binary, b"changed").unwrap();
        assert_eq!(prepared.verify_files(), Err(Error::ChangedExecutable));
    }
    #[test]
    fn io_budget_never_extends_lease() {
        assert_eq!(Process::budget(10, 8, 30), Ok(Duration::from_millis(2)));
        assert_eq!(Process::budget(10, 10, 30), Err(Error::Timeout));
        assert_eq!(Process::budget(10, 8, 0), Err(Error::Limit));
    }
    #[test]
    fn failed_launch_keeps_exact_worker_quarantined() {
        let (mut p, start, a, n) = fixture();
        let s = spec(start.clone());
        claim(&mut p, 2, &s, &review(), &a, &n).unwrap();
        quarantine_start(&mut p, &start);
        assert_eq!(p.views()[0].phase, super::super::Phase::Quarantined);
        assert!(p.views()[0].requires_reconciliation);
    }
}
