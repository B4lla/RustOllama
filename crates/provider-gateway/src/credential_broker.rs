//! F12a/F19e central operation broker. Never accepts or returns secret
//! material, URLs, arbitrary commands, environment variables or vault bytes.
//! This is an in-memory authority kernel, not mTLS, a vault, a credential
//! helper, an open proxy, or a provider adapter. Host must authenticate peer
//! and user, verify live receipts, persist intent and serialize effect/revoke.
pub mod anchor;
pub mod connector_adapter;
#[cfg(feature = "connector-mcp")]
pub mod mcp_adapter;
#[cfg(feature = "connector-https")]
pub mod connector_https;
pub mod git_adapter;
pub mod host;
pub mod journal;
pub mod local_process;
pub mod maintenance;
pub mod native_adapter;
pub mod recovery;
pub mod remote_result;
pub mod startup;
pub mod supervised;
use super::{
    AccountKey, AccountSnapshot, Billing, Binding, Mode, Negotiated, Scope, ThreadBinding,
};
use ai_domain::{EvidenceId, JobId, RunId};
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::atomic::{AtomicU64, Ordering},
};

pub type Hash = [u8; 32];
const MAX_GRANTS: usize = 4096;
const MAX_ACTIVE: usize = 32;
const MAX_REVOCATIONS: usize = 4096;
const MAX_TTL: u64 = 60_000;
const MAX_EFFECT_MS: u64 = 3_600_000;
const MAX_RESULT: u64 = 8 * 1024 * 1024;
const MAX_TOKENS: u64 = 1_000_000;
static NEXT: AtomicU64 = AtomicU64::new(1);

