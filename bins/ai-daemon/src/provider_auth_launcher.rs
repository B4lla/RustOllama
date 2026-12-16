//! Linux local host for the explicit Codex OAuth endpoint. Retains the
//! original F01 lease, journal and native authority. Terminal confirmation
//! is independent of the GUI's same-UID intent; no approval on the wire.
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
    credential_broker::host::{self, Service, StopRegistry, SystemClock},
    credential_vault::OsStore,
    lifecycle::process::{
        self, cgroup,
        onboarding::{Host, Prepared, Registration},
    },
};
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
    Authority(crate::canonical_auth::Error),
    Registry(process::Error),
    Broker(host::Error),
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
impl From<crate::canonical_auth::Error> for Error {
    fn from(e: crate::canonical_auth::Error) -> Self {
        Self::Authority(e)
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
/// Independent central native registry access. The caller implements this
/// with its existing authenticated registry. It is not a GUI reply, a plan
/// label or the F18 deny-list; no default implementation fabricates proof.
pub trait RegistrationAuthority {
    fn stage(
        &mut self,
        registration: &Registration,
        now: u64,
    ) -> Result<EvidenceId, process::Error>;
    fn selection(
        &mut self,
        account: &AccountKey,
        scope: &Scope,
        staged: &EvidenceId,
        now: u64,
    ) -> Result<SelectionReview, process::Error>;
}
fn effect_allowed(step: Step, confirmed: bool, broker_live: bool) -> bool {
    confirmed && (broker_live || matches!(step, Step::Cancel | Step::Abort))
}
pub struct HostedLogin<'a, H: Host, S: AnchorStore> {
    // Drop listener first so no new requests while native state is released.
    listener: Listener,
    endpoint: Endpoint<'a, H, S>,
    db: &'a Instance,
    credential_registry: Option<StopRegistry>,
}
impl<'a, H: Host, S: AnchorStore> HostedLogin<'a, H, S> {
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
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        Self::confirm_launch(&prepared, &scope, terminal, &mut clock).await?;
        Self::launch_confirmed(
            db, prepared, scope, journal, store, decoder, authority, group, None, &mut clock,
        )
        .await
    }
    async fn confirm_launch(
        prepared: &Prepared,
        scope: &Scope,
        terminal: &mut Terminal,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        let review = prepared.review();
        let remaining = review.expires_ms.checked_sub(now).ok_or(Error::Denied)?;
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
        Ok(())
    }
    async fn launch_confirmed(
        db: &'a Instance,
        prepared: Prepared,
        scope: Scope,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        group: cgroup::Group,
        credential_registry: Option<StopRegistry>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        let dir = linux::checked_directory(db.instance_directory())?;
        let attempt = random_hex()?;
        if clock() >= prepared.review().expires_ms {
            return Err(Error::Denied);
        }
        let listener = Listener::bind_provider_auth(&dir)?;
        let login = Login::launch(
            db, prepared, scope, journal, store, decoder, authority, group, true, &mut clock,
        )
        .await?;
        let endpoint = Endpoint::new(login, attempt, clock())?;
        Ok(Self {
            listener,
            endpoint,
            db,
            credential_registry,
        })
    }
    /// Product entrypoint: require the actual anchored F18 account gate
    /// before launching, never enable a suspended or revoked broker here.
    /// Caller supplies the broker retained by this exact leased instance.
    pub async fn launch_product<B: OsStore>(
        db: &'a Instance,
        prepared: Prepared,
        scope: Scope,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        broker: &mut Service<B>,
        group: cgroup::Group,
        terminal: &mut Terminal,
        mut clock: impl FnMut() -> u64,
        check_local: impl Fn() -> bool,
    ) -> Result<Self, Error> {
        if !check_local() { return Err(Error::Denied); }
        let before = clock();
        let durable = crate::native_registration::Registry::open(db).await.map_err(Error::Registry)?;
        durable.ensure_fresh(&prepared.review().account).map_err(Error::Registry)?;
        crate::canonical_auth::scope(db, &prepared.review().account, &scope).await?;
        crate::canonical_auth::check_native_broker(broker, &prepared.review().account, before)
            .await?;
        Self::confirm_launch(&prepared, &scope, terminal, &mut clock).await?;
        let after = clock();
        if after < before || after >= prepared.review().expires_ms {
            return Err(Error::Denied);
        }
        // Consent may take up to 20 seconds. A pre-consent authority check
        // does not authorize the native spawn after that wait.
        crate::canonical_auth::scope(db, &prepared.review().account, &scope).await?;
        crate::canonical_auth::check_native_broker(broker, &prepared.review().account, after)
            .await?;
        durable.ensure_fresh(&prepared.review().account).map_err(Error::Registry)?;
        let current = clock();
        if current < after || current >= prepared.review().expires_ms || !check_local() {
            return Err(Error::Denied);
        }
        Self::launch_confirmed(
            db,
            prepared,
            scope,
            journal,
            store,
            decoder,
            authority,
            group,
            Some(broker.stop_registry()),
            &mut clock,
        )
        .await
    }
    pub fn state(&self) -> State {
        self.endpoint.state()
    }
    pub fn epoch(&self) -> Option<&ProviderAccountKey> {
        self.endpoint.epoch()
    }
    /// Bounded IPC poll. A disconnect is not cancellation or approval.
    pub async fn serve(&mut self, wait_ms: u64, clock: impl FnMut() -> u64) -> Result<Tick, Error> {
        if wait_ms == 0 || wait_ms > 5_000 {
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
        register: impl FnOnce(&Registration, u64) -> Result<EvidenceId, process::Error>,
        review: Option<&SelectionReview>,
    ) -> Result<Tick, Error> {
        // Laboratory entry cannot execute an intent from a product host.
        if self.credential_registry.is_some() {
            return Err(Error::Denied);
        }
        let now = clock();
        let Some(intent) = self.endpoint.pending_at(now)? else {
            return Ok(Tick::Idle);
        };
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
    /// Review one product intent. Re-read the broker after the human gesture
    /// and obtain a fresh selection observation only for publication.
    /// A failed gate consumes/denies the intent; cancellation/abort remain
    /// available for cleanup. Registry and native host evidence are separate.
    pub async fn review_product<B: OsStore>(
        &mut self,
        terminal: &mut Terminal,
        broker: &mut Service<B>,
        registry: &mut impl RegistrationAuthority,
        mut clock: impl FnMut() -> u64,
        check_local: impl Fn() -> bool,
    ) -> Result<Tick, Error> {
        if !self.matches_broker(broker) {
            return Err(Error::Denied);
        }
        let now = clock();
        let Some(intent) = self.endpoint.pending_at(now)? else {
            return Ok(Tick::Idle);
        };
        let remaining = intent.expires_ms().saturating_sub(now);
        let description = format!(
            "Account: {}\nAttempt: {}\nRevision: {}\nRequested step: {:?}",
            intent.account(),
            intent.attempt(),
            intent.revision(),
            intent.step()
        );
        let human = terminal
            .challenge(
                &description,
                Duration::from_millis(remaining.min(CONFIRM_MS)),
            )
            .await?;
        let after = clock();
        if after < now || after >= intent.expires_ms() {
            let _ = self.endpoint.pending_at(after)?;
            return Ok(Tick::Denied);
        }
        let cleanup = matches!(intent.step(), Step::Cancel | Step::Abort);
        let live = if human && !cleanup && check_local() {
            crate::canonical_auth::scope(
                self.db,
                self.endpoint.account_key(),
                self.endpoint.scope(),
            )
            .await
            .is_ok()
                && crate::canonical_auth::check_native_broker(
                    broker,
                    self.endpoint.account_key(),
                    after,
                )
                .await
                .is_ok()
        } else {
            false
        };
        let mut approved = effect_allowed(intent.step(), human, live);
        let mut selection = None;
        let durable = if approved && matches!(intent.step(), Step::FinishNative | Step::PublishAccount) {
            match crate::native_registration::Registry::open(self.db).await {
                Ok(registry) => Some(registry),
                Err(_) => { approved = false; None }
            }
        } else { None };
        if approved && intent.step() == Step::PublishAccount {
            let observed = clock();
            let staged = self.endpoint.activated_receipt(observed)?;
            match registry.selection(
                self.endpoint.account_key(),
                self.endpoint.scope(),
                &staged,
                observed,
            ) {
                Ok(r) if r.observed_ms >= observed
                    && &r.snapshot.key == self.endpoint.account_key()
                    && &r.scope == self.endpoint.scope()
                    && durable.as_ref().is_some_and(|d| d.validate_selection(&r, &staged).is_ok()) => {
                    let checked = clock();
                    if checked < observed || r.observed_ms > checked || checked >= r.expires_ms {
                        approved = false;
                    } else { selection = Some(r); }
                }
                _ => approved = false,
            }
        }
        // A registry selection is a separate observation and may take
        // time. Revalidate both live scope and broker after it as well.
        let observed = clock();
        if observed < after || observed >= intent.expires_ms() {
            let _ = self.endpoint.pending_at(observed)?;
            return Ok(Tick::Denied);
        }
        if approved && intent.step() == Step::PublishAccount {
            approved = crate::canonical_auth::scope(
                self.db,
                self.endpoint.account_key(),
                self.endpoint.scope(),
            )
            .await
            .is_ok()
                && crate::canonical_auth::check_native_broker(
                    broker,
                    self.endpoint.account_key(),
                    observed,
                )
                .await
                .is_ok();
        }
        let current = clock();
        if current < observed || current >= intent.expires_ms() {
            let _ = self.endpoint.pending_at(current)?;
            return Ok(Tick::Denied);
        }
        // Do not admit effects after a physical change during terminal or registry review.
        // Explicit Cancel/Abort remains available even when the profile is no longer trusted.
        let physical_ok = cleanup || check_local();
        approved &= physical_ok;
        let mut confirmation = Approved(approved.then_some(intent.clone()));
        if intent.step() == Step::PublishAccount {
            let result = self.endpoint.execute_publication(
                &intent, &mut confirmation, broker, IO_MS, &mut clock,
                selection.as_ref(), &check_local,
            ).await;
            // Do not admit dispatch after an uncertain SQL result or lost
            // physical authority. Keep the existing registered stop mechanism.
            if !physical_ok || (approved && result.is_err()) {
                let _ = broker.suspend_registered(&SystemClock).await;
            }
            return match result {
                Ok(()) => Ok(Tick::EffectCompleted),
                Err(crate::provider_auth_intents::Error::Rejected) if !approved && physical_ok => Ok(Tick::Denied),
                Err(e) => Err(e.into()),
            };
        }
        // One clock, sequential samples; no RefCell borrow across await.
        let clock = std::cell::RefCell::new(clock);
        let shared = &clock;
        let db = self.db;
        let account = self.endpoint.account_key().clone();
        let scope = self.endpoint.scope().clone();
        let deadline = intent.expires_ms();
        let stage_broker = &mut *broker;
        let local = &check_local;
        let result = self
            .endpoint
            .execute_async(
                &intent,
                &mut confirmation,
                IO_MS,
                || (shared.borrow_mut())(),
                async move |r, now| {
                    if r.receipt.account() != &account || now >= deadline || !local() {
                        return Err(process::Error::Review);
                    }
                    let uid = crate::canonical_auth::scope(db, &account, &scope)
                        .await.map_err(|_| process::Error::Review)?;
                    let checked = (shared.borrow_mut())();
                    if checked < now || checked >= deadline {
                        return Err(process::Error::Review);
                    }
                    crate::canonical_auth::check_native_broker(stage_broker, &account, checked)
                        .await.map_err(|_| process::Error::Review)?;
                    let epoch = ProviderAccountKey { id: account.account.as_str().into(), epoch: 1 };
                    if db.provider_account(uid, &epoch).await
                        .map_err(|_| process::Error::Review)?.is_some()
                    {
                        return Err(process::Error::Review);
                    }
                    let at = (shared.borrow_mut())();
                    if at < checked || at >= deadline || !local() {
                        return Err(process::Error::Review);
                    }
                    let durable = durable.as_ref().ok_or(process::Error::Review)?;
                    let actual = durable.stage(r, at)?;
                    let reported = registry.stage(r, at)?;
                    if reported != actual {
                        return Err(process::Error::Review);
                    }
                    // Receipt staging is not activation: re-read F01/F18
                    // before returning evidence to the native claim owner.
                    let after = (shared.borrow_mut())();
                    if after < at || after >= deadline || !local() {
                        return Err(process::Error::Review);
                    }
                    if crate::canonical_auth::scope(db, &account, &scope)
                        .await.map_err(|_| process::Error::Review)? != uid
                        || db.provider_account(uid, &epoch).await
                            .map_err(|_| process::Error::Review)?.is_some()
                    {
                        return Err(process::Error::Review);
                    }
                    let live = (shared.borrow_mut())();
                    if live < after || live >= deadline {
                        return Err(process::Error::Review);
                    }
                    crate::canonical_auth::check_native_broker(stage_broker, &account, live)
                        .await.map_err(|_| process::Error::Review)?;
                    let final_now = (shared.borrow_mut())();
                    if final_now < live || final_now >= deadline || !local() {
                        return Err(process::Error::Review);
                    }
                    Ok(actual)
                },
                selection.as_ref(),
                true,
            )
            .await;
        if !physical_ok {
            let _ = broker.suspend_registered(&SystemClock).await;
            return Err(Error::Denied);
        }
        match result {
            Ok(()) => Ok(Tick::EffectCompleted),
            Err(crate::provider_auth_intents::Error::Rejected) if !approved => Ok(Tick::Denied),
            Err(e) => Err(e.into()),
        }
    }
    fn matches_broker<B: OsStore>(&self, broker: &Service<B>) -> bool {
        self.credential_registry
            .as_ref()
            .is_some_and(|registry| registry.same_instance(&broker.stop_registry()))
    }
    /// Drive an explicitly launched endpoint with a bounded operator-owned
    /// number of exchanges. No automatic intent or process retry. On error
    /// or pause the caller retains this host and its native reconciliation
    /// state; a Published/Aborted outcome is not physical sign-out.
    pub async fn drive_product<B: OsStore>(
        &mut self,
        terminal: &mut Terminal,
        broker: &mut Service<B>,
        registry: &mut impl RegistrationAuthority,
        max_ticks: u32,
        mut clock: impl FnMut() -> u64,
        check_local: impl Fn() -> bool,
    ) -> Result<DriveOutcome, Error> {
        if !self.matches_broker(broker) || !(1..=64).contains(&max_ticks) {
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
            // The product login owns the original broker for this cycle.
            // Maintenance is never inside a cancellable IPC/terminal timeout.
            broker
                .maintain_once(&SystemClock, 0)
                .await
                .map_err(Error::Broker)?;
            let result = async {
                if self.endpoint.pending_at(clock())?.is_some() {
                    self.review_product(terminal, broker, registry, &mut clock, &check_local)
                        .await
                } else {
                    self.serve(1_000, &mut clock).await
                }
            }
            .await;
            // Deliver expirations and emergency stops even if the native
            // operation failed. Preserve the original operation error and
            // retain the login for explicit cleanup/reconciliation.
            let maintained = broker
                .maintain_once(&SystemClock, 0)
                .await
                .map_err(Error::Broker);
            result.and(maintained)?;
        }
        match self.state() {
            State::Published => Ok(DriveOutcome::Published(
                self.epoch().ok_or(Error::Denied)?.clone(),
            )),
            State::Aborted => Ok(DriveOutcome::Aborted),
            _ => Ok(DriveOutcome::Paused),
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unavailable_broker_denies_effects_but_preserves_cleanup() {
        for step in [
            Step::Initialize,
            Step::CheckAccount,
            Step::StartLogin,
            Step::OpenBrowser,
            Step::Poll,
            Step::FinishNative,
            Step::PublishAccount,
        ] {
            assert!(!effect_allowed(step, true, false));
            assert!(!effect_allowed(step, false, true));
            assert!(effect_allowed(step, true, true));
        }
        for step in [Step::Cancel, Step::Abort] {
            assert!(effect_allowed(step, true, false));
            assert!(!effect_allowed(step, false, false));
        }
    }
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
