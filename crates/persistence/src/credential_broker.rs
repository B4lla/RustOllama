//! Offline central credential broker journal. No vault reads, raw secrets,
//! HTTP, shell, provider sessions or MCP invocation. Only trusted host may
//! call these functions. A receipt is not a network bearer token.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::connector_call::{Candidate, active_review, checked_payload};
use crate::effective_tool_policy::evaluate_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    ConnectorCallSpec, Instance, NodeKey, PolicyDecision, PreferenceScope, ProviderAccountKey,
    Result, ReviewReadiness, StoreError, ToolAction, ToolIntent,
};
use ai_domain::{ProjectId, RunId, SessionId};
use sha2::{Digest, Sha256};
use sqlx::{Row, Sqlite, Transaction};

const MAX_BYTES: u64 = 1024 * 1024;
const MAX_TTL: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GitBrokerHost {
    Github,
    Gitlab,
}
impl GitBrokerHost {
    fn name(self) -> &'static str {
        match self {
            Self::Github => "github",
            Self::Gitlab => "gitlab",
        }
    }
}
/// Public account identity only. Vault alias never returned by broker APIs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitBrokerAccount {
    pub id: String,
    pub epoch: u64,
    pub host: GitBrokerHost,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerJob {
    pub run: RunId,
    pub task: String,
    pub attempt: String,
    pub session: SessionId,
    pub project: ProjectId,
    pub parent_grants_hash: [u8; 32],
}
/// Supplied independently by future authenticated transport, not from wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerPeer {
    pub node: NodeKey,
    pub spki_hash: [u8; 32],
    pub channel_hash: [u8; 32],
}
/// No arbitrary URL, command, credential helper or write operation.
/// Provider payload is opaque and must be checked by the official adapter
/// before any real execution. The caller retains payload in its memory.
pub enum BrokerRequest<'a> {
    GitPrRead {
        account: &'a GitBrokerAccount,
        namespace: &'a str,
        repository: &'a str,
        number: u64,
    },
    ProviderTurn {
        account: &'a ProviderAccountKey,
        capability_revision: u64,
        model: &'a str,
        payload: &'a [u8],
        token_budget: u64,
    },
    ConnectorRead {
        intent: &'a ToolIntent,
        spec: &'a ConnectorCallSpec,
        args: &'a str,
        approval_id: &'a str,
    },
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct RequestMeta {
    operation: &'static str,
    account: String,
    epoch: u64,
    installation: Option<String>,
    revision: Option<u64>,
    call: Option<String>,
    target: [u8; 32],
    request: [u8; 32],
    bytes: u64,
    tokens: u64,
}
/// Preview of exact request plus policy fence. Not an approval or token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerReview {
    pub target_hash: [u8; 32],
    pub request_hash: [u8; 32],
    pub policy_hash: [u8; 32],
    pub digest: [u8; 32],
    pub request_bytes: u64,
    pub token_budget: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerGrantDraft {
    pub id: String,
    pub nonce_hash: [u8; 32],
    pub approval_hash: [u8; 32],
    pub actor_ref: String,
    pub review_digest: [u8; 32],
    pub max_result_bytes: u64,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerGrantKey {
    pub id: String,
    pub digest: [u8; 32],
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrokerGrantState {
    StructurallyAvailable,
    Unavailable,
    Unresolved,
    Completed,
    Failed,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BrokerGrantStatus {
    pub key: BrokerGrantKey,
    pub state: BrokerGrantState,
    pub job: BrokerJob,
    pub node: NodeKey,
    pub issued_ms: u64,
    pub expires_ms: u64,
    pub claimed_ms: Option<u64>,
    pub revoked_ms: Option<u64>,
    pub max_result_bytes: u64,
    pub token_budget: u64,
    pub reported_tokens: Option<u64>,
}
/// Only bounded sanitized-result metadata or explicit failure evidence.
/// Unknown usage remains unknown; the full budget stays reserved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerResolution {
    Completed {
        result_hash: [u8; 32],
        bytes: u64,
        reported_tokens: Option<u64>,
    },
    Failed,
}
fn denied() -> StoreError {
    StoreError::AuthorityTransition
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}
fn text(h: &mut Sha256, s: &str) {
    field(h, s.as_bytes());
}
fn n(h: &mut Sha256, v: u64) {
    h.update(v.to_be_bytes());
}
fn opt_text(h: &mut Sha256, s: Option<&str>) {
    match s {
        Some(s) => {
            h.update([1]);
            text(h, s);
        }
        None => h.update([0]),
    }
}
fn opt_num(h: &mut Sha256, v: Option<u64>) {
    match v {
        Some(v) => {
            h.update([1]);
            n(h, v);
        }
        None => h.update([0]),
    }
}
fn safe_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 100
        && s.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        && !s.ends_with('.')
        && !s.ends_with(".git")
        && !s.contains("..")
}
fn valid_job(j: &BrokerJob, p: &BrokerPeer) -> bool {
    valid_id(&j.task)
        && valid_id(&j.attempt)
        && valid_hash(&j.parent_grants_hash)
        && valid_id(&p.node.id)
        && p.node.epoch > 0
        && valid_hash(&p.spki_hash)
        && valid_hash(&p.channel_hash)
}
fn meta(req: &BrokerRequest<'_>) -> Result<RequestMeta> {
    match req {
        BrokerRequest::GitPrRead {
            account,
            namespace,
            repository,
            number,
        } => {
            // Single namespace segment in this restrictive profile. No
            // redirects, custom hosts, remote helpers or URL interpolation.
            if !valid_id(&account.id)
                || account.epoch == 0
                || !safe_segment(namespace)
                || !safe_segment(repository)
                || *number == 0
            {
                return Err(denied());
            }
            let mut h = Sha256::new();
            h.update(b"rust-ai/broker-git-target/v1");
            text(&mut h, account.host.name());
            text(&mut h, namespace);
            text(&mut h, repository);
            let target: [u8; 32] = h.finalize().into();
            let mut h = Sha256::new();
            h.update(b"rust-ai/broker-git-pr/v1");
            h.update(target);
            n(&mut h, *number);
            Ok(RequestMeta {
                operation: "git_pr_read",
                account: account.id.clone(),
                epoch: account.epoch,
                installation: None,
                revision: None,
                call: None,
                target,
                request: h.finalize().into(),
                bytes: namespace.len() as u64 + repository.len() as u64 + 8,
                tokens: 0,
            })
        }
        BrokerRequest::ProviderTurn {
            account,
            capability_revision,
            model,
            payload,
            token_budget,
        } => {
            if !valid_id(&account.id)
                || account.epoch == 0
                || *capability_revision == 0
                || !safe_segment(model)
                || payload.is_empty()
                || payload.len() as u64 > MAX_BYTES
                || *token_budget == 0
            {
                return Err(denied());
            }
            let mut h = Sha256::new();
            h.update(b"rust-ai/broker-provider-target/v1");
            text(&mut h, &account.id);
            n(&mut h, account.epoch);
            n(&mut h, *capability_revision);
            text(&mut h, model);
            Ok(RequestMeta {
                operation: "provider_turn",
                account: account.id.clone(),
                epoch: account.epoch,
                installation: None,
                revision: Some(*capability_revision),
                call: None,
                target: h.finalize().into(),
                request: digest(payload),
                bytes: payload.len() as u64,
                tokens: *token_budget,
            })
        }
        BrokerRequest::ConnectorRead {
            intent,
            spec,
            args,
            approval_id,
        } => {
            let a = &spec.catalog.account;
            if intent.action != ToolAction::Read
                || !valid_id(approval_id)
                || args.is_empty()
                || args.len() as u64 > MAX_BYTES
                || digest(args.as_bytes()) != intent.args_hash
            {
                return Err(denied());
            }
            Ok(RequestMeta {
                operation: "connector_read",
                account: a.account.clone(),
                epoch: a.epoch,
                installation: Some(a.installation.clone()),
                revision: Some(spec.catalog.revision),
                call: Some(intent.call_id.clone()),
                target: intent.target_hash,
                request: intent.args_hash,
                bytes: args.len() as u64,
                tokens: 0,
            })
        }
    }
}
async fn job_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    j: &BrokerJob,
    p: &BrokerPeer,
    now: u64,
) -> Result<String> {
    if !valid_job(j, p) {
        return Err(denied());
    }
    let owner = owner(tx, uid, &PreferenceScope::Session(j.session.clone())).await?;
    let found:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM broker_running_job WHERE owner_id=?1 AND run_id=?2 AND task_id=?3 AND attempt_id=?4 AND session_id=?5 AND project_id=?6 AND node_id=?7 AND node_epoch=?8 AND spki_hash=?9 AND grants_hash=?10 AND active_ms<=?11 AND expires_ms>?11)")
        .bind(&owner).bind(j.run.as_str()).bind(&j.task).bind(&j.attempt).bind(j.session.as_str()).bind(j.project.as_str()).bind(&p.node.id).bind(int(p.node.epoch)?)
        .bind(p.spki_hash.as_slice()).bind(j.parent_grants_hash.as_slice()).bind(int(now)?).fetch_one(&mut **tx).await?;
    if found != 1 {
        return Err(denied());
    }
    Ok(owner)
}
async fn policy_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    j: &BrokerJob,
    m: &RequestMeta,
    now: u64,
) -> Result<[u8; 32]> {
    let mut h = Sha256::new();
    h.update(b"rust-ai/broker-policy/v1");
    for action in [
        ToolAction::Read,
        ToolAction::Network,
        ToolAction::Credential,
    ] {
        let p = evaluate_on(tx, uid, &j.session, action, m.target, now).await?;
        if p.decision == PolicyDecision::Deny || p.workspace_revision.is_none() {
            return Err(denied());
        }
        h.update(p.hash);
    }
    Ok(h.finalize().into())
}
async fn physical_connector(
    db: &Instance,
    uid: u32,
    j: &BrokerJob,
    req: &BrokerRequest<'_>,
    now: u64,
) -> Result<Option<(String, Candidate)>> {
    match req {
        BrokerRequest::ConnectorRead {
            intent, spec, args, ..
        } => {
            if intent.run != j.run || intent.session != j.session {
                return Err(denied());
            }
            Ok(Some(
                checked_payload(db, uid, intent, spec, args, now).await?,
            ))
        }
        _ => Ok(None),
    }
}
async fn request_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    owner: &str,
    j: &BrokerJob,
    req: &BrokerRequest<'_>,
    candidate: Option<&(String, Candidate)>,
    now: u64,
    claimed: bool,
) -> Result<()> {
    let at = int(now)?;
    match req {
        BrokerRequest::GitPrRead { account, .. } => {
            let ok:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM broker_git_account WHERE owner_id=? AND account_id=? AND epoch=? AND host=? AND revoked_ms IS NULL AND bound_ms<=?)")
                .bind(owner).bind(&account.id).bind(int(account.epoch)?).bind(account.host.name()).bind(at).fetch_one(&mut **tx).await?;
            if ok != 1 {
                return Err(denied());
            }
        }
        BrokerRequest::ProviderTurn {
            account,
            capability_revision,
            ..
        } => {
            let ok:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM provider_account_epoch a JOIN provider_capability_revision c USING(owner_id,account_id,epoch) JOIN provider_session_binding b USING(owner_id,account_id,epoch) WHERE a.owner_id=?1 AND a.account_id=?2 AND a.epoch=?3 AND c.revision_no=?4 AND b.capability_revision=?4 AND b.session_id=?5 AND a.revoked_ms IS NULL AND a.provider IN ('codex','claude') AND a.billing_kind='subscription' AND a.bound_ms<=?6 AND b.created_ms<=?6 AND c.observed_ms<=?6 AND c.expires_ms>?6 AND c.revision_no=(SELECT max(x.revision_no) FROM provider_capability_revision x WHERE x.owner_id=a.owner_id AND x.account_id=a.account_id AND x.epoch=a.epoch))")
                .bind(owner).bind(&account.id).bind(int(account.epoch)?).bind(int(*capability_revision)?).bind(j.session.as_str()).bind(at).fetch_one(&mut **tx).await?;
            if ok != 1 {
                return Err(denied());
            }
        }
        BrokerRequest::ConnectorRead {
            intent,
            spec,
            approval_id,
            ..
        } => {
            let (o, c) = candidate.ok_or_else(denied)?;
            if o != owner {
                return Err(denied());
            }
            if !claimed {
                let (ready, id) = active_review(tx, uid, owner, intent, spec, c, now).await?;
                if ready != ReviewReadiness::DeclaredApproval || id.as_deref() != Some(*approval_id)
                {
                    return Err(denied());
                }
            } else {
                // Physical schema/args have been rechecked, exact intent and
                // current spec checked by checked_payload. Live SQL additionally
                // requires the same approval, dispatch receipt and catalog.
                if !crate::tool_intent_metadata::exact_intent(tx, owner, intent).await? {
                    return Err(denied());
                }
                let ok:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM tool_approval a JOIN tool_call_event e ON e.owner_id=a.owner_id AND e.call_id=a.call_id AND e.approval_id=a.approval_id AND e.state='dispatch_intent' WHERE a.owner_id=? AND a.call_id=? AND a.approval_id=? AND a.decision='approved')")
                    .bind(owner).bind(&intent.call_id).bind(*approval_id).fetch_one(&mut **tx).await?;
                if ok != 1 {
                    return Err(denied());
                }
            }
        }
    }
    Ok(())
}
fn review_digest(
    owner: &str,
    j: &BrokerJob,
    p: &BrokerPeer,
    m: &RequestMeta,
    policy: [u8; 32],
) -> BrokerReview {
    let mut h = Sha256::new();
    h.update(b"rust-ai/broker-review/v1");
    for t in [
        owner,
        j.run.as_str(),
        j.task.as_str(),
        j.attempt.as_str(),
        j.session.as_str(),
        j.project.as_str(),
        p.node.id.as_str(),
        m.operation,
        m.account.as_str(),
    ] {
        text(&mut h, t);
    }
    for v in [p.node.epoch, m.epoch, m.bytes, m.tokens] {
        n(&mut h, v);
    }
    opt_text(&mut h, m.installation.as_deref());
    opt_num(&mut h, m.revision);
    opt_text(&mut h, m.call.as_deref());
    for v in [
        j.parent_grants_hash,
        p.spki_hash,
        p.channel_hash,
        m.target,
        m.request,
        policy,
    ] {
        h.update(v);
    }
    BrokerReview {
        target_hash: m.target,
        request_hash: m.request,
        policy_hash: policy,
        digest: h.finalize().into(),
        request_bytes: m.bytes,
        token_budget: m.tokens,
    }
}
fn grant_digest(review: &BrokerReview, d: &BrokerGrantDraft, issued: u64) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rust-ai/broker-grant/v1");
    h.update(review.digest);
    text(&mut h, &d.id);
    text(&mut h, &d.actor_ref);
    h.update(d.nonce_hash);
    h.update(d.approval_hash);
    for v in [issued, d.expires_ms, d.max_result_bytes] {
        n(&mut h, v);
    }
    h.finalize().into()
}
fn draft_ok(d: &BrokerGrantDraft, now: u64) -> bool {
    valid_id(&d.id)
        && valid_id(&d.actor_ref)
        && valid_hash(&d.nonce_hash)
        && valid_hash(&d.approval_hash)
        && valid_hash(&d.review_digest)
        && (1..=MAX_BYTES).contains(&d.max_result_bytes)
        && d.expires_ms
            .checked_sub(now)
            .is_some_and(|v| (1..=MAX_TTL).contains(&v))
}
async fn checked_grant(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    j: &BrokerJob,
    p: &BrokerPeer,
    req: &BrokerRequest<'_>,
    candidate: Option<&(String, Candidate)>,
    key: &BrokerGrantKey,
    now: u64,
    claimed: bool,
) -> Result<(String, RequestMeta)> {
    if !valid_id(&key.id) || !valid_hash(&key.digest) {
        return Err(denied());
    }
    let owner = job_on(tx, uid, j, p, now).await?;
    let m = meta(req)?;
    request_on(tx, uid, &owner, j, req, candidate, now, claimed).await?;
    let policy = policy_on(tx, uid, j, &m, now).await?;
    let review = review_digest(&owner, j, p, &m, policy);
    let row=sqlx::query("SELECT g.*,c.recorded_ms AS claimed FROM credential_broker_live g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id) WHERE g.owner_id=? AND g.grant_id=? AND g.grant_hash=? AND g.issued_ms<=? AND g.expires_ms>? AND g.active_ms<=?")
        .bind(&owner).bind(&key.id).bind(key.digest.as_slice()).bind(int(now)?).bind(int(now)?).bind(int(now)?).fetch_optional(&mut **tx).await?.ok_or_else(denied)?;
    let issued = uint(row.try_get("issued_ms")?)?;
    let draft = BrokerGrantDraft {
        id: key.id.clone(),
        nonce_hash: decode_hash(row.try_get("nonce_hash")?)?,
        approval_hash: decode_hash(row.try_get("approval_hash")?)?,
        actor_ref: row.try_get("actor_ref")?,
        review_digest: review.digest,
        max_result_bytes: uint(row.try_get("max_result_bytes")?)?,
        expires_ms: uint(row.try_get("expires_ms")?)?,
    };
    let claim_at: Option<i64> = row.try_get("claimed")?;
    let at = int(now)?;
    if grant_digest(&review, &draft, issued) != key.digest
        || decode_hash(row.try_get("policy_hash")?)? != policy
        || claim_at.is_some() != claimed
        || claim_at.is_some_and(|v| v > at)
    {
        return Err(denied());
    }
    Ok((owner, m))
}
impl Instance {
    /// Record a host-reviewed opaque OS-vault reference, never read it.
    pub async fn record_git_broker_account(
        &mut self,
        uid: u32,
        id: &str,
        expected: u64,
        host: GitBrokerHost,
        vault_ref: &str,
        review_hash: [u8; 32],
        now: u64,
    ) -> Result<GitBrokerAccount> {
        if !valid_id(id) || !valid_id(vault_ref) || !valid_hash(&review_hash) {
            return Err(denied());
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let epoch = expected.checked_add(1).ok_or(StoreError::IntegerRange)?;
        sqlx::query("INSERT INTO broker_git_account(owner_id,account_id,epoch,host,vault_ref,review_hash,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(id).bind(int(epoch)?).bind(host.name()).bind(vault_ref).bind(review_hash.as_slice()).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(GitBrokerAccount {
            id: id.into(),
            epoch,
            host,
        })
    }
    pub async fn revoke_git_broker_account(
        &mut self,
        uid: u32,
        a: &GitBrokerAccount,
        now: u64,
    ) -> Result<()> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let changed=sqlx::query("UPDATE broker_git_account SET revoked_ms=? WHERE owner_id=? AND account_id=? AND epoch=? AND host=? AND revoked_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(&a.id).bind(int(a.epoch)?).bind(a.host.name()).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(denied());
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn review_broker_request(
        &self,
        uid: u32,
        j: &BrokerJob,
        p: &BrokerPeer,
        req: &BrokerRequest<'_>,
        now: u64,
    ) -> Result<BrokerReview> {
        let m = meta(req)?;
        let c = physical_connector(self, uid, j, req, now).await?;
        let mut tx = self.pool.begin().await?;
        let owner = job_on(&mut tx, uid, j, p, now).await?;
        request_on(&mut tx, uid, &owner, j, req, c.as_ref(), now, false).await?;
        let policy = policy_on(&mut tx, uid, j, &m, now).await?;
        let review = review_digest(&owner, j, p, &m, policy);
        tx.commit().await?;
        Ok(review)
    }
    /// Exact approval is a host declaration; no execution is authorized by
    /// this offline journal alone. Budget is reserved conservatively at issue.
    pub async fn issue_broker_grant(
        &mut self,
        uid: u32,
        j: &BrokerJob,
        p: &BrokerPeer,
        req: &BrokerRequest<'_>,
        d: &BrokerGrantDraft,
        now: u64,
    ) -> Result<BrokerGrantKey> {
        if !draft_ok(d, now) {
            return Err(denied());
        }
        let m = meta(req)?;
        let c = physical_connector(self, uid, j, req, now).await?;
        let mut tx = self.pool.begin().await?;
        let owner = job_on(&mut tx, uid, j, p, now).await?;
        request_on(&mut tx, uid, &owner, j, req, c.as_ref(), now, false).await?;
        let policy = policy_on(&mut tx, uid, j, &m, now).await?;
        let review = review_digest(&owner, j, p, &m, policy);
        if d.review_digest != review.digest {
            return Err(denied());
        }
        let key = BrokerGrantKey {
            id: d.id.clone(),
            digest: grant_digest(&review, d, now),
        };
        sqlx::query("INSERT INTO credential_broker_grant VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(&key.id).bind(j.run.as_str()).bind(&j.task).bind(&j.attempt).bind(j.session.as_str()).bind(j.project.as_str())
            .bind(&p.node.id).bind(int(p.node.epoch)?).bind(p.channel_hash.as_slice()).bind(d.nonce_hash.as_slice()).bind(m.operation)
            .bind(&m.account).bind(int(m.epoch)?).bind(m.installation.as_deref()).bind(m.revision.map(int).transpose()?).bind(m.call.as_deref())
            .bind(m.target.as_slice()).bind(m.request.as_slice()).bind(policy.as_slice()).bind(j.parent_grants_hash.as_slice())
            .bind(d.approval_hash.as_slice()).bind(&d.actor_ref).bind(key.digest.as_slice()).bind(int(m.bytes)?).bind(int(d.max_result_bytes)?)
            .bind(int(m.tokens)?).bind(int(now)?).bind(int(d.expires_ms)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(key)
    }
    /// One-use claim before effects. For connector calls consume the existing
    /// exact approval in the same SQL transaction. No adapter is invoked.
    pub async fn claim_broker_grant(
        &mut self,
        uid: u32,
        j: &BrokerJob,
        p: &BrokerPeer,
        req: &BrokerRequest<'_>,
        key: &BrokerGrantKey,
        now: u64,
    ) -> Result<()> {
        let c = physical_connector(self, uid, j, req, now).await?;
        let mut tx = self.pool.begin().await?;
        let (owner, m) =
            checked_grant(&mut tx, uid, j, p, req, c.as_ref(), key, now, false).await?;
        sqlx::query("INSERT INTO credential_broker_claim VALUES(?,?,?,?)")
            .bind(&owner)
            .bind(&key.id)
            .bind(m.request.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        if let BrokerRequest::ConnectorRead {
            intent,
            approval_id,
            ..
        } = req
        {
            sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms,approval_id) VALUES(?,?,1,'dispatch_intent',?,?)")
                .bind(&owner).bind(&intent.call_id).bind(int(now)?).bind(*approval_id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Recheck live authority after a claim. This is not a second claim or
    /// permission to replay; actual dispatch adapter must enforce one effect.
    pub async fn validate_broker_claim(
        &self,
        uid: u32,
        j: &BrokerJob,
        p: &BrokerPeer,
        req: &BrokerRequest<'_>,
        key: &BrokerGrantKey,
        now: u64,
    ) -> Result<()> {
        let c = physical_connector(self, uid, j, req, now).await?;
        let mut tx = self.pool.begin().await?;
        checked_grant(&mut tx, uid, j, p, req, c.as_ref(), key, now, true).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn revoke_broker_grant(
        &mut self,
        uid: u32,
        key: &BrokerGrantKey,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&evidence) {
            return Err(denied());
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let changed=sqlx::query("INSERT INTO credential_broker_revoke SELECT owner_id,grant_id,?1,?2 FROM credential_broker_grant WHERE owner_id=?3 AND grant_id=?4 AND grant_hash=?5")
            .bind(evidence.as_slice()).bind(int(now)?).bind(&owner).bind(&key.id).bind(key.digest.as_slice()).execute(&mut *tx).await?.rows_affected();
        if changed != 1 {
            return Err(denied());
        }
        tx.commit().await?;
        Ok(())
    }
    /// Host reconciles historical effect after explicit evidence. Revocation
    /// or expiry alone never clears a pending claim or releases a resource.
    pub async fn reconcile_broker_claim(
        &mut self,
        uid: u32,
        key: &BrokerGrantKey,
        resolution: &BrokerResolution,
        evidence: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !valid_hash(&evidence) {
            return Err(denied());
        }
        let (outcome, hash, bytes, tokens) = match resolution {
            BrokerResolution::Completed {
                result_hash,
                bytes,
                reported_tokens,
            } if valid_hash(result_hash) => (
                "completed",
                Some(result_hash.as_slice()),
                Some(int(*bytes)?),
                reported_tokens.map(int).transpose()?,
            ),
            BrokerResolution::Failed => ("failed", None, None, None),
            _ => return Err(denied()),
        };
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let row=sqlx::query("SELECT g.call_id FROM credential_broker_grant g JOIN credential_broker_claim c USING(owner_id,grant_id) WHERE g.owner_id=? AND g.grant_id=? AND g.grant_hash=?")
            .bind(&owner).bind(&key.id).bind(key.digest.as_slice()).fetch_optional(&mut *tx).await?.ok_or_else(denied)?;
        let call: Option<String> = row.try_get("call_id")?;
        sqlx::query("INSERT INTO credential_broker_end VALUES(?,?,?,?,?,?,?,?)")
            .bind(&owner)
            .bind(&key.id)
            .bind(outcome)
            .bind(hash)
            .bind(bytes)
            .bind(tokens)
            .bind(evidence.as_slice())
            .bind(int(now)?)
            .execute(&mut *tx)
            .await?;
        if let Some(call) = call {
            let state = if outcome == "completed" {
                "succeeded"
            } else {
                "failed"
            };
            sqlx::query("INSERT INTO tool_call_event(owner_id,call_id,seq,state,recorded_ms,evidence_hash) SELECT owner_id,call_id,max(seq)+1,?1,?2,?3 FROM tool_call_event WHERE owner_id=?4 AND call_id=?5 GROUP BY owner_id,call_id")
                .bind(state).bind(int(now)?).bind(evidence.as_slice()).bind(&owner).bind(&call).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(())
    }
    /// Owner-scoped redacted historical metadata; never returns vault alias,
    /// arguments, model payload, target URL, result body, or a credential.
    pub async fn broker_grant_status(
        &self,
        uid: u32,
        id: &str,
        now: u64,
    ) -> Result<BrokerGrantStatus> {
        if !valid_id(id) {
            return Err(denied());
        }
        let at = int(now)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let row=sqlx::query("SELECT g.*,c.recorded_ms AS claimed,x.recorded_ms AS revoked,e.recorded_ms AS ended,e.outcome,e.reported_tokens,EXISTS(SELECT 1 FROM credential_broker_live v WHERE v.owner_id=g.owner_id AND v.grant_id=g.grant_id AND v.active_ms<=?1) AS live FROM credential_broker_grant g LEFT JOIN credential_broker_claim c USING(owner_id,grant_id) LEFT JOIN credential_broker_revoke x USING(owner_id,grant_id) LEFT JOIN credential_broker_end e USING(owner_id,grant_id) WHERE g.owner_id=?2 AND g.grant_id=?3")
            .bind(at).bind(&owner).bind(id).fetch_optional(&mut *tx).await?.ok_or_else(denied)?;
        let issued = uint(row.try_get("issued_ms")?)?;
        let expires = uint(row.try_get("expires_ms")?)?;
        let claimed = row
            .try_get::<Option<i64>, _>("claimed")?
            .map(uint)
            .transpose()?;
        let revoked = row
            .try_get::<Option<i64>, _>("revoked")?
            .map(uint)
            .transpose()?;
        let ended = row
            .try_get::<Option<i64>, _>("ended")?
            .map(uint)
            .transpose()?;
        if issued > now
            || [claimed, revoked, ended]
                .into_iter()
                .flatten()
                .any(|v| v > now)
        {
            return Err(denied());
        }
        let state = match row.try_get::<Option<String>, _>("outcome")?.as_deref() {
            Some("completed") => BrokerGrantState::Completed,
            Some("failed") => BrokerGrantState::Failed,
            Some(_) => return Err(StoreError::Integrity),
            None if claimed.is_some() => BrokerGrantState::Unresolved,
            None if now < expires && row.try_get::<i64, _>("live")? == 1 => {
                BrokerGrantState::StructurallyAvailable
            }
            None => BrokerGrantState::Unavailable,
        };
        let job = BrokerJob {
            run: RunId::parse(&row.try_get::<String, _>("run_id")?)
                .map_err(|_| StoreError::Integrity)?,
            task: row.try_get("task_id")?,
            attempt: row.try_get("attempt_id")?,
            session: SessionId::parse(&row.try_get::<String, _>("session_id")?)
                .map_err(|_| StoreError::Integrity)?,
            project: ProjectId::parse(&row.try_get::<String, _>("project_id")?)
                .map_err(|_| StoreError::Integrity)?,
            parent_grants_hash: decode_hash(row.try_get("parent_grants_hash")?)?,
        };
        let out = BrokerGrantStatus {
            key: BrokerGrantKey {
                id: id.into(),
                digest: decode_hash(row.try_get("grant_hash")?)?,
            },
            state,
            job,
            node: NodeKey {
                id: row.try_get("node_id")?,
                epoch: uint(row.try_get("node_epoch")?)?,
            },
            issued_ms: issued,
            expires_ms: expires,
            claimed_ms: claimed,
            revoked_ms: revoked,
            max_result_bytes: uint(row.try_get("max_result_bytes")?)?,
            token_budget: uint(row.try_get("token_budget")?)?,
            reported_tokens: row
                .try_get::<Option<i64>, _>("reported_tokens")?
                .map(uint)
                .transpose()?,
        };
        tx.commit().await?;
        Ok(out)
    }
}
