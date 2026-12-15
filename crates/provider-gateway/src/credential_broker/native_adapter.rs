//! Principal-side native subscription adapter boundary. No OAuth token,
//! cookie, provider home path, API key, generic subprocess or raw output
//! crosses this interface. The actual official supervisor lives in F13/F14.
use super::{AccountKey, Dispatch, Grant, Hash, Live, Operation, Outcome, supervised::Control};
use ai_domain::RunId;
use std::sync::atomic::{AtomicBool, Ordering};
use crate::{Billing, ThreadBinding};
use sha2::{Digest, Sha256};

const MAX_REQUEST_BYTES: usize = 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Surface {
    CodexAppServer,
    ClaudeSubscription,
}
impl Surface {
    pub fn provider_id(self) -> &'static str {
        match self {
            Self::CodexAppServer => "codex",
            Self::ClaudeSubscription => "claude",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Scope,
    Budget,
    Unsupported,
    UntrustedHost,
    InvalidPayload,
    Uncertain,
}

/// Host-owned proof inputs. These attestations must originate from the
/// authenticated official supervisor, never from a model or a worker.
#[derive(Debug, Clone)]
pub struct HostObservation {
    pub surface: Surface,
    pub account: AccountKey,
    pub thread: ThreadBinding,
    pub credential_locator: Hash,
    pub credential_generation: u64,
    pub policy_revision: Hash,
    pub request_sha256: Hash,
    pub session: Hash,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub subscription_surface_verified: bool,
    pub official_session_verified: bool,
    pub delegation_permitted: bool,
    pub account_and_thread_verified: bool,
    pub no_api_fallback: bool,
    pub isolated_profile_verified: bool,
    pub supervisor_verified: bool,
    pub budget_enforced: bool,
    pub no_raw_output_verified: bool,
}

pub struct Prepared {
    surface: Surface,
    account: AccountKey,
    thread: ThreadBinding,
    session: Hash,
    request_sha256: Hash,
    deadline_ms: u64,
    max_tokens: u64,
    max_result_bytes: u64,
    host_observed_ms: u64,
    host_valid_until_ms: u64,
    grant: Grant,
    run: RunId,
    generation: u64,
    policy: Hash,
    permit_taken: AtomicBool,
}
impl Prepared {
    /// Transfer the exact broker flight into its Codex process owner.
    pub fn take_codex_permit(&self, control: Control) -> Result<CodexPermit, Error> {
        if self.surface != Surface::CodexAppServer
            || control.native_grant() != Some(self.grant)
            || control.deadline_ms() > self.deadline_ms
            || control.stop_requested()
            || self.permit_taken.swap(true, Ordering::AcqRel)
        {
            return Err(Error::UntrustedHost);
        }
        Ok(CodexPermit { control, run: self.run.clone(), generation: self.generation,
            thread: self.thread.clone(), policy: self.policy,
            request_sha256: self.request_sha256, sent: false })
    }

