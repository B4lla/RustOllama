//! Principal-side native subscription adapter boundary. No OAuth token,
//! cookie, provider home path, API key, generic subprocess or raw output
//! crosses this interface. The actual official supervisor lives in F13/F14.
use super::{AccountKey, Dispatch, Hash, Live, Operation, Outcome};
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
}
impl Prepared {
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
