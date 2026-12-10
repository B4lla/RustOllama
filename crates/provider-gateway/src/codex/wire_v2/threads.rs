//! Pinned thread/start + thread/resume, restricted read-only profile.
//! No history injection, path resume, custom provider or permission escalation.
//! A host must verify OS containment, identity, policy and stored history.
use super::{body, checked_id, Error, Host, NativeThreadRef, Operation};
use crate::{codex::ConnectionId, Billing, ThreadBinding};
use crate::lifecycle::{Digest, Lease};
use ai_domain::{EvidenceId, Support};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

/// Host-authenticated review, bound to an exact run and configuration.
/// Paths and wire ids are sensitive and intentionally not Debug.
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub lease: Lease,
    pub connection: ConnectionId,
    pub binding: ThreadBinding,
    pub release: Digest,
    pub native_identity: Digest,
    pub policy_revision: Digest,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub model: String,
    pub cwd: String,
    pub reasoning_effort: Option<String>,
    pub resume: Option<(NativeThreadRef, String)>,
    pub configuration_verified: bool,
    pub ordinary_subscription_verified: bool,
    pub history_verified: bool,
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Plan { review: Review }

impl Plan {
    pub(crate) fn new(review: Review, lease: &Lease, connection: &ConnectionId,
        binding: &ThreadBinding, native: Option<&NativeThreadRef>, release: Digest,
        identity: Digest, policy: Digest, now: u64,
    ) -> Result<Self, Error> {
        if &review.lease != lease || &review.connection != connection || &review.binding != binding
            || review.release != release || review.native_identity != identity || review.policy_revision != policy
            || [release, identity, policy].contains(&[0;32])
            || now >= review.expires_ms || review.expires_ms > lease.deadline_ms
            || !review.configuration_verified || !review.ordinary_subscription_verified
            || binding.binding().billing() != Billing::Subscription
            || binding.binding().selection().effort.is_some() != review.reasoning_effort.is_some() {
            return Err(Error::Correlation);
        }
        checked_id(&review.model)?;
        if let Some(effort) = &review.reasoning_effort { checked_id(effort)?; }
        if review.cwd.is_empty() || review.cwd.len() > 4096 || review.cwd.contains('\0')
            || !std::path::Path::new(&review.cwd).is_absolute() { return Err(Error::Decode); }
        match (&review.resume, native) {
            (None, None) => {},
            (Some((expected, raw)), Some(actual)) if expected == actual
                && review.history_verified && binding.binding().capabilities().resume == Support::Supported => {
                checked_id(raw)?;
            },
            _ => return Err(Error::Correlation),
        }
        Ok(Self { review })
    }
    pub(crate) fn operation(&self) -> Operation {
        if self.review.resume.is_some() { Operation::ResumeThread } else { Operation::StartThread }
    }
    pub(crate) fn params(&self) -> Result<Map<String, Value>, Error> {
        let r = &self.review;
        let base = Configuration { model: &r.model, model_provider: "openai", cwd: &r.cwd,
            approval_policy: "never", approvals_reviewer: "user", sandbox: "read-only" };
        let v = if let Some((_, raw)) = &r.resume {
            serde_json::to_value(Resume { config: base, thread_id: raw, exclude_turns: true })
        } else {
            serde_json::to_value(Start { config: base, ephemeral: false })
        }.map_err(|_| Error::Decode)?;
        match v { Value::Object(m) => Ok(m), _ => Err(Error::Decode) }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Configuration<'a> {
    model: &'a str, model_provider: &'static str, cwd: &'a str,
    approval_policy: &'static str, approvals_reviewer: &'static str, sandbox: &'static str,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Start<'a> { #[serde(flatten)] config: Configuration<'a>, ephemeral: bool }
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Resume<'a> { #[serde(flatten)] config: Configuration<'a>, thread_id: &'a str, exclude_turns: bool }

#[derive(Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ThreadStatus { Idle, NotLoaded, SystemError, Active }
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String, model: Option<String>, model_provider: String,
    reasoning_effort: Option<String>, cwd: String, ephemeral: bool,
    status: ThreadStatus, turns: Vec<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Sandbox {
    #[serde(rename_all = "camelCase")]
    ReadOnly { network_access: bool },
    WorkspaceWrite, DangerFullAccess, ExternalSandbox,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    thread: Thread, model: String, model_provider: String, cwd: String,
    service_tier: Option<String>, approval_policy: String, approvals_reviewer: String,
    sandbox: Sandbox, reasoning_effort: Option<String>,
    #[serde(default)] items_revision: Option<String>,
}
/// Only borrowed identity/config metadata; no history, path on disk or
/// thread content. The host checks ownership and effective policy outside JSON.
pub struct View<'a> {
    pub wire_id: &'a str,
    pub model: &'a str,
    pub cwd: &'a str,
    pub reasoning_effort: Option<&'a str>,
    pub resumed: bool,
}

/// Private provenance cannot be fabricated by constructing a Decoded value.
/// Raw thread ID never appears in Debug. Not a durable credential or grant.
#[derive(Clone, PartialEq, Eq)]
pub struct Verified { plan: Plan, native: NativeThreadRef, raw: String, evidence: EvidenceId, items_revision: Option<String> }
impl std::fmt::Debug for Verified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("VerifiedThread(redacted)") }
}
impl Verified {
    pub fn native(&self) -> &NativeThreadRef { &self.native }
    pub fn evidence(&self) -> &EvidenceId { &self.evidence }
    pub(crate) fn wire_id(&self) -> &str { &self.raw }
    pub(crate) fn resumed(&self) -> bool { self.plan.review.resume.is_some() }
    pub(crate) fn items_revision(&self) -> Option<&str> { self.items_revision.as_deref() }
    pub(crate) fn matches(&self, plan: &Plan, now: u64) -> bool {
        &self.plan == plan && now < plan.review.expires_ms
    }
    pub(crate) fn current(&self, lease: &Lease, connection: &ConnectionId, binding: &ThreadBinding,
        native: Option<&NativeThreadRef>, policy: Digest, now: u64) -> bool {
        let r = &self.plan.review;
        &r.lease == lease && &r.connection == connection && &r.binding == binding
            && native == Some(&self.native) && r.policy_revision == policy && now < r.expires_ms
    }
}
fn check_response<'a>(plan: &Plan, v: &'a Response) -> Result<View<'a>, Error> {
    let r = &plan.review;
    let thread = &v.thread;
    checked_id(&thread.id)?;
    if v.model != r.model || thread.model.as_deref() != Some(r.model.as_str())
        || v.model_provider != "openai" || thread.model_provider != "openai"
        || v.cwd != r.cwd || thread.cwd != r.cwd || v.reasoning_effort != r.reasoning_effort
        || thread.reasoning_effort != r.reasoning_effort
        || v.service_tier.as_deref().is_some_and(|tier| tier != "default")
        || v.approval_policy != "never" || v.approvals_reviewer != "user"
        || !matches!(&v.sandbox, Sandbox::ReadOnly { network_access: false })
        || thread.ephemeral || thread.status != ThreadStatus::Idle || !thread.turns.is_empty() {
        return Err(Error::Unsupported);
    }
    if r.resume.as_ref().is_some_and(|(_, raw)| raw != &thread.id) {
        return Err(Error::Correlation);
    }
    Ok(View { wire_id: &thread.id, model: &v.model, cwd: &v.cwd,
        reasoning_effort: v.reasoning_effort.as_deref(), resumed: r.resume.is_some() })
}
pub(crate) fn decode(plan: &Plan, line: &str, now: u64, host: &mut impl Host) -> Result<Verified, Error> {
    if now >= plan.review.expires_ms { return Err(Error::Correlation); }
    let v: Response = body(line, false)?;
    let view = check_response(plan, &v)?;
    let evidence = host.verify_thread(&plan.review, view)?;
    if evidence == plan.review.evidence { return Err(Error::Correlation); }
    let native = host.thread(&v.thread.id)?;
    if plan.review.resume.as_ref().is_some_and(|(expected, _)| expected != &native) {
        return Err(Error::Correlation);
    }
    if let Some(revision) = &v.items_revision { super::history::opaque(revision)?; }
    Ok(Verified { plan: plan.clone(), native, raw: v.thread.id, evidence, items_revision: v.items_revision })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, AccountKey, AccountSnapshot, AccountState, Binding, Capabilities, Mode,
        ModelId, Negotiated, NegotiationId, ProviderId, Scope, Selection, ThreadId, ThreadOrigin};
    use crate::lifecycle::WorkerId;
    use ai_domain::{ConversationId, OwnerId, RunId, Version, WorkspaceId};

    fn plan(resume: bool) -> Plan {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope { owner: owner.clone(), workspace: WorkspaceId::parse("ws").unwrap(),
            project: None, conversation: ConversationId::parse("chat").unwrap() };
        let account = AccountKey { owner, provider: ProviderId::parse("codex").unwrap(), account: AccountId::parse("account").unwrap() };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot { key: account.clone(), scope: scope.clone(), state: AccountState::Active,
            billing: Billing::Subscription, valid_until_ms: 1000 };
        let n = Negotiated { account: account.clone(), model: model.clone(), revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1, valid_until_ms: 1000,
            capabilities: Capabilities { agent: Support::Supported, resume: Support::Supported, ..Capabilities::default() }, efforts: vec![] };
        let b = Binding::admit(Selection { scope, account, model, mode: Mode::NativeAgent, effort: None }, &a, &n, 0).unwrap();
        let binding = ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let lease = Lease { worker: WorkerId { epoch: [1;32], id: 1 }, run: RunId::parse("run").unwrap(), deadline_ms: 100 };
        let connection = ConnectionId::parse("connection").unwrap();
        let native = resume.then(|| NativeThreadRef::parse("mapped").unwrap());
        let review = Review { lease: lease.clone(), connection: connection.clone(), binding: binding.clone(),
            release: [2;32], native_identity: [3;32], policy_revision: [4;32],
            evidence: EvidenceId::parse("review").unwrap(), expires_ms: 90, model: "model".into(),
            cwd: if cfg!(windows) { "C:\\workspace".into() } else { "/workspace".into() },
            reasoning_effort: None, resume: native.clone().map(|n| (n, "wire".into())),
            configuration_verified: true, ordinary_subscription_verified: true, history_verified: resume };
        Plan::new(review, &lease, &connection, &binding, native.as_ref(), [2;32], [3;32], [4;32], 1).unwrap()
    }
    fn response(p: &Plan) -> Value {
        serde_json::json!({"id":4,"result":{"thread":{"id":"wire","model":"model","modelProvider":"openai",
            "cwd":p.review.cwd,"reasoningEffort":null,"ephemeral":false,"status":{"type":"idle"},"turns":[]},
            "model":"model","modelProvider":"openai","cwd":p.review.cwd,"serviceTier":null,
            "approvalPolicy":"never","approvalsReviewer":"user","sandbox":{"type":"readOnly","networkAccess":false},
            "reasoningEffort":null}})
    }
    fn valid(p: &Plan, v: &Value) -> bool {
        let line = serde_json::to_string(v).unwrap();
        let decoded: Response = body(&line, false).unwrap();
        check_response(p, &decoded).is_ok()
    }
    #[test]
    fn start_and_resume_only_encode_reviewed_configuration() {
        let p = plan(false); let v = p.params().unwrap();
        assert_eq!(p.operation(), Operation::StartThread);
        assert_eq!(v["sandbox"], "read-only"); assert_eq!(v["approvalPolicy"], "never");
        assert_eq!(v["approvalsReviewer"], "user"); assert_eq!(v["ephemeral"], false);
        assert!(!v.contains_key("serviceTier")); assert!(!v.contains_key("config"));
        let p = plan(true); let v = p.params().unwrap();
        assert_eq!(p.operation(), Operation::ResumeThread);
        assert_eq!(v["threadId"], "wire"); assert_eq!(v["excludeTurns"], true);
        assert!(!v.contains_key("history")); assert!(!v.contains_key("path"));
    }
    #[test]
    fn live_response_must_match_model_workspace_and_policy() {
        let p = plan(false); let v = response(&p);
        assert!(valid(&p, &v));
        for (key, changed) in [("model", Value::from("other")), ("modelProvider", Value::from("other")),
            ("approvalPolicy", Value::from("on-request")), ("approvalsReviewer", Value::from("auto_review")),
            ("serviceTier", Value::from("fast")), ("cwd", Value::from("/other"))] {
            let mut other = v.clone(); other["result"][key] = changed; assert!(!valid(&p, &other));
        }
        let mut other = v.clone(); other["result"]["sandbox"]["networkAccess"] = Value::Bool(true);
        assert!(!valid(&p, &other));
    }
    #[test]
    fn resumed_thread_cannot_rejoin_active_or_foreign_session() {
        let p = plan(true); let v = response(&p); assert!(valid(&p, &v));
        let mut other = v.clone(); other["result"]["thread"]["id"] = Value::from("foreign");
        assert!(!valid(&p, &other));
        let mut other = v.clone(); other["result"]["thread"]["status"]["type"] = Value::from("active");
        assert!(!valid(&p, &other));
        let mut other = v.clone(); other["result"]["thread"]["turns"] = serde_json::json!([{}]);
        assert!(!valid(&p, &other));
    }
    #[test]
    fn plan_is_exactly_bound_and_expires() {
        let p = plan(false); let r = p.review.clone();
        let args = |r: Review, now| Plan::new(r, &p.review.lease, &p.review.connection,
            &p.review.binding, None, [2;32], [3;32], [4;32], now);
        assert!(args(r.clone(), 90).is_err());
        let mut changed = r.clone(); changed.lease.deadline_ms += 1; assert!(args(changed, 1).is_err());
        let mut changed = r.clone(); changed.configuration_verified = false; assert!(args(changed, 1).is_err());
        let mut changed = r; changed.native_identity = [8;32]; assert!(args(changed, 1).is_err());
    }
}
