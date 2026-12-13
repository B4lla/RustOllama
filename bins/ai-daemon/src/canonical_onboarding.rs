//! Local human-driven Codex OAuth controller. Retains the unique mutable
//! F01 instance and the native journal/anchor/authority borrows. No RPC from
//! the UI, URLs, tokens, arbitrary command or automatic browser launch.
use crate::canonical_auth;
use crate::codex_accounts::{self, RegistryReview};
use ai_domain::EvidenceId;
use ai_persistence::{Instance, ProviderAccountKey};
use ai_provider_gateway::{
    AccountKey, Scope,
    codex::{
        profile_journal::{AnchorStore, Journal, SelectionReview},
        wire_v2::{self, auth::Phase},
    },
    lifecycle::process::{
        self, cgroup,
        onboarding::{self, Action, Host, JournalLogin, Prepared, Registration},
    },
};
use ai_provider_gateway::{credential_broker::host, credential_vault::OsStore};
#[derive(Debug)]
pub enum Error {
    Auth(canonical_auth::Error),
    Process(process::Error),
    State,
    Broker,
}
impl From<canonical_auth::Error> for Error {
    fn from(e: canonical_auth::Error) -> Self {
        Self::Auth(e)
    }
}
impl From<process::Error> for Error {
    fn from(e: process::Error) -> Self {
        Self::Process(e)
    }
}
type Result<T> = std::result::Result<T, Error>;
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Initialize,
    CheckAccount,
    StartConfirmed,
    OpenBrowserConfirmed,
    Poll,
    Cancel,
    FinishNative,
    PublishAccount,
    Abort,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Native(Phase),
    Activated,
    Published,
    Aborted,
    Reconcile,
}
pub fn allows(state: State, initialized: bool, step: Step) -> bool {
    use Step::*;
    match state {
        State::Native(phase) => match step {
            Initialize => !initialized && phase == Phase::Fresh,
            CheckAccount => initialized && matches!(phase, Phase::Fresh | Phase::LoginSucceeded),
            StartConfirmed => initialized && phase == Phase::Empty,
            OpenBrowserConfirmed => initialized && phase == Phase::BrowserReady,
            Poll => {
                initialized
                    && matches!(
                        phase,
                        Phase::CheckingEmpty
                            | Phase::Starting
                            | Phase::AwaitingLogin
                            | Phase::CheckingAccount
                            | Phase::Cancelling
                    )
            }
            Cancel => initialized && matches!(phase, Phase::BrowserReady | Phase::AwaitingLogin),
            FinishNative => initialized && phase == Phase::Verified,
            Abort => true,
            PublishAccount => false,
        },
        State::Activated => step == PublishAccount,
        State::Reconcile => step == Abort,
        State::Published | State::Aborted => false,
    }
}
pub struct Login<'a, H: Host, S: AnchorStore> {
    db: &'a Instance,
    native: JournalLogin<'a, H, S>,
    account: AccountKey,
    scope: Scope,
    state: State,
    epoch: Option<ProviderAccountKey>,
}
impl<'a, H: Host, S: AnchorStore> Login<'a, H, S> {
    /// Fresh native slot only, preflight before claiming or spawning.
    /// Application must supply independently authenticated host and gated
    /// cgroup prepared for this exact login fingerprint.
    pub async fn launch<V: OsStore>(
        db: &'a Instance,
        prepared: Prepared,
        scope: Scope,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        group: cgroup::Group,
        confirmed: bool,
        broker: &mut host::Service<V>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self> {
        if !confirmed {
            return Err(Error::State);
        }
        let key = prepared.review().account.clone();
        let uid = canonical_auth::scope(db, &key, &scope).await?;
        if key.provider.as_str() != "codex"
            || db
                .provider_account(
                    uid,
                    &ProviderAccountKey {
                        id: key.account.as_str().into(),
                        epoch: 1,
                    },
                )
                .await
                .map_err(canonical_auth::Error::from)?
                .is_some()
        {
            return Err(Error::State);
        }
        broker_gate(broker, &key, clock()).await?;
        let native = JournalLogin::launch_with_cgroup(
            prepared, journal, store, decoder, authority, group, &mut clock,
        )?;
        Ok(Self {
            db,
            native,
            account: key,
            scope,
            state: State::Native(Phase::Fresh),
            epoch: None,
        })
    }
    /// Called by the host before an admitted intent. Cleanup is exempt.
    pub async fn check_broker<V: OsStore>(
        &mut self,
        broker: &mut host::Service<V>,
        now: u64,
    ) -> Result<()> {
        if broker_gate(broker, &self.account, now).await.is_err() {
            self.state = State::Reconcile;
            return Err(Error::Broker);
        }
        Ok(())
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn account_key(&self) -> &AccountKey {
        &self.account
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn activated_receipt(&mut self, now: u64) -> Result<EvidenceId> {
        self.require(Step::PublishAccount)?;
        Ok(self.native.activated_receipt(now)?)
    }
    pub fn account_id(&self) -> &str {
        self.account.account.as_str()
    }
    pub fn epoch(&self) -> Option<&ProviderAccountKey> {
        if self.state == State::Published {
            self.epoch.as_ref()
        } else {
            None
        }
    }
    pub fn allowed(&self, step: Step) -> bool {
        allows(self.state, self.native.initialized(), step)
    }
    fn require(&self, step: Step) -> Result<()> {
        if self.allowed(step) {
            Ok(())
        } else {
            Err(Error::State)
        }
    }
    fn update<T>(&mut self, result: std::result::Result<T, process::Error>) -> Result<T> {
        match result {
            Ok(value) => {
                self.state = State::Native(self.native.phase());
                Ok(value)
            }
            Err(e) => {
                self.state = State::Reconcile;
                Err(e.into())
            }
        }
    }
    pub async fn initialize(&mut self, timeout: u64, clock: impl FnMut() -> u64) -> Result<()> {
        self.require(Step::Initialize)?;
        self.state = State::Reconcile;
        let r = self.native.initialize(timeout, clock).await;
        self.update(r)
    }
    pub async fn read_account(&mut self, timeout: u64, clock: impl FnMut() -> u64) -> Result<()> {
        self.require(Step::CheckAccount)?;
        self.state = State::Reconcile;
        let r = self.native.send(Action::ReadAccount, timeout, clock).await;
        self.update(r)
    }
    pub async fn start(
        &mut self,
        confirmed: bool,
        timeout: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<()> {
        self.require(Step::StartConfirmed)?;
        if !confirmed {
            return Err(Error::State);
        }
        self.state = State::Reconcile;
        let r = self
            .native
            .send(Action::StartConfirmed, timeout, clock)
            .await;
        self.update(r)
    }
    pub fn open_browser(&mut self, confirmed: bool, now: u64) -> Result<()> {
        self.require(Step::OpenBrowserConfirmed)?;
        if !confirmed {
            return Err(Error::State);
        }
        self.state = State::Reconcile;
        let r = self.native.open_confirmed_browser(now, true);
        self.update(r)
    }
    pub async fn poll(
        &mut self,
        timeout: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<onboarding::Progress> {
        self.require(Step::Poll)?;
        self.state = State::Reconcile;
        let r = self.native.poll(timeout, clock).await;
        self.update(r)
    }
    pub async fn cancel(&mut self, timeout: u64, clock: impl FnMut() -> u64) -> Result<()> {
        self.require(Step::Cancel)?;
        self.state = State::Reconcile;
        let r = self.native.send(Action::Cancel, timeout, clock).await;
        self.update(r)
    }
    /// Existing central registry stages the non-clone receipt, independent
    /// host confirms publication. F01 is not made live until the next step.
    pub async fn finish_native<V: OsStore>(
        &mut self,
        timeout: u64,
        mut clock: impl FnMut() -> u64,
        broker: &mut host::Service<V>,
        register: impl std::ops::AsyncFnOnce(
            &Registration,
            u64,
        )
            -> std::result::Result<RegistryReview, process::Error>,
    ) -> Result<()> {
        self.require(Step::FinishNative)?;
        self.check_broker(broker, clock()).await?;
        let uid = canonical_auth::scope(self.db, &self.account, &self.scope).await?;
        self.state = State::Reconcile;
        let db = self.db;
        let staged_broker = &mut *broker;
        // The native owner bounds and revalidates the callback; a fresh
        // registry review is checked before any account becomes visible.
        // Both the native owner and the asynchronous stage sample the same
        // monotonic clock. No borrow of the clock is retained across await.
        let clock = std::cell::RefCell::new(clock);
        let shared = &clock;
        self.native
            .finish_async(
                timeout,
                || (shared.borrow_mut())(),
                async move |registration, now| {
                    let review = register(registration, now).await?;
                    codex_accounts::stage(db, uid, staged_broker, registration, &review, || {
                        (shared.borrow_mut())()
                    })
                    .await
                    .map_err(|_| process::Error::Review)
                },
            )
            .await?;
        let now = (clock.borrow_mut())();
        self.check_broker(broker, now).await?;
        self.state = State::Activated;
        Ok(())
    }
    /// Explicit second publication with fresh independent subscription review.
    /// An uncertain DB write is reconciliation; never advertise an epoch
    /// unless the published native view and broker have both passed.
    pub async fn publish<V: OsStore>(
        &mut self,
        review: &SelectionReview,
        broker: &mut host::Service<V>,
        mut clock: impl FnMut() -> u64,
    ) -> Result<ProviderAccountKey> {
        self.require(Step::PublishAccount)?;
        if review.snapshot.key != self.account || review.scope != self.scope {
            return Err(Error::State);
        }
        let before = clock();
        self.check_broker(broker, before).await?;
        let now = clock();
        if now < before || now >= review.expires_ms {
            return Err(Error::State);
        }
        let view = self.native.activated_view(now)?;
        let staged = self.native.activated_receipt(now)?;
        // The direct trusted entry and the terminal driver use the same
        // concrete durable stage fence. A selection alone cannot publish.
        let registry = crate::native_registration::Registry::open(self.db).await?;
        registry.verify_activated_selection(review, &staged, &view)?;
        drop(registry);
        let at = clock();
        if at < now || at >= review.expires_ms {
            return Err(Error::State);
        }
        self.check_broker(broker, at).await?;
        let current = clock();
        if current < at
            || current >= review.expires_ms
            || self.native.activated_receipt(current)? != staged
        {
            return Err(Error::State);
        }
        // A cancelled or ambiguous SQL future leaves reconciliation, never
        // a published status. A clean rejection requires independent review.
        self.state = State::Reconcile;
        let key = canonical_auth::register_codex_view(self.db, &view, review, 0, current).await?;
        let after = clock();
        self.epoch = Some(key.clone());
        if after < current
            || after >= review.expires_ms
            || self.check_broker(broker, after).await.is_err()
        {
            self.state = State::Reconcile;
            return Err(Error::Broker);
        }
        self.state = State::Published;
        Ok(key)
    }
    /// Abort is not logout or proof that the reservation was released.
    pub async fn abort(&mut self, timeout: u64) -> Result<onboarding::Exit> {
        self.require(Step::Abort)?;
        self.state = State::Reconcile;
        let exit = self.native.abort(timeout).await?;
        self.state = State::Aborted;
        Ok(exit)
    }
}
async fn broker_gate<V: OsStore>(
    broker: &mut host::Service<V>,
    account: &AccountKey,
    now: u64,
) -> Result<()> {
    let inventory = tokio::time::timeout(
        std::time::Duration::from_millis(250),
        broker.account_inventory(now, account, 0),
    )
    .await
    .map_err(|_| Error::Broker)?
    .map_err(|_| Error::Broker)?;
    if inventory.revoked || !inventory.available || broker.dispatch_held() {
        return Err(Error::Broker);
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_login_without_exact_phase_or_publication() {
        assert!(!allows(
            State::Native(Phase::Fresh),
            false,
            Step::StartConfirmed
        ));
        assert!(allows(
            State::Native(Phase::Empty),
            true,
            Step::StartConfirmed
        ));
        assert!(!allows(
            State::Native(Phase::Starting),
            true,
            Step::OpenBrowserConfirmed
        ));
        assert!(allows(
            State::Native(Phase::BrowserReady),
            true,
            Step::OpenBrowserConfirmed
        ));
        assert!(!allows(
            State::Native(Phase::Verified),
            true,
            Step::PublishAccount
        ));
        assert!(allows(State::Activated, false, Step::PublishAccount));
        assert!(!allows(State::Activated, false, Step::Abort));
        assert!(!allows(State::Reconcile, true, Step::PublishAccount));
        assert!(!allows(State::Published, false, Step::StartConfirmed));
    }
}