    pub fn surface(&self) -> Surface {
        self.surface
    }
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn thread(&self) -> &ThreadBinding {
        &self.thread
    }
    pub fn session(&self) -> Hash {
        self.session
    }
    pub fn request_sha256(&self) -> Hash {
        self.request_sha256
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    pub fn max_tokens(&self) -> u64 {
        self.max_tokens
    }
    pub fn max_result_bytes(&self) -> u64 {
        self.max_result_bytes
    }

    /// The official supervisor must still attest the exact launched session.
    /// No new request, account, profile generation or expiry can be installed
    /// into a running operation. A shorter proof that cannot cover the
    /// already armed physical deadline requires stop/reconciliation.
    pub(super) fn revalidate_host(
        &mut self,
        now: u64,
        d: &Dispatch,
        live: &Live,
        host: &HostObservation,
        flight_deadline: u64,
    ) -> Result<(), Error> {
        check_host(now, d, live, host, self.surface, self.request_sha256)?;
        if host.session != self.session
            || host.observed_ms < self.host_observed_ms
            || (host.observed_ms == self.host_observed_ms
                && host.valid_until_ms > self.host_valid_until_ms)
            || host.valid_until_ms < flight_deadline
            || flight_deadline > self.deadline_ms
            || now >= flight_deadline
        {
            return Err(Error::UntrustedHost);
        }
        self.host_observed_ms = host.observed_ms;
        self.host_valid_until_ms = host.valid_until_ms;
        Ok(())
    }
}

/// Linear authority for one broker-reviewed Codex text turn. This carries
/// the actual broker stop channel, not an IPC Boolean. Official identity,
/// containment and local journal checks remain independently mandatory.
pub struct CodexPermit {
    control: Control,
    run: RunId,
    generation: u64,
    thread: ThreadBinding,
    policy: Hash,
    request_sha256: Hash,
    sent: bool,
}
impl CodexPermit {
    pub(crate) fn check(&self, now: u64, run: &RunId, generation: u64,
        thread: &ThreadBinding, policy: Hash) -> Result<(), Error> {
        if self.control.stop_requested() || now >= self.control.deadline_ms()
            || &self.run != run || self.generation != generation
            || &self.thread != thread || self.policy != policy
        {
            return Err(Error::UntrustedHost);
        }
        Ok(())
    }
    pub(crate) fn check_run(&self, now: u64, run: &RunId, thread: &ThreadBinding,
        policy: Hash) -> Result<(), Error> {
        self.check(now, run, self.generation, thread, policy)
    }
    pub(crate) fn deadline_ms(&self) -> u64 { self.control.deadline_ms() }
    pub(crate) fn stop_requested(&self) -> bool { self.control.stop_requested() }
    pub(crate) fn claim_text(&mut self, text: &str) -> Result<(), Error> {
        let digest: Hash = Sha256::digest(text.as_bytes()).into();
        if self.sent || digest != self.request_sha256 || self.control.stop_requested() {
            return Err(Error::InvalidPayload);
        }
        self.sent = true;
        Ok(())
    }
    pub(crate) async fn observe<F: std::future::Future>(&mut self, f: F)
        -> Result<F::Output, super::supervised::StopReason> {
        self.control.observe(f).await
    }
}

/// Terminal evidence from the supervised local adapter. A successful
/// protocol reply or interrupt ACK alone is NOT a terminal result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Terminal {
    pub outcome: Outcome,
    pub session: Hash,
    pub request_sha256: Hash,
    pub tokens: Option<u64>,
    pub zero_additional_cost: bool,
    pub effects_resolved: bool,
    pub permissions_resolved: bool,
    pub terminal_event_verified: bool,
}

/// An already authenticated principal-side official session. No secrets
/// are returned or injected, and no raw provider output is accepted.
/// Implementors must enforce deadlines, scope, cancellation and cleanup.
/// No default adapter: a missing implementation cannot simulate success.
pub trait LocalNativeAdapter {
    fn surface(&self) -> Surface;
    fn execute(&mut self, prepared: &Prepared, reviewed_request: &[u8]) -> Terminal;
}

pub(super) fn prepare(
    now: u64,
    d: &Dispatch,
    live: &Live,
    request: &[u8],
    host: &HostObservation,
    adapter_surface: Surface,
) -> Result<Prepared, Error> {
    let Operation::Native(op) = &d.access().operation else {
        return Err(Error::Unsupported);
    };
    let credential = &d.access().credential;
    if request.is_empty() || request.len() > MAX_REQUEST_BYTES {
        return Err(Error::InvalidPayload);
    }
    let digest: Hash = Sha256::digest(request).into();
    check_host(now, d, live, host, adapter_surface, digest)?;
    Ok(Prepared {
        surface: host.surface,
        account: credential.account.clone(),
        thread: op.thread.clone(),
        session: host.session,
        request_sha256: digest,
        deadline_ms: d.deadline_ms().min(host.valid_until_ms),
        max_tokens: op.max_tokens,
        max_result_bytes: d.access().limits.max_result_bytes,
        host_observed_ms: host.observed_ms,
        host_valid_until_ms: host.valid_until_ms,
        grant: d.grant(),
        run: d.access().job.run.clone(),
        generation: credential.generation,
        policy: d.access().policy_revision,
        permit_taken: AtomicBool::new(false),
    })
}

fn check_host(
    now: u64,
    d: &Dispatch,
    live: &Live,
    host: &HostObservation,
    adapter_surface: Surface,
    digest: Hash,
) -> Result<(), Error> {
    let Operation::Native(op) = &d.access().operation else {
        return Err(Error::Unsupported);
    };
    let provider = live.provider.as_ref().ok_or(Error::Budget)?;
    let credential = &d.access().credential;
    if digest != op.request_sha256 || host.request_sha256 != digest {
        return Err(Error::InvalidPayload);
    }
    if host.surface != adapter_surface
        || credential.account.provider.as_str() != host.surface.provider_id()
        || host.account != credential.account
        || host.thread != op.thread
        || host.credential_locator != credential.id
        || host.credential_generation != credential.generation
        || host.policy_revision != d.access().policy_revision
        || host.session == [0; 32]
    {
        return Err(Error::Scope);
    }
    if provider.profile.billing != Billing::Subscription
        || !provider.native_use_authorized
        || !provider.zero_additional_cost_confirmed
        || !host.subscription_surface_verified
        || !host.delegation_permitted
        || !host.no_api_fallback
        || !host.budget_enforced
    {
        return Err(Error::Budget);
    }
    if now < host.observed_ms
        || now >= host.valid_until_ms
        || now >= d.deadline_ms()
        || host.valid_until_ms.saturating_sub(host.observed_ms) > super::MAX_TTL
        || !host.official_session_verified
        || !host.account_and_thread_verified
        || !host.isolated_profile_verified
        || !host.supervisor_verified
        || !host.no_raw_output_verified
    {
        return Err(Error::UntrustedHost);
    }
    Ok(())
}

impl Terminal {
    pub(super) fn verified(self, prepared: &Prepared) -> Result<Self, Error> {
        if self.session != prepared.session
            || self.request_sha256 != prepared.request_sha256
            || self.outcome == Outcome::Ambiguous
            || !self.effects_resolved
            || !self.permissions_resolved
            || !self.terminal_event_verified
        {
            return Err(Error::Uncertain);
        }
        if !self.zero_additional_cost || !self.tokens.is_some_and(|t| t <= prepared.max_tokens) {
            return Err(Error::Budget);
        }
        Ok(self)
    }
}

#[cfg(test)]
mod permit_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{AccountId, AccountSnapshot, AccountState, Binding, Capabilities, Mode,
        ModelId, Negotiated, NegotiationId, ProviderId, Scope, Selection, ThreadId,
        ThreadOrigin, credential_broker::{Node, supervised::StopSource}};
    use ai_domain::{ConversationId, OwnerId, Support, Version, WorkspaceId};

