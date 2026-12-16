//! Separate physical Codex OAuth onboarding child. No inference lease,
//! arbitrary RPC, account switch, secret read, export or automatic login.
//! The principal host must durably claim profile exclusivity before spawn
//! and retain it across crashes, cancellation and ambiguous exit.
use super::{Error, MAX_IO_MS, READ_BYTES, auth_tree::Tree, canonical, field, hash_file, overlap};
use crate::codex::wire_v2::{self, auth};
use crate::codex::{
    checkpoint::Anchor,
    profile_journal::{ActivationReview, AnchorStore, Journal},
};
use crate::lifecycle::Digest;
use crate::{codex, framing};
use ai_domain::EvidenceId;
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, ChildStdin, ChildStdout},
};

/// No paths or account identifiers in Debug output. The host verifies
/// ACLs, aliases, parent directories, registry reservation and release.
pub struct Prepared {
    review: auth::Review,
    executable: PathBuf,
    binary: Digest,
    profile: PathBuf,
    cwd: PathBuf,
    system_root: Option<PathBuf>,
    fingerprint: Digest,
}
impl Prepared {
    pub fn new(
        review: auth::Review,
        executable: &Path,
        binary: Digest,
        profile: &Path,
        cwd: &Path,
        system_root: Option<&Path>,
    ) -> Result<Self, Error> {
        if review.first_rpc != 2 || binary == [0; 32] {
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
        if hash_file(&executable)? != binary {
            return Err(Error::ChangedExecutable);
        }
        let mut h = Sha256::new();
        field(
            &mut h,
            b"rust-ai/codex-oauth-child/v1;app-server;env-clear;stdio",
        );
        for bytes in [
            &review.release,
            &review.schema,
            &review.profile_root,
            &review.policy_revision,
            &binary,
        ] {
            field(&mut h, bytes);
        }
        for s in [
            review.account.owner.as_str(),
            review.account.provider.as_str(),
            review.account.account.as_str(),
            review.connection.as_str(),
            review.evidence.as_str(),
        ] {
            field(&mut h, s.as_bytes());
        }
        field(&mut h, &review.observed_ms.to_le_bytes());
        field(&mut h, &review.expires_ms.to_le_bytes());
        field(&mut h, &review.first_rpc.to_le_bytes());
        if let Some(identity) = review.expected_identity {
            field(&mut h, &identity);
        }
        for p in [&executable, &profile, &cwd] {
            field(&mut h, p.to_str().ok_or(Error::Path)?.as_bytes());
        }
        if let Some(p) = &system_root {
            field(&mut h, p.to_str().ok_or(Error::Path)?.as_bytes());
        }
        Ok(Self {
            review,
            executable,
            binary,
            profile,
            cwd,
            system_root,
            fingerprint: h.finalize().into(),
        })
    }
    pub fn review(&self) -> &auth::Review {
        &self.review
    }
    pub fn fingerprint(&self) -> Digest {
        self.fingerprint
    }
    pub fn executable(&self) -> &Path {
        &self.executable
    }
    pub fn profile(&self) -> &Path {
        &self.profile
    }
    pub fn cwd(&self) -> &Path {
        &self.cwd
    }
    pub fn binary(&self) -> Digest {
        self.binary
    }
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
        if hash_file(&self.executable)? != self.binary {
            return Err(Error::ChangedExecutable);
        }
        Ok(())
    }
}

