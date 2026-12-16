//! Conservative persistent policy evaluation and review preflight.
//! Trusted in-process host only; neither readiness nor declared approval is
//! a dispatch grant. No credentials, adapter execution or IPC capability.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::tool_intent_metadata::{exact_intent, validate_intent};
use crate::{
    DeclaredDecision, Instance, PolicyDecision, PreferenceScope, Result, StoreError, ToolAction,
    ToolDecision, ToolIntent, ToolPolicyRule,
};
use ai_domain::SessionId;
use ai_tool_broker::{Decision, restrict};
use sha2::{Digest, Sha256};
use sqlx::{Sqlite, Transaction};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PolicyLayer {
    pub scope_kind: i64,
    pub scope_id: String,
    pub revision: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectivePolicy {
    pub decision: PolicyDecision,
    pub hash: [u8; 32],
    pub layers: Vec<PolicyLayer>,
    pub workspace_revision: Option<[u8; 32]>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReviewReadiness {
    Denied,
    AwaitingDecision,
    DeclaredApproval,
    Expired,
    Terminal,
    Stale,
}
fn feed(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn broker(d: PolicyDecision) -> Decision {
    match d {
        PolicyDecision::Deny => Decision::Deny,
        PolicyDecision::Ask => Decision::Ask,
        PolicyDecision::Allow => Decision::Allow,
    }
}
fn decision(d: Decision) -> PolicyDecision {
    match d {
        Decision::Deny => PolicyDecision::Deny,
        Decision::Ask => PolicyDecision::Ask,
        Decision::Allow => PolicyDecision::Allow,
    }
}
/// Domain-separated hash, stable ordering by unique rule ID. Identity and
/// revision are bound; old host-supplied arbitrary hashes fail closed.
fn policy_hash(
    owner: &str,
    kind: i64,
    id: &str,
    revision: u64,
    rules: &[ToolPolicyRule],
) -> Result<[u8; 32]> {
    if revision == 0
        || rules.len() > 128
        || rules
            .iter()
            .any(|r| !valid_id(&r.id) || r.target_hash.as_ref().is_some_and(|h| !valid_hash(h)))
        || rules.iter().map(|r| &r.id).collect::<BTreeSet<_>>().len() != rules.len()
    {
        return Err(StoreError::AuthorityTransition);
    }
    let mut sorted = rules.iter().collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.id.cmp(&b.id));
    let mut h = Sha256::new();
    feed(&mut h, b"rust-ai/tool-policy/v1");
    feed(&mut h, owner.as_bytes());
    feed(&mut h, &kind.to_le_bytes());
    feed(&mut h, id.as_bytes());
    feed(&mut h, &revision.to_le_bytes());
    feed(&mut h, &(sorted.len() as u64).to_le_bytes());
    for r in sorted {
        feed(&mut h, r.id.as_bytes());
        feed(&mut h, r.action.as_str().as_bytes());
        feed(&mut h, r.decision.as_str().as_bytes());
        match r.target_hash {
            Some(v) => {
                feed(&mut h, &[1]);
                feed(&mut h, &v);
            }
            None => feed(&mut h, &[0]),
        }
    }
    Ok(h.finalize().into())
}
pub(super) async fn evaluate_on(
    tx: &mut Transaction<'_, Sqlite>,
    uid: u32,
    session: &SessionId,
    action: ToolAction,
    target: [u8; 32],
    now: u64,
) -> Result<EffectivePolicy> {
    if !valid_hash(&target) {
        return Err(StoreError::AuthorityTransition);
    }
    let at = int(now)?;
    let scope = PreferenceScope::Session(session.clone());
    let owner = owner(tx, uid, &scope).await?;
    let (workspace,project):(Option<String>,Option<String>)=sqlx::query_as("SELECT workspace_id,project_id FROM owner_preference_scope WHERE owner_id=? AND kind=3 AND id=? AND live=1")
        .bind(&owner).bind(session.as_str()).fetch_one(&mut **tx).await?;
    if workspace.is_some() != project.is_some() {
        return Err(StoreError::Integrity);
    }
    let snapshot = if workspace.is_some() {
        Some(
            current_workspace_snapshot_on(tx, &owner, &scope)
                .await?
                .ok_or(StoreError::AuthorityTransition)?,
        )
    } else {
        None
    };
    let workspace_revision = snapshot.as_ref().map(|s| s.manifest_hash);
    let mut scopes = vec![(0_i64, "global".to_owned())];
    if let Some(w) = workspace {
        scopes.push((1, w));
    }
    if let Some(p) = project {
        scopes.push((2, p));
    }
    scopes.push((3, session.as_str().to_owned()));
    let mut layers = Vec::new();
    let mut restriction = Decision::Allow;
    let mut selected = None;
    let mut h = Sha256::new();
    feed(&mut h, b"rust-ai/effective-policy/v2");
    feed(&mut h, owner.as_bytes());
    feed(&mut h, session.as_str().as_bytes());
    for (kind, id) in scopes {
        let live:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM owner_preference_scope WHERE owner_id=? AND kind=? AND id=? AND live=1)").bind(&owner).bind(kind).bind(&id).fetch_one(&mut **tx).await?;
        if live != 1 {
            return Err(StoreError::InvalidScope);
        }
        feed(&mut h, &kind.to_le_bytes());
        feed(&mut h, id.as_bytes());
        let row:Option<(i64,Vec<u8>,i64,Option<i64>)>=sqlx::query_as("SELECT p.revision_no,p.policy_hash,p.created_ms,s.sealed_ms FROM tool_policy_revision p LEFT JOIN tool_policy_seal s USING(owner_id,scope_kind,scope_id,revision_no) WHERE p.owner_id=? AND p.scope_kind=? AND p.scope_id=? ORDER BY p.revision_no DESC LIMIT 1")
            .bind(&owner).bind(kind).bind(&id).fetch_optional(&mut **tx).await?;
        let Some((rev, hash, created, sealed)) = row else {
            feed(&mut h, &[0]);
            layers.push(PolicyLayer {
                scope_kind: kind,
                scope_id: id,
                revision: None,
            });
            continue;
        };
        let sealed = sealed.ok_or(StoreError::AuthorityTransition)?;
        if rev <= 0 || created < 0 || sealed < created || sealed > at {
            return Err(StoreError::AuthorityTransition);
        }
        let rows:Vec<(String,String,String,Option<Vec<u8>>)>=sqlx::query_as("SELECT rule_id,action,decision,target_hash FROM tool_policy_rule WHERE owner_id=? AND scope_kind=? AND scope_id=? AND revision_no=? ORDER BY rule_id LIMIT 129")
            .bind(&owner).bind(kind).bind(&id).bind(rev).fetch_all(&mut **tx).await?;
        let mut rules = Vec::new();
        for (rid, a, d, t) in rows {
            rules.push(ToolPolicyRule {
                id: rid,
                action: ToolAction::parse(&a)?,
                decision: PolicyDecision::parse(&d)?,
                target_hash: t.map(decode_hash).transpose()?,
            });
        }
        let rev = uint(rev)?;
        let digest = policy_hash(&owner, kind, &id, rev, &rules)?;
        if decode_hash(hash)? != digest {
            return Err(StoreError::AuthorityTransition);
        }
        feed(&mut h, &[1]);
        feed(&mut h, &rev.to_le_bytes());
        feed(&mut h, &digest);
        let mut matched = None;
        for r in rules {
            if r.action == action && r.target_hash.map_or(true, |v| v == target) {
                let d = broker(r.decision);
                matched = Some(matched.map_or(d, |prior| restrict(prior, d)));
            }
        }
        if kind == 3 {
            selected = matched;
        } else if let Some(d) = matched {
            restriction = restrict(restriction, d);
        }
        layers.push(PolicyLayer {
            scope_kind: kind,
            scope_id: id,
            revision: Some(rev),
        });
    }
    // A broad ancestor allow never grants a session permission. Session must
    // have explicit matching rule; every matching ancestor restricts it.
    let mut effective = restrict(selected.unwrap_or(Decision::Deny), restriction);
    // Sensitive actions always require individual review even under allow.
    if action != ToolAction::Read {
        effective = restrict(effective, Decision::Ask);
    }
    feed(&mut h, action.as_str().as_bytes());
    feed(&mut h, &target);
    match snapshot {
        Some(s) => {
            feed(&mut h, &[1]);
            feed(&mut h, s.workspace_id.as_bytes());
            feed(&mut h, s.head.id.as_bytes());
            feed(&mut h, &s.head.epoch.to_le_bytes());
            feed(&mut h, &s.head.sequence.to_le_bytes());
            feed(&mut h, &s.manifest_hash);
        }
        None => feed(&mut h, &[0]),
    }
    Ok(EffectivePolicy {
        decision: decision(effective),
        hash: h.finalize().into(),
        layers,
        workspace_revision,
    })
}
impl Instance {
    /// Canonical writer for effective policy; raw metadata writer remains
    /// available for fixtures but unverifiable hashes are not accepted here.
    pub async fn record_effective_tool_policy(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        rules: &[ToolPolicyRule],
        now: u64,
    ) -> Result<u64> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        tx.commit().await?;
        let (kind, id) = scope.parts();
        let revision = expected.checked_add(1).ok_or(StoreError::IntegerRange)?;
        let hash = policy_hash(&owner, kind, id, revision, rules)?;
        self.record_tool_policy(uid, scope, expected, hash, rules, now)
            .await
    }
    pub async fn evaluate_tool_policy(
        &self,
        uid: u32,
        session: &SessionId,
        action: ToolAction,
        target: [u8; 32],
        now: u64,
    ) -> Result<EffectivePolicy> {
        let mut tx = self.pool.begin().await?;
        let result = evaluate_on(&mut tx, uid, session, action, target, now).await?;
        tx.commit().await?;
        Ok(result)
    }
    /// Only local review path for now. Connector identity needs an exact
    /// catalog/account/exposure binding beyond the legacy account_epoch field.
    /// No allow bypass of the durable per-call review requirement.
    pub async fn record_evaluated_tool_intent(&mut self, uid: u32, d: &ToolIntent) -> Result<bool> {
        validate_intent(d)?;
        if d.account_epoch.is_some() {
            return Err(StoreError::AuthorityTransition);
        }
        let p = self
            .evaluate_tool_policy(uid, &d.session, d.action, d.target_hash, d.created_ms)
            .await?;
        if p.decision == PolicyDecision::Deny
            || p.hash != d.policy_hash
            || p.workspace_revision != d.workspace_revision
        {
            return Err(StoreError::AuthorityTransition);
        }
        self.record_tool_intent(uid, d).await
    }
    /// Re-evaluate current policy and the exact reviewed tuple. Approval is
    /// a host-declared decision, not an authenticated user or execution grant.
    pub async fn record_evaluated_tool_decision(
        &mut self,
        uid: u32,
        d: &ToolIntent,
        review: &ToolDecision,
    ) -> Result<()> {
        if review.decision == DeclaredDecision::Approved {
            if self.tool_review_readiness(uid, d, review.issued_ms).await?
                != ReviewReadiness::AwaitingDecision
            {
                return Err(StoreError::AuthorityTransition);
            }
        }
        self.record_tool_decision(uid, d, review).await
    }
    /// Read-only preflight, no dispatch token or state transition. All checks
    /// use one transaction. Terminal run or journal never becomes runnable.
    pub async fn tool_review_readiness(
        &self,
        uid: u32,
        d: &ToolIntent,
        now: u64,
    ) -> Result<ReviewReadiness> {
        validate_intent(d)?;
        let at = int(now)?;
        let mut tx = self.pool.begin().await?;
        let scope = PreferenceScope::Session(d.session.clone());
        let owner = owner(&mut tx, uid, &scope).await?;
        if !exact_intent(&mut tx, &owner, d).await? {
            return Err(StoreError::AuthorityTransition);
        }
        let row:(String,String,i64,Option<String>,Option<i64>,Option<i64>)=sqlx::query_as("SELECT s.state,r.state,r.last_ms,a.decision,a.issued_ms,a.expires_ms FROM tool_call_intent i JOIN tool_call_status s USING(owner_id,call_id) JOIN run r ON r.owner_id=i.owner_id AND r.run_id=i.run_id LEFT JOIN tool_approval a USING(owner_id,call_id) WHERE i.owner_id=? AND i.call_id=?")
            .bind(&owner).bind(&d.call_id).fetch_one(&mut *tx).await?;
        let (state, run, last, approval, issued, expires) = row;
        let result = if state != "pending"
            || matches!(
                run.as_str(),
                "completed" | "failed" | "cancelled" | "interrupted"
            ) {
            ReviewReadiness::Terminal
        } else if at < last || now < d.created_ms || issued.is_some_and(|t| t > at) {
            return Err(StoreError::AuthorityTransition);
        } else if now >= d.deadline_ms || expires.is_some_and(|t| t <= at) {
            ReviewReadiness::Expired
        } else if d.account_epoch.is_some() {
            ReviewReadiness::Stale
        } else {
            let p = evaluate_on(&mut tx, uid, &d.session, d.action, d.target_hash, now).await?;
            if p.decision == PolicyDecision::Deny {
                ReviewReadiness::Denied
            } else if p.hash != d.policy_hash || p.workspace_revision != d.workspace_revision {
                ReviewReadiness::Stale
            } else {
                match (approval.as_deref(), issued, expires) {
                    (None, None, None) => ReviewReadiness::AwaitingDecision,
                    (Some("approved"), Some(i), Some(e)) if i <= at && at < e => {
                        ReviewReadiness::DeclaredApproval
                    }
                    _ => return Err(StoreError::Integrity),
                }
            }
        };
        tx.commit().await?;
        Ok(result)
    }
}
