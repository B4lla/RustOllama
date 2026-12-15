//! Linux local host for the explicit Codex OAuth endpoint. Retains the
//! original F01 lease, journal and native authority. Terminal confirmation
//! is independent of the GUI's same-UID intent; no approval on the wire.
use crate::codex_accounts::RegistryReview;
use crate::{
    canonical_onboarding::{Login, State},
    provider_auth_intents::{Confirmation, Endpoint, Intent},
};
use ai_domain::EvidenceId;
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_auth::Step,
};
use ai_persistence::{Instance, ProviderAccountKey};
use ai_provider_gateway::{
    AccountKey, Scope,
    codex::{
        profile_journal::{AnchorStore, Journal, SelectionReview},
        wire_v2,
    },
    lifecycle::process::{
        self, cgroup,
        onboarding::{Host, Prepared, Registration},
    },
};
use ai_provider_gateway::{credential_broker::host, credential_vault::OsStore};
use std::{
    fs::{File, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::fs::OpenOptionsExt,
    time::Duration,
};
use tokio::io::unix::AsyncFd;
const CONFIRM_MS: u64 = 20_000;
const IO_MS: u64 = 2_000;
#[derive(Debug)]
pub enum Error {
    Io(io::Error),
    Socket(ControlError),
    Login(crate::canonical_onboarding::Error),
    Intent(crate::provider_auth_intents::Error),
    Denied,
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<ControlError> for Error {
    fn from(e: ControlError) -> Self {
        Self::Socket(e)
    }
}
impl From<crate::canonical_onboarding::Error> for Error {
    fn from(e: crate::canonical_onboarding::Error) -> Self {
        Self::Login(e)
    }
}
impl From<crate::provider_auth_intents::Error> for Error {
    fn from(e: crate::provider_auth_intents::Error) -> Self {
        Self::Intent(e)
    }
}
fn random_hex() -> Result<String, Error> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::Denied)?;
    Ok(bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(""))
}
fn exact_answer(bytes: &[u8], challenge: &str) -> bool {
    let Some(line) = bytes.strip_suffix(b"\n") else {
        return false;
    };
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    line == challenge.as_bytes()
}
/// A controlling terminal, not redirected stdin, an IPC confirmation or
/// automatic yes. The nonce is displayed only locally and never serialized.
pub struct Terminal {
    fd: AsyncFd<File>,
}
impl Terminal {
    pub fn open() -> Result<Self, Error> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(rustix::fs::OFlags::NONBLOCK.bits() as i32)
            .open("/dev/tty")?;
        if !file.is_terminal() {
            return Err(Error::Denied);
        }
        Ok(Self {
            fd: AsyncFd::new(file)?,
        })
    }
    pub(crate) async fn challenge(
        &mut self,
        description: &str,
        deadline: Duration,
    ) -> Result<bool, Error> {
        if deadline.is_zero() {
            return Ok(false);
        }
        let nonce = random_hex()?;
        let prompt = format!(
            "\nRustOllama local authentication review\n{description}\nType {nonce} then Enter to approve; anything else denies.\n"
        );
        let result = tokio::time::timeout(deadline, async {
            let mut written = 0;
            while written < prompt.len() {
                let mut ready = self.fd.writable().await?;
                match ready.try_io(|inner| {
                    let mut f = inner.get_ref();
                    f.write(&prompt.as_bytes()[written..])
                }) {
                    Ok(Ok(0)) => return Err(io::Error::other("terminal closed")),
                    Ok(Ok(n)) => written += n,
                    Ok(Err(e)) => return Err(e),
                    Err(_) => continue,
                }
            }
            // Only a short exact challenge response; no credential prompt.
            let mut line = Vec::with_capacity(64);
            while line.len() < 64 {
                let mut ready = self.fd.readable().await?;
                let mut byte = [0];
                match ready.try_io(|inner| {
                    let mut f = inner.get_ref();
                    f.read(&mut byte)
                }) {
                    Ok(Ok(0)) => return Ok(false),
                    Ok(Ok(_)) => {
                        line.push(byte[0]);
                        if byte[0] == b'\n' {
                            return Ok(exact_answer(&line, &nonce));
                        }
                    }
                    Ok(Err(e)) => return Err(e),
                    Err(_) => continue,
                }
            }
            Ok(false)
        })
        .await;
        match result {
            Ok(Ok(v)) => Ok(v),
            Ok(Err(e)) => Err(Error::Io(e)),
            Err(_) => Ok(false),
        }
    }
}
/// Private one-use approval, constructed only after successful challenge.
/// Rechecks exact intent and time in the existing Endpoint.
struct Approved(Option<Intent>);
impl Confirmation for Approved {
    fn confirm(&mut self, intent: &Intent, now: u64) -> bool {
        self.0
            .take()
            .is_some_and(|p| &p == intent && now < intent.expires_ms())
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tick {
    Idle,
    RequestHandled,
    Denied,
    EffectCompleted,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriveOutcome {
    Paused,
    Published(ProviderAccountKey),
    Aborted,
}
/// Both failures are retained; a borrowed owner must not be discarded on cleanup failure.
#[derive(Debug)]
pub struct RunFailure { pub cause: Option<Error>, pub cleanup: Option<Error> }
/// Independent native registry. The reviewed result is not a GUI reply.
pub trait RegistrationAuthority {
    async fn stage(
        &mut self,
        registration: &Registration,
        now: u64,
    ) -> Result<RegistryReview, process::Error>;
    fn selection(
        &mut self,
        account: &AccountKey,
        scope: &Scope,
        staged: &EvidenceId,
        now: u64,
    ) -> Result<SelectionReview, process::Error>;
}
pub struct HostedLogin<'a, H: Host, S: AnchorStore, V: OsStore> {
    // Drop listener first so no new requests while native state is released.
    listener: Listener,
    endpoint: Endpoint<'a, H, S>,
    broker: &'a mut host::Service<V>,
    expires_ms: u64,
    sealed: bool,
}
impl<'a, H: Host, S: AnchorStore, V: OsStore> HostedLogin<'a, H, S, V> {
    /// Trusted reviewed configuration only; not a CLI that accepts arbitrary
    /// executables, account attestations or authority from the client.
    /// Bind the socket under the existing exclusive instance lease before
    /// launching the native child. Failure drops only our own listener.
    pub async fn launch(
        db: &'a Instance,
        prepared: Prepared,
        scope: Scope,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        group: cgroup::Group,
        terminal: &mut Terminal,
        broker: &'a mut host::Service<V>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        let dir = linux::checked_directory(db.instance_directory())?;
        let attempt = random_hex()?;
        let now = clock();
        let review = prepared.review();
        let expires_ms = review.expires_ms;
        let remaining = expires_ms.checked_sub(now).ok_or(Error::Denied)?;
        let fingerprint = prepared
            .fingerprint()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("");
        let text = format!(
            "Start dedicated Codex login for account {} / owner {} / workspace {} / conversation {}\nReviewed launch fingerprint: {fingerprint}",
            review.account.account.as_str(),
            review.account.owner.as_str(),
            scope.workspace.as_str(),
            scope.conversation.as_str()
        );
        if !terminal
            .challenge(&text, Duration::from_millis(remaining.min(CONFIRM_MS)))
            .await?
        {
            return Err(Error::Denied);
        }
        let after = clock();
        if after < now || after >= review.expires_ms {
            return Err(Error::Denied);
        }
        let listener = Listener::bind_provider_auth(&dir)?;
        let login = Login::launch(
            db, prepared, scope, journal, store, decoder, authority, group, true, broker,
            &mut clock,
        )
        .await?;
        let endpoint = Endpoint::new(login, attempt, clock())?;
        Ok(Self {
            listener,
            endpoint,
            broker,
            expires_ms,
            sealed: false,
        })
    }
    pub fn state(&self) -> State {
        self.endpoint.state()
    }
    pub fn epoch(&self) -> Option<&ProviderAccountKey> {
        self.endpoint.epoch()
    }
    /// Bounded IPC poll. A disconnect is not cancellation or approval.
    pub async fn serve(&mut self, wait_ms: u64, clock: impl FnMut() -> u64) -> Result<Tick, Error> {
        if self.sealed || wait_ms == 0 || wait_ms > 5_000 {
            return Err(Error::Denied);
        }
        match tokio::time::timeout(
            Duration::from_millis(wait_ms),
            self.endpoint.serve_one(&self.listener, clock),
        )
        .await
        {
            Err(_) => Ok(Tick::Idle),
            Ok(Ok(())) => Ok(Tick::RequestHandled),
            Ok(Err(e)) => Err(e.into()),
        }
    }
    /// Called by the trusted local launcher outside the IPC stack. Registry
    /// stage and selection review are still independently supplied by the
    /// existing native authority; terminal consent is necessary, not sufficient.
    pub async fn review_pending(
        &mut self,
        terminal: &mut Terminal,
        mut clock: impl FnMut() -> u64,
        register: impl std::ops::AsyncFnOnce(
            &Registration,
            u64,
        ) -> Result<RegistryReview, process::Error>,
        review: Option<&SelectionReview>,
    ) -> Result<Tick, Error> {
        if self.sealed || clock() >= self.expires_ms { return Err(Error::Denied); }
        let Some(intent) = self.endpoint.pending().cloned() else {
            return Ok(Tick::Idle);
        };
        let now = clock();
        let remaining = intent.expires_ms().saturating_sub(now);
        if remaining == 0 {
            return Ok(Tick::Denied);
        }
        let description = format!(
            "Account: {}\nAttempt: {}\nRevision: {}\nRequested step: {:?}",
            intent.account(),
            intent.attempt(),
            intent.revision(),
            intent.step()
        );
        let approved = terminal
            .challenge(
                &description,
                Duration::from_millis(remaining.min(CONFIRM_MS)),
            )
            .await?;
        let after = clock();
        if after < now || after >= intent.expires_ms() {
            return Ok(Tick::Denied);
        }
        // Negative response consumes the intent as well. If the host's
        // review expires, the queue will discard it on the next status read.
        let mut confirmation = Approved(approved.then_some(intent.clone()));
        let result = self
            .endpoint
            .execute(
                &intent,
                &mut confirmation,
                IO_MS,
                &mut clock,
                &mut *self.broker,
                register,
                review,
            )
            .await;
        match result {
            Ok(()) => Ok(Tick::EffectCompleted),
            Err(crate::provider_auth_intents::Error::Rejected) if !approved => Ok(Tick::Denied),
            Err(e) => Err(e.into()),
        }
    }
    /// Product driver retains the exact leased instance, native owner and
    /// broker on pause or error. No automatic replay.
    pub async fn drive_product(
        &mut self,
        terminal: &mut Terminal,
        registry: &mut impl RegistrationAuthority,
        max_ticks: u32,
        mut clock: impl FnMut() -> u64,
    ) -> Result<DriveOutcome, Error> {
        if self.sealed || !(1..=64).contains(&max_ticks) {
            return Err(Error::Denied);
        }
        for _ in 0..max_ticks {
            match self.state() {
                State::Published => {
                    return Ok(DriveOutcome::Published(
                        self.epoch().ok_or(Error::Denied)?.clone(),
                    ));
                }
                State::Aborted => return Ok(DriveOutcome::Aborted),
                _ => {}
            }
            let now = clock();
            if now >= self.expires_ms { return Err(Error::Denied); }
            let Some(intent) = self.endpoint.pending_at(now)? else {
                let _ = self.serve(1_000, &mut clock).await?;
                continue;
            };
            let remaining = intent.expires_ms().saturating_sub(now);
            if remaining == 0 {
                continue;
            }
            let description = format!(
                "Account: {}\nAttempt: {}\nRevision: {}\nRequested step: {:?}",
                intent.account(),
                intent.attempt(),
                intent.revision(),
                intent.step()
            );
            let mut approved = terminal
                .challenge(
                    &description,
                    Duration::from_millis(remaining.min(CONFIRM_MS)),
                )
                .await?;
            let at = clock();
            if at < now || at >= intent.expires_ms() {
                let _ = self.endpoint.pending_at(at)?;
                continue;
            }
            let selection = if approved && intent.step() == Step::PublishAccount {
                let staged = self.endpoint.activated_receipt(at)?;
                match registry.selection(
                    self.endpoint.account_key(),
                    self.endpoint.scope(),
                    &staged,
                    at,
                ) {
                    Ok(r) => Some(r),
                    Err(_) => {
                        approved = false;
                        None
                    }
                }
            } else {
                None
            };
            let mut confirmation = Approved(approved.then_some(intent.clone()));
            match self
                .endpoint
                .execute(
                    &intent,
                    &mut confirmation,
                    IO_MS,
                    &mut clock,
                    &mut *self.broker,
                    async |r, at| registry.stage(r, at).await,
                    selection.as_ref(),
                )
                .await
            {
                Ok(()) => {}
                Err(crate::provider_auth_intents::Error::Rejected) if !approved => {}
                Err(e) => return Err(e.into()),
            }
        }
        match self.state() {
            State::Published => Ok(DriveOutcome::Published(
                self.epoch().ok_or(Error::Denied)?.clone(),
            )),
            State::Aborted => Ok(DriveOutcome::Aborted),
            _ => Ok(DriveOutcome::Paused),
        }
    }
    /// Trusted shutdown, independent of expired authorization or IPC
    /// confirmation. Abort reports direct process exit, never profile reuse.
    pub async fn shutdown(&mut self) -> Result<DriveOutcome, Error> {
        self.sealed = true;
        match self.endpoint.shutdown(IO_MS).await? {
            State::Published => Ok(DriveOutcome::Published(self.epoch().ok_or(Error::Denied)?.clone())),
            State::Aborted => Ok(DriveOutcome::Aborted),
            State::Activated => Ok(DriveOutcome::Paused),
            _ => Err(Error::Denied),
        }
    }
    /// Foreground product loop. Do not cancel a durable provider action in
    /// progress to race shutdown; observe the stop signal between bounded
    /// cycles. Seal and attempt cleanup on expiry, stop or first error.
    pub async fn run_until(
        &mut self,
        terminal: &mut Terminal,
        registry: &mut impl RegistrationAuthority,
        stop: impl std::future::Future<Output = ()>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<DriveOutcome, RunFailure> {
        tokio::pin!(stop);
        let cause = loop {
            tokio::select! {
                biased;
                _ = &mut stop => break None,
                _ = std::future::ready(()) => {}
            }
            match self.drive_product(terminal, registry, 1, &mut clock).await {
                Ok(DriveOutcome::Paused) => {}
                Ok(done) => return Ok(done),
                Err(e) => break Some(e),
            }
        };
        let cleaned = self.shutdown().await;
        match (cause, cleaned) {
            (None, Ok(done)) => Ok(done),
            (cause, Ok(_)) => Err(RunFailure { cause, cleanup: None }),
            (cause, Err(cleanup)) => Err(RunFailure { cause, cleanup: Some(cleanup) }),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn terminal_answer_requires_exact_fresh_challenge() {
        assert!(exact_answer(b"abc\n", "abc"));
        assert!(exact_answer(b"abc\r\n", "abc"));
        for bad in [
            b"yes\n".as_slice(),
            b"abc",
            b" abc\n",
            b"abc\nextra",
            b"ABC\n",
        ] {
            assert!(!exact_answer(bad, "abc"));
        }
    }
}
