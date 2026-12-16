//! Local human-driven Codex OAuth controller. Retains the existing leased
//! F01 instance and the native journal/anchor/authority borrows. No RPC from
//! the UI, URLs, tokens, arbitrary command or automatic browser launch.
use crate::canonical_auth;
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
#[derive(Debug)]
pub enum Error {
    Auth(canonical_auth::Error),
    Process(process::Error),
    State,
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
    pub async fn launch(
        db: &'a Instance,
        prepared: Prepared,
        scope: Scope,
        journal: &'a mut Journal,
        store: &'a mut S,
        decoder: &wire_v2::Decoder,
        authority: &'a mut H,
        group: cgroup::Group,
        confirmed: bool,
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
    pub fn state(&self) -> State {
        self.state
    }
    pub fn account_id(&self) -> &str {
        self.account.account.as_str()
    }
    pub fn account_key(&self) -> &AccountKey {
        &self.account
    }
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn epoch(&self) -> Option<&ProviderAccountKey> {
        if self.state == State::Published {
            self.epoch.as_ref()
        } else {
            None
        }
    }
    pub fn activated_receipt(&mut self, now: u64) -> Result<EvidenceId> {
        self.require(Step::PublishAccount)?;
        Ok(self.native.activated_receipt(now)?)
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
    pub async fn finish_native(
        &mut self,
        timeout: u64,
        clock: impl FnMut() -> u64,
        register: impl FnOnce(&Registration, u64) -> std::result::Result<EvidenceId, process::Error>,
    ) -> Result<()> {
        self.finish_native_async(timeout, clock, async move |registration, now| {
            register(registration, now)
        })
        .await
    }
    /// Retain the native claim across asynchronous F01/F18 review.
    pub(crate) async fn finish_native_async(
        &mut self,
        timeout: u64,
        clock: impl FnMut() -> u64,
        register: impl std::ops::AsyncFnOnce(&Registration, u64)
            -> std::result::Result<EvidenceId, process::Error>,
    ) -> Result<()> {
        self.require(Step::FinishNative)?;
        self.state = State::Reconcile;
        self.native.finish_async(timeout, clock, register).await?;
        self.state = State::Activated;
        Ok(())
    }
    /// Explicit second publication with fresh independent subscription review.
    /// A failed or cancelled SQL publication is uncertain; recover explicitly,
    /// never replay an account publication just because the reply was lost.
    pub async fn publish(
        &mut self,
        review: &SelectionReview,
        now: u64,
    ) -> Result<ProviderAccountKey> {
        self.require(Step::PublishAccount)?;
        if review.snapshot.key != self.account || review.scope != self.scope {
            return Err(Error::State);
        }
        let view = self.native.activated_view(now)?;
        self.state = State::Reconcile;
        let key = canonical_auth::register_codex_view(self.db, &view, review, 0, now).await?;
        self.epoch = Some(key.clone());
        self.state = State::Published;
        Ok(key)
    }
    /// Product publication independently matches the anchored registry
    /// receipt and activated profile, including schema. The lab API remains.
    pub(crate) async fn publish_reviewed<B: ai_provider_gateway::credential_vault::OsStore>(
        &mut self,
        review: &SelectionReview,
        broker: &mut ai_provider_gateway::credential_broker::host::Service<B>,
        intent_deadline: u64,
        mut clock: impl FnMut() -> u64,
        check_local: impl Fn() -> bool,
    ) -> Result<ProviderAccountKey> {
        self.require(Step::PublishAccount)?;
        if review.snapshot.key != self.account || review.scope != self.scope {
            return Err(Error::State);
        }
        let deadline = intent_deadline.min(review.expires_ms).min(review.snapshot.valid_until_ms);
        let before = clock();
        if !publication_window(before, before, deadline) || !check_local() {
            return Err(Error::State);
        }
        let registry = crate::native_registration::Registry::open(self.db).await?;
        let now = clock();
        if !publication_window(before, now, deadline) {
            return Err(Error::State);
        }
        let receipt = self.native.activated_receipt(now)?;
        let view = self.native.activated_view(now)?;
        registry.verify_activated_selection(review, &receipt, &view)?;
        canonical_auth::check_native_broker(broker, &self.account, now).await?;
        let at = clock();
        if !publication_window(now, at, deadline) || !check_local()
            || self.native.activated_receipt(at)? != receipt
        {
            return Err(Error::State);
        }
        // SQL may commit even if the caller loses its result. Do not mark
        // Published until both stores and the original broker are read back.
        self.state = State::Reconcile;
        let key = canonical_auth::register_codex_view(self.db, &view, review, 0, at).await?;
        let after = clock();
        if !publication_window(at, after, deadline) || !check_local()
            || self.native.activated_receipt(after)? != receipt
        {
            return Err(Error::State);
        }
        let current = self.native.activated_view(after)?;
        registry.verify_activated_selection(review, &receipt, &current)?;
        canonical_auth::review_codex_view_epoch(self.db, &current, review, &key, after).await?;
        let checked = clock();
        if !publication_window(after, checked, deadline) {
            return Err(Error::State);
        }
        canonical_auth::check_native_broker(broker, &self.account, checked).await?;
        let final_now = clock();
        if !publication_window(checked, final_now, deadline) || !check_local()
            || self.native.activated_receipt(final_now)? != receipt
        {
            return Err(Error::State);
        }
        self.epoch = Some(key.clone());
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
fn publication_window(previous: u64, now: u64, deadline: u64) -> bool {
    previous <= now && now < deadline
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publication_window_rejects_regression_and_expiry() {
        assert!(publication_window(10, 10, 11));
        assert!(publication_window(10, 11, 12));
        assert!(!publication_window(10, 9, 12));
        assert!(!publication_window(10, 12, 12));
        assert!(!publication_window(10, 13, 12));
    }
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