fn valid(h: Hash) -> bool {
    h != [0; 32]
}
type AccountIndex = (String, String, String);
fn account_index(a: &AccountKey) -> AccountIndex {
    (
        a.owner.as_str().to_owned(),
        a.provider.as_str().to_owned(),
        a.account.as_str().to_owned(),
    )
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Clock,
    Invalid,
    Scope,
    Denied,
    Stale,
    Limit,
    Busy,
    Offline,
    State,
    Evidence,
    Budget,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Node {
    pub id: Hash,
    pub epoch: u64,
    pub certificate_spki: Hash,
}
impl Node {
    fn valid(self) -> bool {
        valid(self.id) && self.epoch != 0 && valid(self.certificate_spki)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub id: JobId,
    pub run: RunId,
    pub scope: Scope,
    pub revision: Hash,
    pub fence: u64,
    pub deadline_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Git,
    NativeProvider,
    Connector,
}
/// Random opaque locator created by the trusted registry, NOT a hash of
/// a password/token and NOT a vault credential. Kept on the principal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CredentialRef {
    pub id: Hash,
    pub generation: u64,
    pub account: AccountKey,
    pub service: Service,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitAction {
    Clone,
    Fetch,
    PullRequestRead,
    Push,
}
/// Exact reviewed host/repository/remote configuration and parameters.
/// Adapter resolves these IDs/digests from its authenticated registry,
/// never interprets them as URL, shell, git config or raw CLI arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitOperation {
    pub action: GitAction,
    pub repository: Hash,
    pub remote: Hash,
    pub parameters: Hash,
    /// Push must include an exact ref update and expected old remote state.
    pub push_precondition: Option<Hash>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeOperation {
    pub thread: ThreadBinding,
    pub request_sha256: Hash,
    pub max_tokens: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Git(GitOperation),
    Native(Box<NativeOperation>),
    Connector(connector_adapter::ConnectorOperation),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub max_result_bytes: u64,
    pub effect_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Access {
    pub node: Node,
    pub job: Job,
    pub credential: CredentialRef,
    pub operation: Operation,
    pub policy_revision: Hash,
    pub limits: Limits,
}
#[derive(Debug, Clone)]
pub struct ProviderLive {
    pub profile: AccountSnapshot,
    pub negotiated: Negotiated,
    /// Host verifies official surface, subscription eligibility and
    /// permitted delegation for this exact private distribution/account.
    pub native_use_authorized: bool,
    pub zero_additional_cost_confirmed: bool,
}
/// Fresh trusted observation, not an incoming worker/model message.
/// target_reviewed includes actual repo config/URL/egress, or official
/// provider surface and scoped payload review. No access is inferred from
/// the fact that a node was paired or a credential was registered.
#[derive(Debug, Clone)]
pub struct Live {
    pub access: Access,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub valid_until_ms: u64,
    pub authenticated_peer: bool,
    pub node_online: bool,
    pub job_active: bool,
    pub credential_current: bool,
    pub principal_ready: bool,
    pub target_reviewed: bool,
    pub provider: Option<ProviderLive>,
}
fn check(access: &Access, live: &Live, now: u64) -> Result<(), Error> {
    if &live.access != access {
        return Err(Error::Stale);
    }
    if !access.node.valid()
        || !valid(access.job.revision)
        || access.job.fence == 0
        || !valid(access.credential.id)
        || access.credential.generation == 0
        || !valid(access.policy_revision)
        || access.credential.account.owner != access.job.scope.owner
    {
        return Err(Error::Scope);
    }
    if now < live.observed_ms
        || now >= live.valid_until_ms
        || now >= access.job.deadline_ms
        || live.valid_until_ms.saturating_sub(live.observed_ms) > MAX_TTL
    {
        return Err(Error::Stale);
    }
    if !live.authenticated_peer
        || !live.node_online
        || !live.job_active
        || !live.credential_current
        || !live.target_reviewed
    {
        return Err(Error::Denied);
    }
    if !live.principal_ready {
        return Err(Error::Offline);
    }
    if !(1..=MAX_RESULT).contains(&access.limits.max_result_bytes)
        || !(1..=MAX_EFFECT_MS).contains(&access.limits.effect_ms)
    {
        return Err(Error::Limit);
    }
    match (&access.operation, access.credential.service, &live.provider) {
        (Operation::Git(g), Service::Git, None) => {
            if ![g.repository, g.remote, g.parameters]
                .into_iter()
                .all(valid)
                || (g.action == GitAction::Push) != g.push_precondition.is_some()
                || g.push_precondition.is_some_and(|p| !valid(p))
            {
                return Err(Error::Invalid);
            }
        }
        (Operation::Connector(c), Service::Connector, None) => {
            if !c.valid_for(&access.credential.account) || !c.valid_access(access, now) {
                return Err(Error::Scope);
            }
        }
        (Operation::Native(n), Service::NativeProvider, Some(p)) => {
            let b: &Binding = n.thread.binding();
            if b.selection().scope != access.job.scope
                || b.selection().account != access.credential.account
                || b.selection().mode != Mode::NativeAgent
                || !valid(n.request_sha256)
            {
                return Err(Error::Scope);
            }
            // A2: never switch to API or unknown billing. This is a central
            // native operation only, not subscription/token sharing.
            if b.billing() != Billing::Subscription
                || !p.native_use_authorized
                || !p.zero_additional_cost_confirmed
            {
                return Err(Error::Budget);
            }
            if !(1..=MAX_TOKENS).contains(&n.max_tokens) {
                return Err(Error::Limit);
            }
            b.revalidate(&p.profile, &p.negotiated, now)
                .map_err(|_| Error::Stale)?;
        }
        _ => return Err(Error::Denied),
    }
    Ok(())
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    access: Access,
    broker_epoch: Hash,
    incarnation: u64,
    evidence: EvidenceId,
    expires_ms: u64,
}
impl Review {
    pub fn access(&self) -> &Access {
        &self.access
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
/// Correlation envelope for a paired worker. Not a bearer credential,
/// cannot be redeemed without the authenticated exact audience and live
/// authority. Nonce is generated externally by the trusted host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grant {
    pub broker_epoch: Hash,
    pub incarnation: u64,
    pub id: u64,
    pub nonce: Hash,
    pub audience: Node,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Issued,
    Dispatched,
    Unknown,
    Completed,
    Failed,
    Cancelled,
    Expired,
    Revoked,
    Reconciled,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    FailedClean,
    CancelledClean,
    Ambiguous,
}
/// Only the principal adapter sees the exact operation. Deliberately not
/// Clone, Debug or Serialize. No credential material is present.
pub struct Dispatch {
    grant: Grant,
    access: Access,
    deadline_ms: u64,
}
impl Dispatch {
    pub fn grant(&self) -> Grant {
        self.grant
    }
    pub fn access(&self) -> &Access {
        &self.access
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResultMetadata {
    pub grant: Grant,
    pub outcome: Outcome,
    pub evidence: EvidenceId,
    pub result_sha256: Hash,
    pub result_bytes: u64,
    pub tokens: Option<u64>,
    pub zero_additional_cost: bool,
    pub redaction_verified: bool,
    pub effects_resolved: bool,
}
/// Bounded audit projection. No operation arguments, provider payload,
/// repo URL, secret identifier/nonce, or user-supplied log text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Audit {
    pub grant_id: u64,
    pub node: Hash,
    pub job: JobId,
    pub run: RunId,
    pub service: Service,
    pub phase: Phase,
    pub at_ms: u64,
    pub evidence: Option<EvidenceId>,
    pub result_bytes: Option<u64>,
    pub result_sha256: Option<Hash>,
}
struct Entry {
    grant: Grant,
    review: Review,
    phase: Phase,
    effect_deadline: Option<u64>,
    live_deadline: u64,
    observed_ms: u64,
    live_evidence: EvidenceId,
    local_secret_claimed: bool,
}
pub struct Broker {
    epoch: Hash,
    instance: u64,
    now: u64,
    available: bool,
    next: u64,
    entries: BTreeMap<u64, Entry>,
    nonces: BTreeSet<Hash>,
    revoked_nodes: BTreeSet<Hash>,
    revoked_credentials: BTreeSet<Hash>,
    revoked_jobs: BTreeSet<String>,
    revoked_accounts: BTreeSet<AccountIndex>,
    locator_accounts: BTreeMap<Hash, (AccountIndex, Service, u64)>,
    evidence: BTreeSet<String>,
    audit: Vec<Audit>,
}
impl Broker {
    pub fn new(epoch: Hash, now: u64) -> Result<Self, Error> {
        if !valid(epoch) {
            return Err(Error::Invalid);
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            epoch,
            instance,
            now,
            available: true,
            next: 0,
            entries: BTreeMap::new(),
            nonces: BTreeSet::new(),
            revoked_nodes: BTreeSet::new(),
            revoked_credentials: BTreeSet::new(),
            revoked_jobs: BTreeSet::new(),
            revoked_accounts: BTreeSet::new(),
            locator_accounts: BTreeMap::new(),
            evidence: BTreeSet::new(),
            audit: Vec::new(),
        })
    }
    fn audit(
        entry: &Entry,
        now: u64,
        evidence: Option<EvidenceId>,
        result: Option<(u64, Hash)>,
    ) -> Audit {
        Audit {
            grant_id: entry.grant.id,
            node: entry.review.access.node.id,
            job: entry.review.access.job.id.clone(),
            run: entry.review.access.job.run.clone(),
            service: entry.review.access.credential.service,
            phase: entry.phase,
            at_ms: now,
            evidence,
            result_bytes: result.map(|r| r.0),
            result_sha256: result.map(|r| r.1),
        }
    }
    pub fn records(&self) -> &[Audit] {
        &self.audit
    }
    pub fn phase(&self, g: &Grant) -> Option<Phase> {
        self.entries
            .get(&g.id)
            .filter(|e| &e.grant == g)
            .map(|e| e.phase)
    }
    fn transition(
        &mut self,
        id: u64,
        phase: Phase,
        evidence: Option<EvidenceId>,
        result: Option<(u64, Hash)>,
    ) -> Result<(), Error> {
        let e = self.entries.get_mut(&id).ok_or(Error::Stale)?;
        e.phase = phase;
        self.audit.push(Self::audit(e, self.now, evidence, result));
        Ok(())
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        let changes: Vec<_> = self
            .entries
            .iter()
            .filter_map(|(id, e)| match e.phase {
                Phase::Issued if now >= e.grant.expires_ms => Some((*id, Phase::Expired)),
                Phase::Dispatched
                    if now >= e.live_deadline || e.effect_deadline.is_some_and(|d| now >= d) =>
                {
                    Some((*id, Phase::Unknown))
                }
                _ => None,
            })
            .collect();
        for (id, phase) in changes {
            self.transition(id, phase, None, None)?;
        }
        Ok(())
    }
    fn preflight(&self, access: &Access, live: &Live) -> Result<(), Error> {
        if !self.available {
            return Err(Error::Offline);
        }
        if self.revoked_nodes.contains(&access.node.id)
            || self.revoked_credentials.contains(&access.credential.id)
            || self.revoked_jobs.contains(access.job.id.as_str())
            || self
                .revoked_accounts
                .contains(&account_index(&access.credential.account))
        {
            return Err(Error::Denied);
        }
        if self
            .locator_accounts
            .get(&access.credential.id)
            .is_some_and(|(account, service, generation)| {
                *account != account_index(&access.credential.account)
                    || *service != access.credential.service
                    || access.credential.generation < *generation
            })
        {
            return Err(Error::Stale);
        }
        check(access, live, self.now)
    }
    /// Review is host-side and exact, not approval. No allocation, no I/O.
    pub fn review(
        &mut self,
        now: u64,
        access: Access,
        live: &Live,
        evidence: EvidenceId,
        ttl_ms: u64,
    ) -> Result<Review, Error> {
        self.advance(now)?;
        self.preflight(&access, live)?;
        if !(1..=MAX_TTL).contains(&ttl_ms) {
            return Err(Error::Limit);
        }
        let mut expires_ms = now
            .checked_add(ttl_ms)
            .ok_or(Error::Limit)?
            .min(live.valid_until_ms)
            .min(access.job.deadline_ms);
        if let Operation::Connector(c)=&access.operation {
            if let Some(deadline)=c.deadline_ms(){expires_ms=expires_ms.min(deadline);}
        }
        if expires_ms<=now{return Err(Error::Stale);}
        Ok(Review {
            access,
            broker_epoch: self.epoch,
            incarnation: self.instance,
            evidence,
            expires_ms,
        })
    }
    /// Explicit confirmation for every action; push also requires a distinct
    /// mutation confirmation. No grant obtained by pairing alone.
    pub fn issue(
        &mut self,
        now: u64,
        r: Review,
        live: &Live,
        nonce: Hash,
        confirmed: bool,
        push_confirmed: bool,
    ) -> Result<Grant, Error> {
        self.advance(now)?;
        if !confirmed
            || matches!(&r.access.operation,Operation::Git(g) if g.action==GitAction::Push)
                && !push_confirmed
        {
            return Err(Error::Denied);
        }
        if r.broker_epoch != self.epoch
            || r.incarnation != self.instance
            || now >= r.expires_ms
            || r.expires_ms - now > MAX_TTL
            || r.expires_ms > live.valid_until_ms
            || r.expires_ms > r.access.job.deadline_ms
        {
            return Err(Error::Stale);
        }
        self.preflight(&r.access, live)?;
        if !valid(nonce)
            || self.nonces.contains(&nonce)
            || self.evidence.contains(r.evidence.as_str())
        {
            return Err(Error::Evidence);
        }
        if self.entries.len() >= MAX_GRANTS
            || self
                .entries
                .values()
                .filter(|e| matches!(e.phase, Phase::Issued | Phase::Dispatched | Phase::Unknown))
                .count()
                >= MAX_ACTIVE
        {
            return Err(Error::Limit);
        }
        self.check_conflict(&r.access, None)?;
        self.next = self.next.checked_add(1).ok_or(Error::Limit)?;
        let grant = Grant {
            broker_epoch: self.epoch,
            incarnation: self.instance,
            id: self.next,
            nonce,
            audience: r.access.node,
            expires_ms: r.expires_ms,
        };
        self.nonces.insert(nonce);
        self.evidence.insert(r.evidence.as_str().to_owned());
        self.locator_accounts.insert(
            r.access.credential.id,
            (
                account_index(&r.access.credential.account),
                r.access.credential.service,
                r.access.credential.generation,
            ),
        );
        let entry = Entry {
            grant,
            review: r,
            phase: Phase::Issued,
            effect_deadline: None,
            live_deadline: live.valid_until_ms,
            observed_ms: live.observed_ms,
            live_evidence: live.evidence.clone(),
            local_secret_claimed: false,
        };
        self.audit.push(Self::audit(
            &entry,
            now,
            Some(entry.review.evidence.clone()),
            None,
        ));
        self.entries.insert(grant.id, entry);
        Ok(grant)
    }
    fn check_conflict(&self, access: &Access, except: Option<u64>) -> Result<(), Error> {
        for (id, e) in &self.entries {
            if Some(*id) == except
                || !matches!(e.phase, Phase::Issued | Phase::Dispatched | Phase::Unknown)
            {
                continue;
            }
            let a = &e.review.access;
            // Do not bypass an uncertain operation by rotating a locator,
            // changing job, or selecting the same account on another node.
            if a.credential.account == access.credential.account
                || a.credential.id == access.credential.id
                || a.job.id == access.job.id
            {
                return Err(Error::Busy);
            }
            // Conservative global A2 gate: one native operation at a time.
            // Unknown cost must not be bypassed by selecting another account.
            if matches!(&a.operation, Operation::Native(_))
                && matches!(&access.operation, Operation::Native(_))
            {
                return Err(Error::Busy);
            }
        }
        Ok(())
    }
    /// The authenticated audience is a trusted host observation, not the
    /// audience field supplied by the worker. Consume the grant before any
    /// external effect; no replay, no arbitrary credential-get operation.
    pub fn redeem(
        &mut self,
        now: u64,
        g: Grant,
        authenticated: Node,
        live: &Live,
    ) -> Result<Dispatch, Error> {
        self.advance(now)?;
        let e = self
            .entries
            .get(&g.id)
            .filter(|e| e.grant == g)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Issued {
            return Err(Error::State);
        }
        if authenticated != g.audience {
            return Err(Error::Scope);
        }
        let access = e.review.access.clone();
        let checked = self
            .preflight(&access, live)
            .and_then(|_| Self::check_observation(e, live))
            .and_then(|_| self.check_conflict(&access, Some(g.id)));
        if let Err(err) = checked {
            self.transition(g.id, Phase::Revoked, None, None)?;
            return Err(err);
        }
        let mut deadline = now
            .checked_add(access.limits.effect_ms)
            .ok_or(Error::Limit)?
            .min(access.job.deadline_ms);
        if let Operation::Native(n) = &access.operation {
            deadline = deadline.min(n.thread.binding().valid_until_ms);
        }
        if let Operation::Connector(c)=&access.operation {
            if let Some(limit)=c.deadline_ms(){deadline=deadline.min(limit).min(g.expires_ms);}
        }
        if deadline <= now {
            return Err(Error::Stale);
        }
        let e = self.entries.get_mut(&g.id).ok_or(Error::State)?;
        e.effect_deadline = Some(deadline);
        e.live_deadline = live.valid_until_ms.min(deadline);
        e.observed_ms = live.observed_ms;
        e.live_evidence = live.evidence.clone();
        self.transition(g.id, Phase::Dispatched, Some(live.evidence.clone()), None)?;
        Ok(Dispatch {
            grant: g,
            access,
            deadline_ms: deadline,
        })
    }
    fn check_observation(e: &Entry, live: &Live) -> Result<(), Error> {
        if live.observed_ms < e.observed_ms
            || (live.observed_ms == e.observed_ms && live.evidence != e.live_evidence)
            || (live.observed_ms > e.observed_ms && live.evidence == e.live_evidence)
        {
            return Err(Error::Stale);
        }
        // Same observation may be checked until expiry, but may not extend
        // its original validity even if a caller changes a timestamp.
        if live.observed_ms == e.observed_ms
            && live.valid_until_ms > e.live_deadline
            && e.effect_deadline.is_none_or(|d| e.live_deadline < d)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Revalidate exact authenticated observations before continuing. A
    /// missed live deadline is uncertainty, not a renewable expired lease.
    pub fn revalidate(&mut self, now: u64, d: &Dispatch, live: &Live) -> Result<(), Error> {
        self.advance(now)?;
        let e = self
            .entries
            .get(&d.grant.id)
            .filter(|e| e.grant == d.grant)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Dispatched || e.review.access != d.access {
            return Err(Error::State);
        }
        if let Err(err) = self
            .preflight(&d.access, live)
            .and_then(|_| Self::check_observation(e, live))
        {
            self.transition(d.grant.id, Phase::Unknown, None, None)?;
            return Err(err);
        }
        let e = self.entries.get_mut(&d.grant.id).ok_or(Error::State)?;
        e.live_deadline = live
            .valid_until_ms
            .min(d.deadline_ms)
            .min(e.effect_deadline.unwrap_or(d.deadline_ms));
        e.observed_ms = live.observed_ms;
        e.live_evidence = live.evidence.clone();
        Ok(())
    }
    /// Completion carries only redacted metadata. Invalid/unknown effect
    /// retains an account/job hold until explicitly reconciled.
    pub fn finish(
        &mut self,
        now: u64,
        d: Dispatch,
        r: ResultMetadata,
        live: &Live,
    ) -> Result<(), Error> {
        self.finish_checked(now,d,r,live,false)
    }
    fn finish_checked(&mut self,now:u64,d:Dispatch,r:ResultMetadata,live:&Live,_mcp_verified:bool)->Result<(),Error>{
        self.revalidate(now, &d, live)?;
        let e = self
            .entries
            .get(&d.grant.id)
            .filter(|e| e.grant == d.grant)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Dispatched || e.review.access != d.access {
            return Err(Error::State);
        }
        #[cfg(feature="connector-mcp")]
        if matches!(&d.access.operation,Operation::Connector(c) if c.requires_typed_completion())!=_mcp_verified{
            self.transition(d.grant.id,Phase::Unknown,None,None)?;
            return Err(Error::Evidence);
        }
        if r.grant != d.grant {
            self.transition(d.grant.id, Phase::Unknown, None, None)?;
            return Err(Error::Stale);
        }
        let usage_ok = match &d.access.operation {
            Operation::Native(n) => {
                r.tokens.is_some_and(|t| t <= n.max_tokens) && r.zero_additional_cost
            }
            Operation::Git(_) => r.tokens.is_none(),
            Operation::Connector(_) => r.tokens.is_none() && r.zero_additional_cost,
        };
        if !r.redaction_verified
            || !r.effects_resolved
            || r.outcome == Outcome::Ambiguous
            || !valid(r.result_sha256)
            || r.result_bytes > d.access.limits.max_result_bytes
            || self.evidence.contains(r.evidence.as_str())
            || !usage_ok
        {
            self.transition(d.grant.id, Phase::Unknown, None, None)?;
            return Err(Error::Evidence);
        }
        self.evidence.insert(r.evidence.as_str().to_owned());
        let phase = match r.outcome {
            Outcome::Completed => Phase::Completed,
            Outcome::FailedClean => Phase::Failed,
            Outcome::CancelledClean => Phase::Cancelled,
            Outcome::Ambiguous => Phase::Unknown,
        };
        self.transition(
            d.grant.id,
            phase,
            Some(r.evidence),
            Some((r.result_bytes, r.result_sha256)),
        )
    }
    pub fn interrupt(&mut self, now: u64, g: &Grant) -> Result<(), Error> {
        self.advance(now)?;
        match self.phase(g) {
            Some(Phase::Issued) => self.transition(g.id, Phase::Cancelled, None, None),
            Some(Phase::Dispatched) => self.transition(g.id, Phase::Unknown, None, None),
            Some(Phase::Unknown) => Ok(()),
            _ => Err(Error::State),
        }
    }
    fn revoke_matching(&mut self, f: impl Fn(&Access) -> bool) -> Result<Vec<Grant>, Error> {
        let changes: Vec<_> = self
            .entries
            .values()
            .filter(|e| f(&e.review.access))
            .filter_map(|e| match e.phase {
                Phase::Issued => Some((e.grant, Phase::Revoked)),
                Phase::Dispatched => Some((e.grant, Phase::Unknown)),
                _ => None,
            })
            .collect();
        let mut stops = Vec::new();
        for (g, p) in changes {
            self.transition(g.id, p, None, None)?;
            if p == Phase::Unknown {
                stops.push(g);
            }
        }
        Ok(stops)
    }
    /// Latch revocation for the entire broker epoch; no re-enrollment
    /// through a different session/credential generation with the same ID.
    pub fn revoke_node(&mut self, now: u64, node: Hash) -> Result<Vec<Grant>, Error> {
        self.advance(now)?;
        if !valid(node) {
            return Err(Error::Invalid);
        }
        if self.revoked_nodes.len() >= MAX_REVOCATIONS && !self.revoked_nodes.contains(&node) {
            return Err(Error::Limit);
        }
        self.revoked_nodes.insert(node);
        self.revoke_matching(|a| a.node.id == node)
    }
    pub fn revoke_credential(&mut self, now: u64, credential: Hash) -> Result<Vec<Grant>, Error> {
        self.advance(now)?;
        if !valid(credential) {
            return Err(Error::Invalid);
        }
        if self.revoked_credentials.len() >= MAX_REVOCATIONS
            && !self.revoked_credentials.contains(&credential)
        {
            return Err(Error::Limit);
        }
        self.revoked_credentials.insert(credential);
        self.revoke_matching(|a| a.credential.id == credential)
    }
    pub fn revoke_job(&mut self, now: u64, job: &JobId) -> Result<Vec<Grant>, Error> {
        self.advance(now)?;
        if self.revoked_jobs.len() >= MAX_REVOCATIONS && !self.revoked_jobs.contains(job.as_str()) {
            return Err(Error::Limit);
        }
        self.revoked_jobs.insert(job.as_str().to_owned());
        self.revoke_matching(|a| &a.job.id == job)
    }
    /// Account logout/revocation is independent of locator or generation.
    pub fn revoke_account(&mut self, now: u64, account: &AccountKey) -> Result<Vec<Grant>, Error> {
        self.advance(now)?;
        let key = account_index(account);
        if self.revoked_accounts.len() >= MAX_REVOCATIONS && !self.revoked_accounts.contains(&key) {
            return Err(Error::Limit);
        }
        self.revoked_accounts.insert(key);
        self.revoke_matching(|a| &a.credential.account == account)
    }
    /// Principal unavailable: fail closed for credentials. This does not
    /// cancel unrelated local/no-secret jobs outside this broker.
    pub fn set_available(
        &mut self,
        now: u64,
        available: bool,
        confirmed: bool,
    ) -> Result<Vec<Grant>, Error> {
        self.advance(now)?;
        if available && !confirmed {
            return Err(Error::Denied);
        }
        self.available = available;
        if available {
            Ok(Vec::new())
        } else {
            self.revoke_matching(|_| true)
        }
    }
    /// Local secret access is an additional one-shot latch, not a grant.
    pub(crate) fn claim_local_secret(&mut self, now: u64, d: &Dispatch) -> Result<bool, Error> {
        self.advance(now)?;
        let e = self
            .entries
            .get_mut(&d.grant.id)
            .filter(|e| e.grant == d.grant)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Dispatched || e.review.access != d.access {
            return Err(Error::State);
        }
        if e.local_secret_claimed {
            return Ok(false);
        }
        e.local_secret_claimed = true;
        Ok(true)
    }
    /// Conservative completeness check includes historical locator bindings
    /// and all in-memory grants. Revocation alone is not terminal evidence.
    fn connector_account_indices(&self,provider:&str)->BTreeSet<AccountIndex>{
        self.locator_accounts.values().map(|(a,_,_)|a.clone())
            .chain(self.entries.values().map(|e|account_index(&e.review.access.credential.account)))
            .filter(|a|a.1==provider).collect()
    }
    fn connector_accounts_retired(&self,provider:&str)->bool{
        let retired=|a:&AccountIndex|a.1!=provider||self.revoked_accounts.contains(a);
        self.locator_accounts.values().all(|(a,_,_)|retired(a))
            &&self.entries.values().all(|e|{
                let a=account_index(&e.review.access.credential.account);
                retired(&a)&&(a.1!=provider||!matches!(e.phase,Phase::Issued|Phase::Dispatched|Phase::Unknown))
            })
    }

    pub fn has_unresolved_credential(&self, credential: Hash) -> bool {
        self.entries.values().any(|e| {
            e.review.access.credential.id == credential
                && matches!(e.phase, Phase::Dispatched | Phase::Unknown)
        })
    }
    pub fn stop_required(&self) -> Vec<Grant> {
        self.entries
            .values()
            .filter(|e| e.phase == Phase::Unknown)
            .map(|e| e.grant)
            .collect()
    }
    /// Trusted operator reconciliation, not success of the original call.
    /// No automatic replay. For native provider an unresolved/nonzero
    /// additional cost blocks reuse until an external policy decision.
    pub fn reconcile(
        &mut self,
        now: u64,
        g: &Grant,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        zero_additional_cost: bool,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let e = self
            .entries
            .get(&g.id)
            .filter(|e| &e.grant == g)
            .ok_or(Error::Stale)?;
        if e.phase != Phase::Unknown {
            return Err(Error::State);
        }
        if !confirmed
            || !effects_resolved
            || self.evidence.contains(evidence.as_str())
            || matches!(
                &e.review.access.operation,
                Operation::Native(_) | Operation::Connector(_)
            ) && !zero_additional_cost
        {
            return Err(Error::Evidence);
        }
        self.evidence.insert(evidence.as_str().to_owned());
        self.transition(g.id, Phase::Reconciled, Some(evidence), None)
    }
}

#[cfg(test)]
mod connector_retirement_tests {
    use super::*;
    #[test]
    fn historical_locator_requires_exact_account_revocation() -> Result<(),Error> {
        let mut broker=Broker::new([1;32],10)?;
        let account=AccountKey{owner:ai_domain::OwnerId::parse("owner").map_err(|_|Error::Invalid)?,
            provider:crate::ProviderId::parse("stripe").map_err(|_|Error::Invalid)?,
            account:crate::AccountId::parse("account").map_err(|_|Error::Invalid)?};
        broker.locator_accounts.insert([2;32],(account_index(&account),Service::Connector,1));
        assert!(!broker.connector_accounts_retired("stripe"));
        assert!(broker.connector_accounts_retired("neon"));
        let _=broker.revoke_account(11,&account)?;
        assert!(broker.connector_accounts_retired("stripe"));
        Ok(())
    }
}