    fn fixture() -> Prepared {
        let owner = OwnerId::parse("owner").unwrap();
        let account = AccountKey { owner: owner.clone(), provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse("a").unwrap() };
        let scope = Scope { owner, workspace: WorkspaceId::parse("ws").unwrap(),
            project: None, conversation: ConversationId::parse("chat").unwrap() };
        let snapshot = AccountSnapshot { key: account.clone(), scope: scope.clone(),
            state: AccountState::Active, billing: Billing::Subscription, valid_until_ms: 60_000 };
        let model = ModelId::parse("model").unwrap();
        let negotiated = Negotiated { account: account.clone(), model: model.clone(),
            revision: NegotiationId::parse("negotiation").unwrap(), contract: Version::V1,
            valid_until_ms: 60_000, capabilities: Capabilities { agent: Support::Supported,
                ..Capabilities::default() }, efforts: vec![] };
        let binding = Binding::admit(Selection { scope, account: account.clone(), model,
            mode: Mode::NativeAgent, effort: None }, &snapshot, &negotiated, 0).unwrap();
        let thread = ThreadBinding::new(ThreadId::parse("thread").unwrap(), binding,
            ThreadOrigin::New).unwrap();
        Prepared { surface: Surface::CodexAppServer, account, thread, session: [1;32],
            request_sha256: Sha256::digest(b"one message").into(), deadline_ms: 60_000,
            max_tokens: 100, max_result_bytes: 4096, host_observed_ms: 0,
            host_valid_until_ms: 60_000, grant: Grant { broker_epoch: [2;32], incarnation: 1,
                id: 1, nonce: [3;32], audience: Node { id: [4;32], epoch: 1,
                    certificate_spki: [5;32] }, expires_ms: 60_000 },
            run: RunId::parse("run").unwrap(), generation: 1, policy: [6;32],
            permit_taken: AtomicBool::new(false) }
    }

    #[tokio::test]
    async fn exact_permit_rejects_replay_foreign_control_and_revocation() {
        let prepared = fixture();
        let (_wrong_source, wrong) = StopSource::pair(0, 60_000);
        assert!(prepared.take_codex_permit(wrong).is_err());
        let (source, control) = StopSource::pair(0, 60_000);
        let mut permit = prepared.take_codex_permit(control.bind_native(prepared.grant)).unwrap();
        let (_other_source, second) = StopSource::pair(0, 60_000);
        assert!(prepared.take_codex_permit(second.bind_native(prepared.grant)).is_err());
        assert!(permit.check(1, &prepared.run, 1, &prepared.thread, prepared.policy).is_ok());
        assert!(permit.check(1, &prepared.run, 2, &prepared.thread, prepared.policy).is_err());
        assert!(permit.check(1, &RunId::parse("other").unwrap(), 1, &prepared.thread, prepared.policy).is_err());
        assert!(permit.check(60_000, &prepared.run, 1, &prepared.thread, prepared.policy).is_err());
        assert!(permit.claim_text("other message").is_err());
        assert!(permit.claim_text("one message").is_ok());
        assert!(permit.claim_text("one message").is_err());
        source.request();
        assert!(permit.stop_requested());
        assert!(permit.observe(std::future::ready(())).await.is_err());
    }
}
