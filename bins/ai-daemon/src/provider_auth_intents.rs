//! One live onboarding controller, one pending untrusted request. No
//! subprocess calls on the IPC stack. The local host independently reviews
//! each exact intent before calling execute; an intent cannot approve itself.
use crate::canonical_onboarding::{Login, State, Step};
use crate::codex_accounts::RegistryReview;
use ai_domain::{EvidenceId, JobId};
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_auth as wire,
};
use ai_provider_gateway::{
    codex::{
        profile_journal::{AnchorStore, SelectionReview},
        wire_v2::auth::Phase as NativePhase,
    },
    lifecycle::process::{
        self,
        onboarding::{Host, Registration},
    },
};
use ai_provider_gateway::{credential_broker::host, credential_vault::OsStore};
const TTL_MS: u64 = 30_000;
const STEPS: [wire::Step; 9] = [
    wire::Step::Initialize,
    wire::Step::CheckAccount,
    wire::Step::StartLogin,
    wire::Step::OpenBrowser,
    wire::Step::Poll,
    wire::Step::Cancel,
    wire::Step::FinishNative,
    wire::Step::PublishAccount,
    wire::Step::Abort,
];
fn local(s: wire::Step) -> Option<Step> {
    Some(match s {
        wire::Step::Initialize => Step::Initialize,
        wire::Step::CheckAccount => Step::CheckAccount,
        wire::Step::StartLogin => Step::StartConfirmed,
        wire::Step::OpenBrowser => Step::OpenBrowserConfirmed,
        wire::Step::Poll => Step::Poll,
        wire::Step::Cancel => Step::Cancel,
        wire::Step::FinishNative => Step::FinishNative,
        wire::Step::PublishAccount => Step::PublishAccount,
        wire::Step::Abort => Step::Abort,
        wire::Step::Unknown => return None,
    })
}
fn phase(s: State) -> wire::Phase {
    match s {
        State::Activated => wire::Phase::Activated,
        State::Published => wire::Phase::Published,
        State::Aborted => wire::Phase::Aborted,
        State::Reconcile => wire::Phase::Reconcile,
        State::Native(p) => match p {
            NativePhase::Fresh => wire::Phase::Fresh,
            NativePhase::CheckingEmpty => wire::Phase::CheckingEmpty,
            NativePhase::Empty => wire::Phase::Empty,
            NativePhase::Starting => wire::Phase::Starting,
            NativePhase::BrowserReady => wire::Phase::BrowserReady,
            NativePhase::AwaitingLogin => wire::Phase::AwaitingLogin,
            NativePhase::LoginSucceeded => wire::Phase::LoginSucceeded,
            NativePhase::CheckingAccount => wire::Phase::CheckingAccount,
            NativePhase::Verified => wire::Phase::Verified,
            NativePhase::Cancelling => wire::Phase::Cancelling,
            NativePhase::Reconcile => wire::Phase::Reconcile,
        },
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    attempt: String,
    account: String,
    revision: u64,
    step: wire::Step,
    expires_ms: u64,
}
impl Intent {
    pub fn attempt(&self) -> &str {
        &self.attempt
    }
    pub fn account(&self) -> &str {
        &self.account
    }
    pub fn step(&self) -> wire::Step {
        self.step
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
#[derive(Debug)]
pub enum Error {
    Rejected,
    Controller(crate::canonical_onboarding::Error),
}
/// Not serializable, never constructed from a wire message. A real trusted
/// local UI/authority must implement this and independently match the gesture
/// to the exact attempt, account, step, revision and expiry.
pub trait Confirmation {
    fn confirm(&mut self, intent: &Intent, now: u64) -> bool;
}
struct Queue {
    attempt: String,
    account: String,
    uid: u32,
    revision: u64,
    pending: Option<Intent>,
    last_now: u64,
}
impl Queue {
    fn new(attempt: String, account: String, uid: u32, now: u64) -> Result<Self, Error> {
        JobId::parse(&attempt).map_err(|_| Error::Rejected)?;
        JobId::parse(&account).map_err(|_| Error::Rejected)?;
        Ok(Self {
            attempt,
            account,
            uid,
            revision: 1,
            pending: None,
            last_now: now,
        })
    }
    fn advance(&mut self) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Rejected)?;
        Ok(())
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            return Err(Error::Rejected);
        }
        self.last_now = now;
        if self.pending.as_ref().is_some_and(|p| now >= p.expires_ms) {
            self.advance()?;
            self.pending = None;
        }
        Ok(())
    }
    fn request(
        &mut self,
        uid: u32,
        r: &wire::Request,
        now: u64,
        allowed: &[wire::Step],
    ) -> Result<(), Error> {
        if uid != self.uid {
            return Err(Error::Rejected);
        }
        let op = wire::validate_request(r).map_err(|_| Error::Rejected)?;
        self.observe(now)?;
        if op == wire::Operation::Status {
            return Ok(());
        }
        if r.attempt != self.attempt || r.revision != self.revision {
            return Err(Error::Rejected);
        }
        let step = wire::Step::try_from(r.step).map_err(|_| Error::Rejected)?;
        match op {
            wire::Operation::Propose if self.pending.is_none() && allowed.contains(&step) => {
                let expires_ms = now.checked_add(TTL_MS).ok_or(Error::Rejected)?;
                self.advance()?;
                self.pending = Some(Intent {
                    attempt: self.attempt.clone(),
                    account: self.account.clone(),
                    revision: self.revision,
                    step,
                    expires_ms,
                });
                Ok(())
            }
            wire::Operation::Withdraw if self.pending.as_ref().is_some_and(|p| p.step == step) => {
                self.advance()?;
                self.pending = None;
                Ok(())
            }
            _ => Err(Error::Rejected),
        }
    }
    fn consume(
        &mut self,
        intent: &Intent,
        now: u64,
        allowed: &[wire::Step],
        authority: &mut impl Confirmation,
    ) -> Result<(), Error> {
        self.observe(now)?;
        if self.pending.as_ref() != Some(intent)
            || !allowed.contains(&intent.step)
            || now >= intent.expires_ms
        {
            return Err(Error::Rejected);
        }
        // Consume before executing. A rejected confirmation or interrupted
        // effect requires a fresh revision and independent new gesture.
        self.advance()?;
        self.pending = None;
        if !authority.confirm(intent, now) {
            return Err(Error::Rejected);
        }
        Ok(())
    }
}
pub struct Endpoint<'a, H: Host, S: AnchorStore> {
    login: Login<'a, H, S>,
    queue: Queue,
    sealed: bool,
}
impl<'a, H: Host, S: AnchorStore> Endpoint<'a, H, S> {
    /// Caller supplies a fresh unpredictable attempt ID (not a credential)
    /// from the trusted local launcher. Holds existing F01/native leases.
    pub fn new(login: Login<'a, H, S>, attempt: String, now: u64) -> Result<Self, Error> {
        let uid = linux::local_uid().map_err(|_| Error::Rejected)?;
        let queue = Queue::new(attempt, login.account_id().into(), uid, now)?;
        Ok(Self { login, queue, sealed: false })
    }
    /// Irreversibly close the intent surface before physical cleanup.
    /// Activated/native receipts are retained; stopping is not logout or
    /// a grant to reuse the durable profile reservation.
    pub async fn shutdown(&mut self, timeout: u64) -> Result<State, Error> {
        self.sealed = true;
        self.queue.pending = None;
        match self.login.state() {
            State::Native(_) | State::Reconcile => {
                self.login.abort(timeout).await.map_err(Error::Controller)?;
            }
            State::Activated | State::Published | State::Aborted => {}
        }
        Ok(self.login.state())
    }
    pub fn pending(&self) -> Option<&Intent> {
        self.queue.pending.as_ref()
    }
    pub fn state(&self) -> State {
        self.login.state()
    }
    pub fn account_key(&self) -> &ai_provider_gateway::AccountKey {
        self.login.account_key()
    }
    pub fn scope(&self) -> &ai_provider_gateway::Scope {
        self.login.scope()
    }
    pub fn activated_receipt(&mut self, now: u64) -> Result<EvidenceId, Error> {
        self.login.activated_receipt(now).map_err(Error::Controller)
    }
    pub fn pending_at(&mut self, now: u64) -> Result<Option<Intent>, Error> {
        self.queue.observe(now)?;
        Ok(self.queue.pending.clone())
    }
    pub fn epoch(&self) -> Option<&ai_persistence::ProviderAccountKey> {
        self.login.epoch()
    }
    fn allowed(&self) -> Vec<wire::Step> {
        STEPS
            .into_iter()
            .filter(|s| local(*s).is_some_and(|s| self.login.allowed(s)))
            .collect()
    }
    pub fn dispatch(&mut self, uid: u32, r: wire::Request, now: u64) -> wire::Reply {
        let sequence = r.sequence;
        let allowed = self.allowed();
        if self.sealed || self.queue.request(uid, &r, now, &allowed).is_err() {
            return wire::Reply {
                version: wire::VERSION,
                sequence,
                code: wire::Code::Unavailable as i32,
                ..Default::default()
            };
        }
        let pending = self.queue.pending.as_ref().map_or(0, |p| p.step as i32);
        wire::Reply {
            version: wire::VERSION,
            sequence,
            code: wire::Code::Ok as i32,
            attempt: self.queue.attempt.clone(),
            revision: self.queue.revision,
            phase: phase(self.login.state()) as i32,
            allowed: if pending == 0 {
                allowed.into_iter().map(|s| s as i32).collect()
            } else {
                vec![]
            },
            pending,
            account: self.queue.account.clone(),
            published_epoch: self.login.epoch().map_or(0, |k| k.epoch),
        }
    }
    /// The caller binds the separate Listener while holding the same instance
    /// directory lease. One bounded exchange, no effect inside timeout.
    pub async fn serve_one(
        &mut self,
        listener: &Listener,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), ControlError> {
        let peer = listener.accept().await?;
        linux::provider_auth_session(peer, |uid, r| self.dispatch(uid, r, clock())).await
    }
    /// Trusted local host only. Independent review/registration callbacks are
    /// not IPC data. If a future is cancelled, the consumed intent cannot replay.
    pub async fn execute<V: OsStore>(
        &mut self,
        intent: &Intent,
        authority: &mut impl Confirmation,
        timeout: u64,
        mut clock: impl FnMut() -> u64,
        broker: &mut host::Service<V>,
        register: impl std::ops::AsyncFnOnce(&Registration, u64) -> ResultReview,
        review: Option<&SelectionReview>,
    ) -> Result<(), Error> {
        if self.sealed { return Err(Error::Rejected); }
        let allowed = self.allowed();
        let now = clock();
        self.queue.consume(intent, now, &allowed, authority)?;
        if !matches!(intent.step, wire::Step::Abort | wire::Step::Cancel) {
            self.login
                .check_broker(broker, clock())
                .await
                .map_err(Error::Controller)?;
        }
        let at = clock();
        if at < now || at >= intent.expires_ms {
            return Err(Error::Rejected);
        }
        let timeout = timeout.min(intent.expires_ms - at);
        if timeout == 0 {
            return Err(Error::Rejected);
        }
        let result = match intent.step {
            wire::Step::Initialize => self.login.initialize(timeout, &mut clock).await,
            wire::Step::CheckAccount => self.login.read_account(timeout, &mut clock).await,
            wire::Step::StartLogin => self.login.start(true, timeout, &mut clock).await,
            wire::Step::OpenBrowser => self.login.open_browser(true, clock()),
            wire::Step::Poll => self.login.poll(timeout, &mut clock).await.map(|_| ()),
            wire::Step::Cancel => self.login.cancel(timeout, &mut clock).await,
            wire::Step::FinishNative => {
                self.login
                    .finish_native(timeout, &mut clock, broker, register)
                    .await
            }
            wire::Step::PublishAccount => self
                .login
                .publish(review.ok_or(Error::Rejected)?, broker, &mut clock)
                .await
                .map(|_| ()),
            wire::Step::Abort => self.login.abort(timeout).await.map(|_| ()),
            wire::Step::Unknown => return Err(Error::Rejected),
        };
        result.map_err(Error::Controller)
    }
}
type ResultReview = Result<RegistryReview, process::Error>;
#[cfg(test)]
mod tests {
    use super::*;
    struct Deny;
    impl Confirmation for Deny {
        fn confirm(&mut self, _: &Intent, _: u64) -> bool {
            false
        }
    }
    fn request(rev: u64, op: wire::Operation) -> wire::Request {
        wire::Request {
            version: wire::VERSION,
            sequence: 1,
            operation: op as i32,
            attempt: "attempt".into(),
            revision: rev,
            step: wire::Step::OpenBrowser as i32,
        }
    }
    #[test]
    fn intent_is_not_confirmation_and_cannot_replay() -> Result<(), Error> {
        let mut q = Queue::new("attempt".into(), "account".into(), 42, 1)?;
        let allowed = [wire::Step::OpenBrowser];
        assert!(
            q.request(43, &request(1, wire::Operation::Propose), 2, &allowed)
                .is_err()
        );
        q.request(42, &request(1, wire::Operation::Propose), 2, &allowed)?;
        let i = q.pending.clone().ok_or(Error::Rejected)?;
        assert!(
            q.request(42, &request(1, wire::Operation::Propose), 2, &allowed)
                .is_err()
        );
        assert!(q.consume(&i, 3, &allowed, &mut Deny).is_err());
        assert!(q.pending.is_none());
        assert!(q.consume(&i, 3, &allowed, &mut Deny).is_err());
        q.request(42, &request(3, wire::Operation::Propose), 4, &allowed)?;
        let later = q.pending.clone().ok_or(Error::Rejected)?;
        assert!(q.consume(&later, 30_004, &allowed, &mut Deny).is_err());
        assert!(q.pending.is_none());
        Ok(())
    }
}
