//! Claude-specific account authorization adapter, not a credential broker.
//! No token, account login, secret, quota estimation or fallback API.
//! Only a trusted, authenticated local host may supply these observations.
use super::journal::{CustodyJournal, Lifecycle};
use super::live_surface::local_panel::{LocalAction, LocalResult};
use super::supervisor::{BackendError, Host, Isolation, Launch, Observation};
use super::terminal_access::{self as terminal, Binding};
use super::{Handoff, ProcessRef, Review, SpawnProof, Verified};
use crate::{AccountKey, Scope};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NativeLogin {
    OfficialIsolated,
    Unknown,
    Expired,
    Revoked,
    OtherAccount,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charge {
    VerifiedNoExtraCharge,
    Unknown,
    AdditionalCharge,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Identity,
    Expired,
    Evidence,
    Billing,
    Login,
    Revoked,
    Clock,
    Unavailable,
}

/// Local host observation, not an assertion made by the model or CLI output.
/// The opaque login binding refers to a host-verified account generation, not
/// an OAuth token, native credential, username or provider session identifier.
/// The source must verify the official account, native credential isolation
/// and extra-usage policy, rather than infer them from the plan name.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountObservation {
    pub verified: Verified,
    pub generation: u64,
    pub login_binding: EvidenceId,
    pub isolation_evidence: EvidenceId,
    pub login: NativeLogin,
    pub charge: Charge,
    pub observed_at_ms: u64,
    pub valid_until_ms: u64,
}
impl AccountObservation {
    fn check(&self, now: u64) -> Result<(), Error> {
        if self.verified.account.key.provider.as_str() != "claude"
            || self.verified.account.key.owner != self.verified.account.scope.owner
            || self.generation == 0
        {
            return Err(Error::Identity);
        }
        self.verified.check(now).map_err(|e| match e {
            super::Error::Billing => Error::Billing,
            super::Error::Expired => Error::Expired,
            super::Error::MissingEvidence => Error::Evidence,
            _ => Error::Identity,
        })?;
        if self.login != NativeLogin::OfficialIsolated {
            return Err(Error::Login);
        }
        if self.charge != Charge::VerifiedNoExtraCharge {
            return Err(Error::Billing);
        }
        if self.observed_at_ms < self.verified.observed_at_ms
            || self.observed_at_ms > now
            || now >= self.valid_until_ms
            || self.valid_until_ms < self.verified.valid_until_ms
            || self.valid_until_ms > self.verified.account.valid_until_ms
        {
            return Err(Error::Expired);
        }
        let v = &self.verified;
        let evidence = [
            &v.official_binary,
            &v.permitted_interactive_use,
            &v.subscription_no_extra_charge,
            &v.effective_config_review,
            &v.workspace_review,
            &self.login_binding,
            &self.isolation_evidence,
        ];
        if evidence
            .iter()
            .enumerate()
            .any(|(i, e)| evidence[..i].contains(e))
        {
            return Err(Error::Evidence);
        }
        Ok(())
    }
}
/// Shared canonical native-account proof. Identity metadata only, never
/// a credential or evidence of current authorization. Callers must
/// separately verify the observation and the live account.
pub fn native_account_proof(o: &AccountObservation) -> Result<[u8; 32], Error> {
    use sha2::{Digest, Sha256};
    let key = &o.verified.account.key;
    if key.provider.as_str() != "claude" || o.generation == 0 {
        return Err(Error::Identity);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/native-login/v1");
    fn field(h: &mut Sha256, b: &[u8]) {
        h.update((b.len() as u64).to_be_bytes());
        h.update(b);
    }
    for s in [
        key.owner.as_str(),
        key.provider.as_str(),
        key.account.as_str(),
    ] {
        field(&mut h, s.as_bytes());
    }
    h.update(o.generation.to_be_bytes());
    field(&mut h, o.login_binding.as_str().as_bytes());
    Ok(h.finalize().into())
}
/// Immutable pin: scope, target, entitlement, native login generation and
/// evidence are exact. A change requires a new explicit selection after
/// independently releasing the previous worker. It cannot extend a lease.
#[derive(Clone)]
pub struct Pin {
    original: AccountObservation,
}
impl Pin {
    pub fn new(observation: AccountObservation, now: u64) -> Result<Self, Error> {
        observation.check(now)?;
        Ok(Self {
            original: observation,
        })
    }
    pub fn verified(&self) -> &Verified {
        &self.original.verified
    }
    pub fn expires_ms(&self) -> u64 {
        self.original.valid_until_ms
    }
    pub fn native_account_proof(&self) -> Result<[u8; 32], Error> {
        native_account_proof(&self.original)
    }
    pub fn distinct_evidence(&self, evidence: &EvidenceId) -> bool {
        self.separate(evidence)
    }
    /// Stable opaque registry reference for this independently observed native
    /// login generation. Never derived from a token, username or config file.
    /// This is a correlation value, not authorization or a vault slot.
    pub fn registration_ref(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"rustollama/claude-native-registration/v1");
        let account = &self.original.verified.account.key;
        for value in [
            account.owner.as_str(),
            account.provider.as_str(),
            account.account.as_str(),
            self.original.login_binding.as_str(),
        ] {
            h.update((value.len() as u64).to_le_bytes());
            h.update(value.as_bytes());
        }
        h.update(self.original.generation.to_le_bytes());
        format!("claude-{:x}", h.finalize())
    }
    pub fn matches(&self, current: &AccountObservation, now: u64) -> Result<(), Error> {
        self.original.check(now)?;
        current.check(now)?;
        if current.verified != self.original.verified
            || current.generation != self.original.generation
            || current.login_binding != self.original.login_binding
            || current.isolation_evidence != self.original.isolation_evidence
            || current.valid_until_ms != self.original.valid_until_ms
            || current.observed_at_ms < self.original.observed_at_ms
        {
            return Err(Error::Identity);
        }
        Ok(())
    }
    pub(super) fn separate(&self, evidence: &EvidenceId) -> bool {
        let v = &self.original.verified;
        ![
            &v.official_binary,
            &v.permitted_interactive_use,
            &v.subscription_no_extra_charge,
            &v.effective_config_review,
            &v.workspace_review,
            &self.original.login_binding,
            &self.original.isolation_evidence,
        ]
        .contains(&evidence)
    }
}
/// Adapter for the central broker/authorized native observer. Implementations
/// must recheck the selected account and native login state, not enumerate
/// alternatives, read secrets or renew an expired subscription automatically.
pub trait Authority {
    fn current(&mut self, account: &AccountKey, scope: &Scope)
    -> Result<AccountObservation, Error>;
}
/// Checks a fresh observation before every admission or input-grant effect.
/// Denial is latched for the lifetime of this owner. Stop and reconciliation
/// remain available without live credentials; no re-login is performed here.
/// Native backend still must close races at the physical effect and enforce
/// deadlines on its own worker, independent of polling.
pub struct AuthorizedHost<H: Host, A: Authority> {
    inner: H,
    authority: A,
    pin: Pin,
    last_now: u64,
    last_observed: u64,
    denied: bool,
}
impl<H: Host, A: Authority> AuthorizedHost<H, A> {
    pub fn new(inner: H, authority: A, pin: Pin, now: u64) -> Result<Self, Error> {
        pin.original.check(now)?;
        let last_observed = pin.original.observed_at_ms;
        Ok(Self {
            inner,
            authority,
            pin,
            last_now: now,
            last_observed,
            denied: false,
        })
    }
    fn check(&mut self, v: &Verified) -> Result<(), BackendError> {
        if self.denied {
            return Err(BackendError::Unavailable);
        }
        let result = self.check_inner(v);
        if result.is_err() {
            self.denied = true;
        }
        result.map_err(|_| BackendError::Unavailable)
    }
    fn check_inner(&mut self, v: &Verified) -> Result<(), Error> {
        if v != self.pin.verified() {
            return Err(Error::Identity);
        }
        let before = self.inner.staged_now_ms().map_err(|_| Error::Clock)?;
        if before < self.last_now {
            return Err(Error::Clock);
        }
        self.pin.original.check(before)?;
        let live = self.authority.current(&v.account.key, &v.account.scope)?;
        let after = self.inner.staged_now_ms().map_err(|_| Error::Clock)?;
        if after < before || live.observed_at_ms < self.last_observed {
            return Err(Error::Clock);
        }
        self.pin.matches(&live, after)?;
        self.last_now = after;
        self.last_observed = live.observed_at_ms;
        Ok(())
    }
}
impl<H: Host, A: Authority> Host for AuthorizedHost<H, A> {
    fn inspect(&mut self, v: &Verified) -> Result<Isolation, BackendError> {
        self.check(v)?;
        let result = self.inner.inspect(v)?;
        self.check(v)?;
        if result.verified != *v || !self.pin.separate(&result.evidence) {
            return Err(BackendError::Unavailable);
        }
        Ok(result)
    }
    fn launch(&mut self, _: &Handoff, _: &Isolation) -> Result<Launch, BackendError> {
        // This product boundary is strictly staged. No legacy fallback.
        Err(BackendError::Unavailable)
    }
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        self.inner.staged_now_ms()
    }
    fn prepare_suspended(&mut self, h: &Handoff, i: &Isolation) -> Result<Launch, BackendError> {
        self.check(&h.review().verified)?;
        if i.verified != h.review().verified || !self.pin.separate(&i.evidence) {
            return Err(BackendError::Unavailable);
        }
        let result = self.inner.prepare_suspended(h, i)?;
        // Do not discard an owned process proof on authorization drift.
        // Supervisor's next inspect/resume will stop it; return the identity
        // so its receipt is retained. The process must remain suspended.
        if self.check(&h.review().verified).is_err() {
            return match result {
                Launch::Spawned(proof) => Ok(Launch::Spawned(proof)),
                Launch::Absent(proof) => Ok(Launch::Absent(proof)),
                Launch::Unknown => Err(BackendError::UnknownEffect),
            };
        }
        Ok(result)
    }
    fn prepare_durable(
        &mut self,
        h: &Handoff,
        i: &Isolation,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Launch, BackendError> {
        self.check(&h.review().verified)?;
        if i.verified != h.review().verified || !self.pin.separate(&i.evidence) {
            return Err(BackendError::Unavailable);
        }
        let result = self.inner.prepare_durable(h, i, custody)?;
        // Do not discard an owned process proof on authorization drift.
        // Supervisor's next inspect/resume will stop it; return the identity
        // so its receipt is retained. The process must remain suspended.
        if self.check(&h.review().verified).is_err() {
            return match result {
                Launch::Spawned(proof) => Ok(Launch::Spawned(proof)),
                Launch::Absent(proof) => Ok(Launch::Absent(proof)),
                Launch::Unknown => Err(BackendError::UnknownEffect),
            };
        }
        Ok(result)
    }
    fn resume_suspended(
        &mut self,
        p: &SpawnProof,
        i: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        self.check(&p.review.verified)?;
        if i.verified != p.review.verified {
            return Err(BackendError::Unavailable);
        }
        let result = self.inner.resume_suspended(p, i)?;
        // Authorization may have changed during the native effect. Force
        // quarantine/stop, never a successful input grant or a second resume.
        self.check(&p.review.verified)
            .map_err(|_| BackendError::UnknownEffect)?;
        Ok(result)
    }
    fn terminal_status(&mut self, r: &Review) -> Result<terminal::Observation, BackendError> {
        self.inner.terminal_status(r)
    }
    fn terminal_grant(
        &mut self,
        b: &Binding,
        until: u64,
    ) -> Result<terminal::Observation, BackendError> {
        self.check(&b.review.verified)?;
        let now = self.inner.staged_now_ms()?;
        if now < self.last_now
            || now >= until
            || until > self.pin.verified().valid_until_ms
            || until > self.pin.original.valid_until_ms
        {
            return Err(BackendError::Unavailable);
        }
        let result = self.inner.terminal_grant(b, until)?;
        self.check(&b.review.verified)
            .map_err(|_| BackendError::UnknownEffect)?;
        Ok(result)
    }
    fn terminal_revoke(&mut self, r: &Review) -> Result<(), BackendError> {
        self.inner.terminal_revoke(r)
    }
    fn local_terminal(
        &mut self,
        b: &Binding,
        sequence: u64,
        action: LocalAction,
    ) -> Result<LocalResult, BackendError> {
        self.check(&b.review.verified)?;
        let result = self.inner.local_terminal(b, sequence, action)?;
        self.check(&b.review.verified)
            .map_err(|_| BackendError::UnknownEffect)?;
        Ok(result)
    }
    fn observe(&mut self, r: &Review) -> Result<Observation, BackendError> {
        self.inner.observe(r)
    }
    fn observe_durable(
        &mut self,
        r: &Review,
        custody: &mut CustodyJournal<'_>,
    ) -> Result<Observation, BackendError> {
        self.inner.observe_durable(r, custody)
    }
    fn reconcile(&mut self, r: &Review, h: &Lifecycle) -> Result<Observation, BackendError> {
        self.inner.reconcile(r, h)
    }
    fn stop(&mut self, r: &Review, p: Option<&ProcessRef>) -> Result<(), BackendError> {
        self.inner.stop(r, p)
    }
}