/// A durable external profile claim. Implementations must atomically
/// reserve the exact registry slot, path and connection across ALL
/// onboarding/inference processes. A process drop never releases it.
pub trait Host: auth::Host {
    fn claim_launch(&mut self, prepared: &Prepared, now: u64) -> Result<EvidenceId, Error>;
    fn check_claim(&mut self, prepared: &Prepared, claim: &EvidenceId, now: u64) -> bool;
    /// Record the physical outcome as uncertain; retain the durable claim.
    fn launch_uncertain(&mut self, prepared: &Prepared, claim: &EvidenceId);
    /// Fresh host-generated evidence for an exact ambiguous claim. The
    /// local durable hold remains locked even when this is unavailable.
    fn uncertainty_evidence(
        &mut self,
        _prepared: &Prepared,
        _claim: &EvidenceId,
        _now: u64,
    ) -> Result<EvidenceId, Error> {
        Err(Error::Review)
    }
    /// Read back the centrally staged registration after local anchor
    /// publication. Central admission must also require final local Ready.
    fn confirm_registration(
        &mut self,
        _prepared: &Prepared,
        _claim: &EvidenceId,
        _staged: &EvidenceId,
        _anchor: Anchor,
        _now: u64,
    ) -> Result<ActivationReview, Error> {
        Err(Error::Review)
    }
    fn verify_initialized(
        &mut self,
        prepared: &Prepared,
        response: &wire_v2::startup::InitializeResponse,
    ) -> bool;
    /// Verify the entire child tree/resources and durable native profile
    /// after actual exit. Must not register/release the profile here.
    fn verify_exit(
        &mut self,
        prepared: &Prepared,
        claim: &EvidenceId,
        exit: Exit,
        successful_login: bool,
        now: u64,
    ) -> Result<EvidenceId, Error>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
}
/// No claim that a registry row exists. The host must atomically persist
/// the exact receipt and release/transfer the claim after final review.
pub struct Registration {
    pub receipt: auth::Receipt,
    pub claim: EvidenceId,
    pub exit_evidence: EvidenceId,
    pub fingerprint: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Progress {
    Idle,
    Frames(usize),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    ReadAccount,
    StartConfirmed,
    Cancel,
}
#[derive(Deserialize)]
struct InitReply {
    result: wire_v2::startup::InitializeResponse,
}

pub(super) fn initialize_frame() -> Result<Vec<u8>, Error> {
    let params = wire_v2::requests::initialize(env!("CARGO_PKG_VERSION"))?;
    frame(json!({"id":1,"method":"initialize","params":params}))
}
pub(super) fn initialized_frame() -> Result<Vec<u8>, Error> {
    frame(json!({"method":"initialized"}))
}
fn frame(value: Value) -> Result<Vec<u8>, Error> {
    let mut b = serde_json::to_vec(&value).map_err(|_| Error::Review)?;
    b.push(b'\n');
    if b.len() > framing::MAX_FRAME_BYTES {
        return Err(Error::Limit);
    }
    Ok(b)
}
pub(super) fn init_reply(line: &str) -> Result<wire_v2::startup::InitializeResponse, Error> {
    if codex::classify_line(line.as_bytes()) != Ok(codex::Incoming::Success(1)) {
        return Err(Error::Review);
    }
    let InitReply { result } = serde_json::from_str(line).map_err(|_| Error::Review)?;
    if result.codex_home().is_empty()
        || result.codex_home().len() > 4096
        || result.codex_home().contains('\0')
        || result.user_agent().is_empty()
        || result.platform_family().is_empty()
        || result.platform_os().is_empty()
    {
        return Err(Error::Review);
    }
    Ok(result)
}
fn budget(deadline: u64, now: u64, timeout: u64) -> Result<Duration, Error> {
    if timeout == 0 || timeout > MAX_IO_MS {
        return Err(Error::Limit);
    }
    Ok(Duration::from_millis(
        deadline
            .checked_sub(now)
            .filter(|n| *n > 0)
            .ok_or(Error::Timeout)?
            .min(timeout),
    ))
}

/// Unique owner of direct child, incremental decoder and protocol attempt.
/// No generic process/pipe handles are exported. Drop requests direct-child
/// termination only; host journal/reconciliation must handle descendants.
pub struct LoginProcess {
    prepared: Prepared,
    claim: EvidenceId,
    attempt: auth::Attempt,
    child: Child,
    tree: Tree,
    input: Option<ChildStdin>,
    output: Option<ChildStdout>,
    frames: framing::Decoder,
    last_now: u64,
    initialized: bool,
    interrupted: bool,
    failed: bool,
    exit: Option<Exit>,
    handed_off: bool,
}
impl LoginProcess {
    fn launch(
        prepared: Prepared,
        decoder: &wire_v2::Decoder,
        host: &mut impl Host,
        mut tree: Tree,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        prepared.verify_files()?;
        tree.prepare(prepared.fingerprint())?;
        let now = clock();
        let attempt = auth::Attempt::new(
            prepared.review.clone(),
            decoder,
            wire_v2::SOURCE_COMMIT,
            now,
        )
        .map_err(|_| Error::Review)?;
        let frames = framing::Decoder::new(framing::MAX_FRAME_BYTES).map_err(|_| Error::Limit)?;
        if !host.revalidate(&prepared.review, now) {
            return Err(Error::Review);
        }
        let claim = host.claim_launch(&prepared, now)?;
        let result = (|| {
            if claim == prepared.review.evidence {
                return Err(Error::Review);
            }
            prepared.verify_files()?;
            let now = clock();
            if now >= prepared.review.expires_ms
                || !host.check_claim(&prepared, &claim, now)
                || !host.revalidate(&prepared.review, now)
            {
                return Err(Error::Review);
            }
            tree.prepare(prepared.fingerprint())?;
            let mut command = tree.command(
                &prepared.executable,
                prepared.binary,
                &prepared.profile,
                &prepared.cwd,
            )?;
            let now = clock();
            if now >= prepared.review.expires_ms
                || !host.check_claim(&prepared, &claim, now)
                || !host.revalidate(&prepared.review, now)
            {
                return Err(Error::Review);
            }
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
            let mut child = command.spawn().map_err(|_| Error::Io)?;
            tree.attach(&mut child)?;
            let (Some(input), Some(output)) = (child.stdin.take(), child.stdout.take()) else {
                let _ = tree.signal(&mut child);
                return Err(Error::Io);
            };
            Ok((child, input, output, now))
        })();
        match result {
            Ok((child, input, output, last_now)) => Ok(Self {
                prepared,
                claim,
                attempt,
                child,
                tree,
                input: Some(input),
                output: Some(output),
                frames,
                last_now,
                initialized: false,
                interrupted: false,
                failed: false,
                exit: None,
                handed_off: false,
            }),
            Err(e) => {
                host.launch_uncertain(&prepared, &claim);
                Err(e)
            }
        }
    }
    pub fn phase(&self) -> auth::Phase {
        self.attempt.phase()
    }
    pub fn initialized(&self) -> bool {
        self.initialized && !self.failed
    }
    fn fail(&mut self, host: &mut impl Host, e: Error) -> Error {
        if !self.failed && !self.handed_off {
            self.failed = true;
            self.attempt.fail();
            self.input.take();
            self.output.take();
            let _ = self.tree.signal(&mut self.child);
            host.launch_uncertain(&self.prepared, &self.claim);
        }
        e
    }
    fn live(&mut self, now: u64, host: &mut impl Host) -> Result<(), Error> {
        if self.handed_off {
            return Err(Error::State);
        }
        if self.failed || self.interrupted || self.exit.is_some() {
            return Err(self.fail(host, Error::State));
        }
        if now < self.last_now || now >= self.prepared.review.expires_ms {
            return Err(self.fail(host, Error::Timeout));
        }
        self.last_now = now;
        if !host.check_claim(&self.prepared, &self.claim, now)
            || !host.revalidate(&self.prepared.review, now)
        {
            return Err(self.fail(host, Error::Review));
        }
        if let Err(e) = self.tree.check(&mut self.child) {
            return Err(self.fail(host, e));
        }
        Ok(())
    }
    async fn write(
        &mut self,
        bytes: &[u8],
        duration: Duration,
        host: &mut impl Host,
    ) -> Result<(), Error> {
        if bytes.is_empty() || bytes.len() > framing::MAX_FRAME_BYTES {
            return Err(self.fail(host, Error::Limit));
        }
        self.interrupted = true;
        let result = match self.input.as_mut() {
            Some(input) => {
                tokio::time::timeout(duration, async {
                    input.write_all(bytes).await?;
                    input.flush().await
                })
                .await
            }
            None => return Err(self.fail(host, Error::State)),
        };
        match result {
            Ok(Ok(())) => {
                self.interrupted = false;
                Ok(())
            }
            Ok(Err(_)) => Err(self.fail(host, Error::Io)),
            Err(_) => Err(self.fail(host, Error::Timeout)),
        }
    }
    /// One pinned initialization. An unexpected frame or partially sent
    /// request cannot be retried on this process.
    pub async fn initialize(
        &mut self,
        host: &mut impl Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.live(now, host)?;
        if self.initialized {
            return Err(Error::State);
        }
        let duration = budget(self.prepared.review.expires_ms, now, timeout_ms)?;
        let wall = tokio::time::Instant::now() + duration;
        let result = self.initialize_inner(host, wall, &mut clock).await;
        match result {
            Ok(()) => Ok(()),
            Err(e) => Err(self.fail(host, e)),
        }
    }
    async fn initialize_inner(
        &mut self,
        host: &mut impl Host,
        wall: tokio::time::Instant,
        clock: &mut impl FnMut() -> u64,
    ) -> Result<(), Error> {
        self.live(clock(), host)?;
        self.interrupted = true;
        self.tree
            .release_gate(
                &mut self.child,
                self.input.as_mut().ok_or(Error::State)?,
                self.output.as_mut().ok_or(Error::State)?,
                wall,
            )
            .await?;
        self.interrupted = false;
        self.live(clock(), host)?;
        self.write(
            &initialize_frame()?,
            wall.saturating_duration_since(tokio::time::Instant::now()),
            host,
        )
        .await?;
        let response = loop {
            self.live(clock(), host)?;
            let mut bytes = [0; READ_BYTES];
            self.interrupted = true;
            let out = self.output.as_mut().ok_or(Error::State)?;
            let n = tokio::time::timeout_at(wall, out.read(&mut bytes))
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::Io)?;
            self.interrupted = false;
            if n == 0 {
                return Err(Error::Disconnected);
            }
            self.live(clock(), host)?;
            let mut response = None;
            self.frames
                .push(&bytes[..n], |line| {
                    if response.is_some() {
                        return Err(framing::Error::Consumer);
                    }
                    response = Some(init_reply(line).map_err(|_| framing::Error::Consumer)?);
                    Ok(())
                })
                .map_err(|_| Error::Review)?;
            if let Some(v) = response {
                if self.frames.pending_bytes() != 0 {
                    return Err(Error::Review);
                }
                break v;
            }
        };
        if canonical(Path::new(response.codex_home()), false)? != self.prepared.profile
            || !host.verify_initialized(&self.prepared, &response)
        {
            return Err(Error::Review);
        }
        self.live(clock(), host)?;
        self.write(
            &initialized_frame()?,
            wall.saturating_duration_since(tokio::time::Instant::now()),
            host,
        )
        .await?;
        self.live(clock(), host)?;
        self.initialized = true;
        Ok(())
    }
    /// Typed operation only. No raw params, IDs, login tokens or arbitrary
    /// RPC. StartConfirmed must originate from a fresh authenticated user act.
    pub async fn send(
        &mut self,
        action: Action,
        host: &mut impl Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.live(now, host)?;
        if !self.initialized {
            return Err(Error::State);
        }
        budget(self.prepared.review.expires_ms, now, timeout_ms)?;
        let mut bytes = Vec::new();
        let stage = |frame: &[u8]| {
            bytes.extend_from_slice(frame);
            Ok(())
        };
        let result = match action {
            Action::ReadAccount => self.attempt.read_account(now, host, stage),
            Action::StartConfirmed => self.attempt.start(now, host, true, stage),
            Action::Cancel => self.attempt.cancel(now, host, stage),
        };
        if result.is_err() {
            if self.attempt.phase() == auth::Phase::Reconcile {
                return Err(self.fail(host, Error::Review));
            }
            return Err(Error::State);
        }
        // Attempt has consumed the ID; expiry after staging must fence it.
        let now = clock();
        self.live(now, host)?;
        let duration = match budget(self.prepared.review.expires_ms, now, timeout_ms) {
            Ok(d) => d,
            Err(e) => return Err(self.fail(host, e)),
        };
        self.write(&bytes, duration, host).await?;
        self.live(clock(), host)
    }
    pub fn open_confirmed_browser(
        &mut self,
        host: &mut impl Host,
        now: u64,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.live(now, host)?;
        if !self.initialized || !confirmed {
            return Err(Error::State);
        }
        match self.attempt.open(now, host, confirmed) {
            Ok(()) => Ok(()),
            Err(_) if self.attempt.phase() == auth::Phase::Reconcile => {
                Err(self.fail(host, Error::Review))
            }
            Err(_) => Err(Error::State),
        }
    }
    /// Read at most one chunk, allowing the host to cancel/advance while the
    /// human uses the browser. Idle read is not proof of completed login.
    pub async fn poll(
        &mut self,
        host: &mut impl Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Progress, Error> {
        let now = clock();
        self.live(now, host)?;
        if !self.initialized {
            return Err(Error::State);
        }
        let duration = budget(self.prepared.review.expires_ms, now, timeout_ms)?;
        let mut bytes = [0; READ_BYTES];
        self.interrupted = true;
        let result = match self.output.as_mut() {
            Some(out) => tokio::time::timeout(duration, out.read(&mut bytes)).await,
            None => return Err(self.fail(host, Error::State)),
        };
        self.interrupted = false;
        let now = clock();
        self.live(now, host)?;
        match result {
            Err(_) => Ok(Progress::Idle),
            Ok(Ok(0)) => Err(self.fail(host, Error::Disconnected)),
            Ok(Err(_)) => Err(self.fail(host, Error::Io)),
            Ok(Ok(n)) => {
                let attempt = &mut self.attempt;
                let connection = &self.prepared.review.connection;
                let result = self.frames.push(&bytes[..n], |line| {
                    attempt
                        .receive(now, connection, line, host)
                        .map_err(|_| framing::Error::Consumer)
                });
                match result {
                    Ok(n) if self.attempt.phase() != auth::Phase::Reconcile => {
                        Ok(Progress::Frames(n))
                    }
                    _ => Err(self.fail(host, Error::Review)),
                }
            }
        }
    }
    async fn stop_child(&mut self, timeout_ms: u64) -> Result<Exit, Error> {
        if timeout_ms == 0 || timeout_ms > MAX_IO_MS {
            return Err(Error::Limit);
        }
        if let Some(exit) = self.exit {
            return Ok(exit);
        }
        self.input.take();
        self.output.take();
        self.interrupted = true;
        let wall = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
        let code = self.tree.stop(&mut self.child, wall).await?;
        let exit = Exit { code };
        self.exit = Some(exit);
        self.interrupted = false;
        Ok(exit)
    }
    /// A receipt stays private until physical exit and independent cleanup
    /// verification. Cancelled finish loses the receipt, never recreates it.
    pub async fn finish(
        &mut self,
        host: &mut impl Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Registration, Error> {
        let now = clock();
        self.live(now, host)?;
        if !self.initialized || self.phase() != auth::Phase::Verified {
            return Err(Error::State);
        }
        if self.frames.pending_bytes() != 0 {
            return Err(self.fail(host, Error::Review));
        }
        let duration = budget(self.prepared.review.expires_ms, now, timeout_ms)?;
        let receipt = self
            .attempt
            .take_receipt(now, host)
            .map_err(|_| Error::Review)?;
        let exit = match self.stop_child(duration.as_millis() as u64).await {
            Ok(exit) => exit,
            Err(e) => return Err(self.fail(host, e)),
        };
        let now = clock();
        if now < self.last_now
            || now >= self.prepared.review.expires_ms
            || !host.check_claim(&self.prepared, &self.claim, now)
            || !host.revalidate(&self.prepared.review, now)
        {
            return Err(self.fail(host, Error::Review));
        }
        let evidence = match host.verify_exit(&self.prepared, &self.claim, exit, true, now) {
            Ok(e) => e,
            Err(e) => return Err(self.fail(host, e)),
        };
        if let Err(e) = self.tree.verify_cleanup_barrier() {
            return Err(self.fail(host, e));
        }
        if evidence == self.claim
            || &evidence == receipt.evidence()
            || evidence == self.prepared.review.evidence
        {
            return Err(self.fail(host, Error::Review));
        }
        // Never unlock here. Registration must atomically commit the exact
        // credential generation and transfer the durable claim at the host.
        self.handed_off = true;
        Ok(Registration {
            receipt,
            claim: self.claim.clone(),
            exit_evidence: evidence,
            fingerprint: self.prepared.fingerprint,
        })
    }
    /// Always available for cleanup, including expired/revoked/cancelled
    /// attempts. Returns direct exit only; never authorization to reuse.
    pub async fn abort(&mut self, host: &mut impl Host, timeout_ms: u64) -> Result<Exit, Error> {
        if self.handed_off {
            return Err(Error::State);
        }
        self.fail(host, Error::State);
        self.stop_child(timeout_ms).await
    }
}

/// One journal-bound onboarding owner. The raw child cannot be launched
/// independently of this adapter. Registry authority is separate from the
/// local journal; a failed step never clears either reservation.
/// The owner must use the same local journal and anchor store throughout.
pub struct JournalLogin<'a, H: Host, S: AnchorStore> {
    process: LoginProcess,
    journal: &'a mut Journal,
    store: &'a mut S,
    authority: &'a mut H,
    blocked: bool,
}
struct JournalAuthority<'a, H, S> {
    journal: &'a mut Journal,
    store: &'a mut S,
    host: &'a mut H,
    last_now: u64,
}
impl<H: Host, S: AnchorStore> auth::Host for JournalAuthority<'_, H, S> {
    fn revalidate(&mut self, review: &auth::Review, now: u64) -> bool {
        if now < self.last_now {
            return false;
        }
        self.last_now = now;
        self.journal.require_published(self.store).is_ok() && self.host.revalidate(review, now)
    }
    fn verify_oauth_url(&mut self, url: &str, review: &auth::Review) -> bool {
        self.journal.require_published(self.store).is_ok()
            && self.host.verify_oauth_url(url, review)
    }
    fn open_browser(&mut self, url: &str) -> Result<(), auth::Error> {
        self.journal
            .require_published(self.store)
            .map_err(|_| auth::Error::Review)?;
        self.host.open_browser(url)
    }
    fn verify_account(
        &mut self,
        review: &auth::Review,
        account: auth::AccountView<'_>,
    ) -> Result<auth::Verification, auth::Error> {
        self.journal
            .require_published(self.store)
            .map_err(|_| auth::Error::Review)?;
        self.host.verify_account(review, account)
    }
}
impl<H: Host, S: AnchorStore> Host for JournalAuthority<'_, H, S> {
    fn claim_launch(&mut self, prepared: &Prepared, now: u64) -> Result<EvidenceId, Error> {
        self.journal
            .require_published(self.store)
            .map_err(|_| Error::Review)?;
        let claim = self.host.claim_launch(prepared, now)?;
        // Central reservation precedes the local append. If publication
        // fails, preserve the central reservation and report uncertainty.
        if self
            .journal
            .commit_onboarding(self.store, prepared, &claim, now)
            .is_err()
        {
            self.launch_uncertain(prepared, &claim);
            return Err(Error::Review);
        }
        Ok(claim)
    }
    fn check_claim(&mut self, prepared: &Prepared, claim: &EvidenceId, now: u64) -> bool {
        if now < self.last_now {
            return false;
        }
        self.last_now = now;
        self.journal.require_published(self.store).is_ok()
            && self.journal.check_onboarding(prepared, claim, now).is_ok()
            && self.host.check_claim(prepared, claim, now)
    }
    fn launch_uncertain(&mut self, prepared: &Prepared, claim: &EvidenceId) {
        if let Ok(evidence) = self
            .host
            .uncertainty_evidence(prepared, claim, self.last_now)
        {
            let _ = self.journal.commit_onboarding_uncertain(
                self.store,
                prepared,
                claim,
                self.last_now,
                &evidence,
            );
        }
        // Even if local publication is uncertain, notify the central host.
        self.host.launch_uncertain(prepared, claim);
    }
    fn verify_initialized(
        &mut self,
        prepared: &Prepared,
        response: &wire_v2::startup::InitializeResponse,
    ) -> bool {
        self.journal.require_published(self.store).is_ok()
            && self.host.verify_initialized(prepared, response)
    }
    fn verify_exit(
        &mut self,
        prepared: &Prepared,
        claim: &EvidenceId,
        exit: Exit,
        successful_login: bool,
        now: u64,
    ) -> Result<EvidenceId, Error> {
        if !self.check_claim(prepared, claim, now) {
            return Err(Error::Review);
        }
        self.host
            .verify_exit(prepared, claim, exit, successful_login, now)
    }
}
impl<'a, H: Host, S: AnchorStore> JournalLogin<'a, H, S> {
    #[cfg(any(test, feature = "codex-legacy-lab"))]
    pub fn launch(
        prepared: Prepared,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        Self::launch_tree(
            prepared,
            journal,
            store,
            decoder,
            authority,
            Tree::default(),
            &mut clock,
        )
    }
    /// Dedicated Linux cgroup bound to the exact OAuth launch fingerprint.
    /// No browser process is put in this group by the adapter.
    #[cfg(target_os = "linux")]
    pub fn launch_with_cgroup(
        prepared: Prepared,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        group: super::cgroup::Group,
        clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        if !group.has_gate() {
            return Err(Error::Review);
        }
        Self::launch_tree(
            prepared,
            journal,
            store,
            decoder,
            authority,
            Tree::with_group(group),
            clock,
        )
    }
    /// Windows dedicated anonymous job, tied to the exact login fingerprint.
    #[cfg(windows)]
    pub fn launch_with_job(
        prepared: Prepared,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        job: super::job::Group,
        clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        if !job.has_gate() {
            return Err(Error::Review);
        }
        Self::launch_tree(
            prepared,
            journal,
            store,
            decoder,
            authority,
            Tree::with_job(job),
            clock,
        )
    }
    fn launch_tree(
        prepared: Prepared,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        tree: Tree,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        let process = {
            let mut host = JournalAuthority {
                journal,
                store,
                host: authority,
                last_now: 0,
            };
            LoginProcess::launch(prepared, decoder, &mut host, tree, &mut clock)?
        };
        Ok(Self {
            process,
            journal,
            store,
            authority,
            blocked: false,
        })
    }
    pub fn phase(&self) -> auth::Phase {
        self.process.phase()
    }
    pub fn initialized(&self) -> bool {
        !self.blocked && self.process.initialized()
    }
    pub async fn initialize(
        &mut self,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        if self.blocked {
            return Err(Error::State);
        }
        let mut host = JournalAuthority {
            journal: self.journal,
            store: self.store,
            host: self.authority,
            last_now: self.process.last_now,
        };
        self.process.initialize(&mut host, timeout_ms, clock).await
    }
    pub async fn send(
        &mut self,
        action: Action,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        if self.blocked {
            return Err(Error::State);
        }
        let mut host = JournalAuthority {
            journal: self.journal,
            store: self.store,
            host: self.authority,
            last_now: self.process.last_now,
        };
        self.process
            .send(action, &mut host, timeout_ms, clock)
            .await
    }
    pub fn open_confirmed_browser(&mut self, now: u64, confirmed: bool) -> Result<(), Error> {
        if self.blocked {
            return Err(Error::State);
        }
        let mut host = JournalAuthority {
            journal: self.journal,
            store: self.store,
            host: self.authority,
            last_now: self.process.last_now,
        };
        self.process
            .open_confirmed_browser(&mut host, now, confirmed)
    }
    pub async fn poll(
        &mut self,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<Progress, Error> {
        if self.blocked {
            return Err(Error::State);
        }
        let mut host = JournalAuthority {
            journal: self.journal,
            store: self.store,
            host: self.authority,
            last_now: self.process.last_now,
        };
        self.process.poll(&mut host, timeout_ms, clock).await
    }
    /// Redacted internal readback for the owning application after successful
    /// registration. No receipt, URL, credentials or new grant is returned.
    pub fn activated_view(
        &mut self,
        now: u64,
    ) -> Result<crate::codex::profile_journal::View, Error> {
        if !self.blocked || !self.process.handed_off || now < self.process.last_now {
            return Err(Error::State);
        }
        self.journal
            .require_published(self.store)
            .map_err(|_| Error::Review)?;
        let r = &self.process.prepared.review;
        let v = self
            .journal
            .view(&r.account)
            .map_err(|_| Error::Review)?
            .ok_or(Error::Review)?;
        if v.status != crate::codex::profile_journal::Status::Ready
            || v.held
            || v.generation != 1
            || v.profile != r.profile_root
            || v.release != r.release
            || v.schema != r.schema
            || v.policy != r.policy_revision
            || v.identity.is_none()
            || r.expected_identity.is_some_and(|id| Some(id) != v.identity)
        {
            return Err(Error::Review);
        }
        Ok(v)
    }
    /// Correlate final Ready with the exact independently staged receipt.
    pub fn activated_receipt(&mut self, now: u64) -> Result<EvidenceId, Error> {
        self.activated_view(now)?;
        self.journal
            .published_registration_receipt(self.store, &self.process.prepared.review.account)
            .map_err(|_| Error::Review)?
            .ok_or(Error::Review)
    }
    /// The non-clone receipt never leaves the owner until independently
    /// verified exit and both stores have recorded registration. Central
    /// authority must keep the account non-admissible until local publication.
    pub async fn finish(
        &mut self,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
        register: impl FnOnce(&Registration, u64) -> Result<EvidenceId, Error>,
    ) -> Result<(), Error> {
        self.finish_async(timeout_ms, clock, async move |registration, now| {
            register(registration, now)
        })
        .await
    }

    /// The registry may need async database I/O. The durable onboarding
    /// claim remains held throughout, including cancellation during the
    /// callback. Revalidate the exact claim and expiry after the await,
    /// before publishing local RegistrationPending and final Ready.
    /// No automatic retry of an ambiguous central commit.
    pub async fn finish_async(
        &mut self,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
        register: impl std::ops::AsyncFnOnce(&Registration, u64) -> Result<EvidenceId, Error>,
    ) -> Result<(), Error> {
        if self.blocked {
            return Err(Error::State);
        }
        let registration = {
            let mut host = JournalAuthority {
                journal: self.journal,
                store: self.store,
                host: self.authority,
                last_now: self.process.last_now,
            };
            self.process
                .finish(&mut host, timeout_ms, &mut clock)
                .await?
        };
        self.blocked = true;
        let now = clock();
        let result = async {
            if now < self.process.last_now || now >= self.process.prepared.review.expires_ms {
                return Err(Error::Timeout);
            }
            self.journal
                .require_published(self.store)
                .map_err(|_| Error::Review)?;
            self.journal
                .check_onboarding(&self.process.prepared, &registration.claim, now)
                .map_err(|_| Error::Review)?;
            if !self
                .authority
                .check_claim(&self.process.prepared, &registration.claim, now)
                || !self
                    .authority
                    .revalidate(&self.process.prepared.review, now)
            {
                return Err(Error::Review);
            }
            self.process.tree.verify_cleanup_barrier()?;
            // Apply the shared journal's identity reservation before any
            // external registry write, not only after the callback returns.
            self.journal
                .review_registration_identity(registration.receipt.account(), registration.receipt.identity())
                .map_err(|_| Error::Review)?;
            let duration = budget(self.process.prepared.review.expires_ms, now, timeout_ms)?;
            let evidence = tokio::time::timeout(duration, register(&registration, now))
                .await
                .map_err(|_| Error::Timeout)??;
            let registered_now = clock();
            if registered_now < now || registered_now >= self.process.prepared.review.expires_ms {
                return Err(Error::Timeout);
            }
            self.journal
                .require_published(self.store)
                .map_err(|_| Error::Review)?;
            self.journal
                .check_onboarding(&self.process.prepared, &registration.claim, registered_now)
                .map_err(|_| Error::Review)?;
            if !self.authority.check_claim(
                &self.process.prepared,
                &registration.claim,
                registered_now,
            ) || !self
                .authority
                .revalidate(&self.process.prepared.review, registered_now)
            {
                return Err(Error::Review);
            }
            self.process.tree.verify_cleanup_barrier()?;
            let staged = self
                .journal
                .commit_registration(self.store, registration, &evidence, registered_now)
                .map_err(|_| Error::Review)?;
            let observed = clock();
            if observed < registered_now || observed >= self.process.prepared.review.expires_ms {
                return Err(Error::Timeout);
            }
            let activation = self.authority.confirm_registration(
                &self.process.prepared,
                &self.process.claim,
                &evidence,
                staged,
                observed,
            )?;
            if activation.account != self.process.prepared.review.account
                || activation.claim != self.process.claim
                || activation.staged != evidence
                || activation.anchor != staged
            {
                return Err(Error::Review);
            }
            let final_now = clock();
            if final_now < observed || final_now >= self.process.prepared.review.expires_ms {
                return Err(Error::Timeout);
            }
            self.process.tree.verify_cleanup_barrier()?;
            self.journal
                .commit_activation(self.store, final_now, &activation)
                .map_err(|_| Error::Review)?;
            Ok(())
        }
        .await;
        if result.is_err() {
            let mut host = JournalAuthority {
                journal: self.journal,
                store: self.store,
                host: self.authority,
                last_now: now.max(self.process.last_now),
            };
            host.launch_uncertain(&self.process.prepared, &self.process.claim);
        }
        result
    }
    pub async fn abort(&mut self, timeout_ms: u64) -> Result<Exit, Error> {
        if self.process.handed_off {
            return Err(Error::State);
        }
        self.blocked = true;
        let mut host = JournalAuthority {
            journal: self.journal,
            store: self.store,
            host: self.authority,
            last_now: self.process.last_now,
        };
        self.process.abort(&mut host, timeout_ms).await
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    #[test]
    fn handshake_has_only_owned_rpc_and_no_login_or_experimental_api() {
        let v: Value = serde_json::from_slice(&initialize_frame().unwrap()).unwrap();
        assert_eq!(v["id"], 1);
        assert_eq!(v["method"], "initialize");
        assert_eq!(v["params"]["capabilities"]["experimentalApi"], false);
        assert_eq!(v["params"]["capabilities"]["explicitGatewayOauth"], true);
        let v: Value = serde_json::from_slice(&initialized_frame().unwrap()).unwrap();
        assert_eq!(v, json!({"method":"initialized"}));
    }
    #[test]
    fn handshake_rejects_foreign_rpc_and_account_events() {
        let line = r#"{"id":1,"result":{"userAgent":"codex","codexHome":"/profile","platformFamily":"unix","platformOs":"linux"}}"#;
        assert_eq!(init_reply(line).unwrap().codex_home(), "/profile");
        assert!(init_reply(&line.replace("\"id\":1", "\"id\":2")).is_err());
        assert!(init_reply(&line.replace("/profile", "")).is_err());
        assert!(init_reply(r#"{"method":"account/updated","params":{}}"#).is_err());
    }
    #[test]
    fn deadlines_are_bounded_and_do_not_extend() {
        assert_eq!(budget(50, 20, 100).unwrap(), Duration::from_millis(30));
        assert!(budget(50, 50, 100).is_err());
        assert!(budget(50, 20, 0).is_err());
        assert!(budget(50, 20, MAX_IO_MS + 1).is_err());
    }
    #[test]
    fn init_rejects_duplicate_envelope_keys() {
        let line = r#"{"id":1,"id":1,"result":{"userAgent":"codex","codexHome":"/profile","platformFamily":"unix","platformOs":"linux"}}"#;
        assert!(init_reply(line).is_err());
    }
}
