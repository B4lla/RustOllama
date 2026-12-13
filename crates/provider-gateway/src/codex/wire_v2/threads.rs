//! Pinned thread/start + thread/resume: read-only default; opt-in workspace-write lab.
//! No history injection, path resume, custom provider or permission escalation.
//! A host must verify OS containment, identity, policy and stored history.
use super::{Error, Host, NativeThreadRef, Operation, body, checked_id};
use crate::lifecycle::{Digest, Lease};
use crate::{Billing, ThreadBinding, codex::ConnectionId};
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
/// Independent, explicit write review for this exact thread/lease. The
/// host must authenticate the operator, canonicalize the root, and actually
/// enforce filesystem/process/network containment outside provider policy.
/// Never infer these facts from a successful thread/start response.
#[derive(Clone, PartialEq, Eq)]
pub struct WriteReview {
    pub thread_review: EvidenceId,
    pub lease: Lease,
    pub connection: ConnectionId,
    pub policy_revision: Digest,
    pub root: String,
    /// Expected legacy writableRoots in the reply (cwd is implicitly writable).
    pub expected_extra_roots: Vec<String>,
    pub containment_revision: Digest,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub confirmed: bool,
    pub containment_verified: bool,
}
impl WriteReview {
    fn check(&self, review: &Review, now: u64) -> Result<(), Error> {
        if self.thread_review != review.evidence
            || self.evidence == review.evidence
            || self.lease != review.lease
            || self.connection != review.connection
            || self.policy_revision != review.policy_revision
            || self.root != review.cwd
            || self.containment_revision == [0; 32]
            || !self.confirmed
            || !self.containment_verified
            || now >= self.expires_ms
            || self.expires_ms > review.expires_ms
            || review.binding.binding().capabilities().permissions != Support::Supported
            || self.expected_extra_roots.len() > 1
            || self
                .expected_extra_roots
                .iter()
                .any(|root| root != &self.root)
        {
            return Err(Error::Unsupported);
        }
        let root = std::path::Path::new(&self.root);
        // Reject filesystem roots and lexical traversal. Canonical filesystem
        // identity, symlinks/reparse points and aliases remain host duties.
        if !root.is_absolute()
            || root.parent().is_none()
            || root.components().any(|c| {
                matches!(
                    c,
                    std::path::Component::ParentDir | std::path::Component::CurDir
                )
            })
        {
            return Err(Error::Unsupported);
        }
        Ok(())
    }
}
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Plan {
    review: Review,
    write: Option<WriteReview>,
    auto: Option<super::auto_compact::Review>,
}

impl Plan {
    pub(crate) fn new(
        review: Review,
        lease: &Lease,
        connection: &ConnectionId,
        binding: &ThreadBinding,
        native: Option<&NativeThreadRef>,
        release: Digest,
        identity: Digest,
        policy: Digest,
        now: u64,
    ) -> Result<Self, Error> {
        if &review.lease != lease
            || &review.connection != connection
            || &review.binding != binding
            || review.release != release
            || review.native_identity != identity
            || review.policy_revision != policy
            || [release, identity, policy].contains(&[0; 32])
            || now >= review.expires_ms
            || review.expires_ms > lease.deadline_ms
            || !review.configuration_verified
            || !review.ordinary_subscription_verified
            || binding.binding().billing() != Billing::Subscription
            || binding.binding().selection().effort.is_some() != review.reasoning_effort.is_some()
        {
            return Err(Error::Correlation);
        }
        checked_id(&review.model)?;
        if let Some(effort) = &review.reasoning_effort {
            checked_id(effort)?;
        }
        if review.cwd.is_empty()
            || review.cwd.len() > 4096
            || review.cwd.contains('\0')
            || !std::path::Path::new(&review.cwd).is_absolute()
        {
            return Err(Error::Decode);
        }
        match (&review.resume, native) {
            (None, None) => {}
            (Some((expected, raw)), Some(actual))
                if expected == actual
                    && review.history_verified
                    && binding.binding().capabilities().resume == Support::Supported =>
            {
                checked_id(raw)?;
            }
            _ => return Err(Error::Correlation),
        }
        Ok(Self {
            review,
            write: None,
            auto: None,
        })
    }
    pub(crate) fn with_write(mut self, review: WriteReview, now: u64) -> Result<Self, Error> {
        review.check(&self.review, now)?;
        // Do not silently upgrade an existing read-only native history.
        // Explicit new thread only until stored profile provenance exists.
        if self.review.resume.is_some() {
            return Err(Error::Unsupported);
        }
        self.write = Some(review);
        Ok(self)
    }
    pub(crate) fn with_auto(
        mut self,
        review: super::auto_compact::Review,
        now: u64,
    ) -> Result<Self, Error> {
        review.check(&self.review, now)?;
        self.auto = Some(review);
        Ok(self)
    }
    pub(crate) fn current(&self, now: u64) -> bool {
        now < self.review.expires_ms
            && self.write.as_ref().is_none_or(|w| now < w.expires_ms)
            && self.auto.as_ref().is_none_or(|a| now < a.expires_ms)
    }
    pub(crate) fn operation(&self) -> Operation {
        if self.review.resume.is_some() {
            Operation::ResumeThread
        } else {
            Operation::StartThread
        }
    }
    pub(crate) fn params(&self) -> Result<Map<String, Value>, Error> {
        let r = &self.review;
        let write = self.write.is_some();
        let threshold = self
            .auto
            .as_ref()
            .map(|r| r.expected().map(|e| e.threshold))
            .transpose()?;
        let config = (write || threshold.is_some()).then_some(ThreadConfig {
            sandbox_workspace_write: self.write.as_ref().map(|_| WorkspaceConfig {
                writable_roots: [],
                network_access: false,
                exclude_slash_tmp: true,
                exclude_tmpdir_env_var: true,
            }),
            model_auto_compact_token_limit: threshold,
            model_auto_compact_token_limit_scope: threshold.map(|_| "total"),
        });
        let base = Configuration {
            model: &r.model,
            model_provider: "openai",
            cwd: &r.cwd,
            approval_policy: if write { "on-request" } else { "never" },
            approvals_reviewer: "user",
            sandbox: if write {
                "workspace-write"
            } else {
                "read-only"
            },
            config,
        };
        let v = if let Some((_, raw)) = &r.resume {
            serde_json::to_value(Resume {
                config: base,
                thread_id: raw,
                exclude_turns: true,
            })
        } else {
            serde_json::to_value(Start {
                config: base,
                ephemeral: false,
            })
        }
        .map_err(|_| Error::Decode)?;
        match v {
            Value::Object(m) => Ok(m),
            _ => Err(Error::Decode),
        }
    }
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Configuration<'a> {
    model: &'a str,
    model_provider: &'static str,
    cwd: &'a str,
    approval_policy: &'static str,
    approvals_reviewer: &'static str,
    sandbox: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    config: Option<ThreadConfig>,
}
#[derive(Serialize)]
struct ThreadConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    sandbox_workspace_write: Option<WorkspaceConfig>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_auto_compact_token_limit: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    model_auto_compact_token_limit_scope: Option<&'static str>,
}
#[derive(Serialize)]
struct WorkspaceConfig {
    writable_roots: [(); 0],
    network_access: bool,
    exclude_slash_tmp: bool,
    exclude_tmpdir_env_var: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Start<'a> {
    #[serde(flatten)]
    config: Configuration<'a>,
    ephemeral: bool,
}
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Resume<'a> {
    #[serde(flatten)]
    config: Configuration<'a>,
    thread_id: &'a str,
    exclude_turns: bool,
}

#[derive(Deserialize, PartialEq, Eq)]
#[serde(tag = "type", rename_all = "camelCase")]
enum ThreadStatus {
    Idle,
    NotLoaded,
    SystemError,
    Active,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Thread {
    id: String,
    model: Option<String>,
    model_provider: String,
    reasoning_effort: Option<String>,
    cwd: String,
    ephemeral: bool,
    status: ThreadStatus,
    turns: Vec<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Sandbox {
    #[serde(rename_all = "camelCase")]
    ReadOnly {
        network_access: bool,
    },
    #[serde(rename_all = "camelCase")]
    WorkspaceWrite {
        writable_roots: Vec<String>,
        network_access: bool,
        exclude_slash_tmp: bool,
        exclude_tmpdir_env_var: bool,
    },
    DangerFullAccess,
    ExternalSandbox,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    thread: Thread,
    model: String,
    model_provider: String,
    cwd: String,
    service_tier: Option<String>,
    approval_policy: String,
    approvals_reviewer: String,
    sandbox: Sandbox,
    reasoning_effort: Option<String>,
    #[serde(default)]
    items_revision: Option<String>,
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
/// The provider-reported legacy sandbox is not physical containment proof.
pub struct WriteView<'a> {
    pub wire_id: &'a str,
    pub cwd: &'a str,
    pub writable_roots: &'a [String],
    pub containment_revision: Digest,
}

/// Private provenance cannot be fabricated by constructing a Decoded value.
/// Raw thread ID never appears in Debug. Not a durable credential or grant.
#[derive(Clone, PartialEq, Eq)]
pub struct Verified {
    plan: Plan,
    native: NativeThreadRef,
    raw: String,
    evidence: EvidenceId,
    items_revision: Option<String>,
    auto: Option<super::auto_compact::Profile>,
}
impl std::fmt::Debug for Verified {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("VerifiedThread(redacted)")
    }
}
impl Verified {
    pub fn native(&self) -> &NativeThreadRef {
        &self.native
    }
    pub fn evidence(&self) -> &EvidenceId {
        &self.evidence
    }
    pub(crate) fn wire_id(&self) -> &str {
        &self.raw
    }
    pub(crate) fn resumed(&self) -> bool {
        self.plan.review.resume.is_some()
    }
    pub(crate) fn items_revision(&self) -> Option<&str> {
        self.items_revision.as_deref()
    }
    pub(crate) fn matches(&self, plan: &Plan, now: u64) -> bool {
        &self.plan == plan && plan.current(now)
    }
    pub(crate) fn write_current(&self, now: u64) -> bool {
        self.plan.write.as_ref().is_some_and(|w| now < w.expires_ms)
    }
    pub fn write_review(&self) -> Option<&WriteReview> {
        self.plan.write.as_ref()
    }
    pub fn auto_compaction(&self) -> Option<&super::auto_compact::Profile> {
        self.auto.as_ref()
    }
    pub(crate) fn revalidate_auto(&self, now: u64, host: &mut impl Host) -> Result<(), Error> {
        if let Some(profile) = &self.auto {
            profile.revalidate(&self.native, &self.raw, &self.evidence, now, host)?;
        }
        Ok(())
    }
    pub(crate) fn current(
        &self,
        lease: &Lease,
        connection: &ConnectionId,
        binding: &ThreadBinding,
        native: Option<&NativeThreadRef>,
        policy: Digest,
        now: u64,
    ) -> bool {
        let r = &self.plan.review;
        &r.lease == lease
            && &r.connection == connection
            && &r.binding == binding
            && native == Some(&self.native)
            && r.policy_revision == policy
            && self.plan.current(now)
    }
}
fn check_response<'a>(plan: &Plan, v: &'a Response) -> Result<View<'a>, Error> {
    let r = &plan.review;
    let thread = &v.thread;
    checked_id(&thread.id)?;
    if v.model != r.model
        || thread.model.as_deref() != Some(r.model.as_str())
        || v.model_provider != "openai"
        || thread.model_provider != "openai"
        || v.cwd != r.cwd
        || thread.cwd != r.cwd
        || v.reasoning_effort != r.reasoning_effort
        || thread.reasoning_effort != r.reasoning_effort
        || v.service_tier
            .as_deref()
            .is_some_and(|tier| tier != "default")
        || v.approvals_reviewer != "user"
        || !sandbox_matches(plan, v)
        || thread.ephemeral
        || thread.status != ThreadStatus::Idle
        || !thread.turns.is_empty()
    {
        return Err(Error::Unsupported);
    }
    if r.resume.as_ref().is_some_and(|(_, raw)| raw != &thread.id) {
        return Err(Error::Correlation);
    }
    Ok(View {
        wire_id: &thread.id,
        model: &v.model,
        cwd: &v.cwd,
        reasoning_effort: v.reasoning_effort.as_deref(),
        resumed: r.resume.is_some(),
    })
}
fn sandbox_matches(plan: &Plan, v: &Response) -> bool {
    match (&plan.write, &v.sandbox) {
        (
            None,
            Sandbox::ReadOnly {
                network_access: false,
            },
        ) => v.approval_policy == "never",
        (
            Some(review),
            Sandbox::WorkspaceWrite {
                writable_roots,
                network_access: false,
                exclude_slash_tmp: true,
                exclude_tmpdir_env_var: true,
            },
        ) => v.approval_policy == "on-request" && writable_roots == &review.expected_extra_roots,
        _ => false,
    }
}
pub(crate) fn decode(
    plan: &Plan,
    line: &str,
    now: u64,
    host: &mut impl Host,
) -> Result<Verified, Error> {
    if !plan.current(now) {
        return Err(Error::Correlation);
    }
    let v: Response = body(line, false)?;
    let view = check_response(plan, &v)?;
    let evidence = host.verify_thread(&plan.review, view)?;
    if evidence == plan.review.evidence {
        return Err(Error::Correlation);
    }
    if let Some(review) = &plan.write {
        review.check(&plan.review, now)?;
        let Sandbox::WorkspaceWrite { writable_roots, .. } = &v.sandbox else {
            return Err(Error::Unsupported);
        };
        let write_evidence = host.verify_write_profile(
            review,
            WriteView {
                wire_id: &v.thread.id,
                cwd: &v.cwd,
                writable_roots,
                containment_revision: review.containment_revision,
            },
        )?;
        if write_evidence == review.evidence
            || write_evidence == evidence
            || write_evidence == plan.review.evidence
        {
            return Err(Error::Correlation);
        }
    }
    let native = host.thread(&v.thread.id)?;
    if plan
        .review
        .resume
        .as_ref()
        .is_some_and(|(expected, _)| expected != &native)
    {
        return Err(Error::Correlation);
    }
    if let Some(revision) = &v.items_revision {
        super::history::opaque(revision)?;
    }
    let auto = plan
        .auto
        .as_ref()
        .map(|review| {
            let expected = review.check(&plan.review, now)?;
            super::auto_compact::Profile::verify(
                review,
                expected,
                &native,
                &v.thread.id,
                &evidence,
                now,
                host,
            )
        })
        .transpose()?;
    Ok(Verified {
        plan: plan.clone(),
        native,
        raw: v.thread.id,
        evidence,
        items_revision: v.items_revision,
        auto,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::lifecycle::WorkerId;
    use crate::{
        AccountId, AccountKey, AccountSnapshot, AccountState, Binding, Capabilities, Mode, ModelId,
        Negotiated, NegotiationId, ProviderId, Scope, Selection, ThreadId, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, RunId, Version, WorkspaceId};

    fn plan(resume: bool) -> Plan {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let account = AccountKey {
            owner,
            provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse("account").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let a = AccountSnapshot {
            key: account.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let n = Negotiated {
            account: account.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                resume: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(
            Selection {
                scope,
                account,
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &a,
            &n,
            0,
        )
        .unwrap();
        let binding =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let lease = Lease {
            worker: WorkerId {
                epoch: [1; 32],
                id: 1,
            },
            run: RunId::parse("run").unwrap(),
            deadline_ms: 100,
        };
        let connection = ConnectionId::parse("connection").unwrap();
        let native = resume.then(|| NativeThreadRef::parse("mapped").unwrap());
        let review = Review {
            lease: lease.clone(),
            connection: connection.clone(),
            binding: binding.clone(),
            release: [2; 32],
            native_identity: [3; 32],
            policy_revision: [4; 32],
            evidence: EvidenceId::parse("review").unwrap(),
            expires_ms: 90,
            model: "model".into(),
            cwd: if cfg!(windows) {
                "C:\\workspace".into()
            } else {
                "/workspace".into()
            },
            reasoning_effort: None,
            resume: native.clone().map(|n| (n, "wire".into())),
            configuration_verified: true,
            ordinary_subscription_verified: true,
            history_verified: resume,
        };
        Plan::new(
            review,
            &lease,
            &connection,
            &binding,
            native.as_ref(),
            [2; 32],
            [3; 32],
            [4; 32],
            1,
        )
        .unwrap()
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
        let p = plan(false);
        let v = p.params().unwrap();
        assert_eq!(p.operation(), Operation::StartThread);
        assert_eq!(v["sandbox"], "read-only");
        assert_eq!(v["approvalPolicy"], "never");
        assert_eq!(v["approvalsReviewer"], "user");
        assert_eq!(v["ephemeral"], false);
        assert!(!v.contains_key("serviceTier"));
        assert!(!v.contains_key("config"));
        let p = plan(true);
        let v = p.params().unwrap();
        assert_eq!(p.operation(), Operation::ResumeThread);
        assert_eq!(v["threadId"], "wire");
        assert_eq!(v["excludeTurns"], true);
        assert!(!v.contains_key("history"));
        assert!(!v.contains_key("path"));
    }
    fn write_plan() -> Plan {
        let mut p = plan(false);
        // Recreate binding with permissions capability rather than granting
        // write on the original read-only test binding.
        let selection = p.review.binding.binding().selection().clone();
        let account = AccountSnapshot {
            key: selection.account.clone(),
            scope: selection.scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let negotiated = Negotiated {
            account: selection.account.clone(),
            model: selection.model.clone(),
            revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                permissions: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(selection, &account, &negotiated, 0).unwrap();
        p.review.binding =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let w = WriteReview {
            thread_review: p.review.evidence.clone(),
            lease: p.review.lease.clone(),
            connection: p.review.connection.clone(),
            policy_revision: p.review.policy_revision,
            root: p.review.cwd.clone(),
            expected_extra_roots: vec![],
            containment_revision: [7; 32],
            evidence: EvidenceId::parse("write").unwrap(),
            expires_ms: 80,
            confirmed: true,
            containment_verified: true,
        };
        p.with_write(w, 1).unwrap()
    }
    #[test]
    fn native_auto_parameters_do_not_override_model_window_or_global_config() {
        use crate::compaction as c;
        use ai_domain::Observation;
        let mut p = plan(false);
        let selection = p.review.binding.binding().selection().clone();
        let a = AccountSnapshot {
            key: selection.account.clone(),
            scope: selection.scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let n = Negotiated {
            account: selection.account.clone(),
            model: selection.model.clone(),
            revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                compaction: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(selection, &a, &n, 0).unwrap();
        p.review.binding =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let obs = |value| Observation::Reported {
            value,
            evidence: EvidenceId::parse("window").unwrap(),
        };
        let r = super::super::auto_compact::Review {
            thread_review: p.review.evidence.clone(),
            lease: p.review.lease.clone(),
            connection: p.review.connection.clone(),
            thread: p.review.binding.id().clone(),
            release: p.review.release,
            policy_revision: p.review.policy_revision,
            policy: c::Policy {
                mode: c::Mode::Automatic {
                    owner: c::Owner::Native,
                    threshold: c::Threshold::Percent(80),
                },
                reserve_output: 10_000,
                reserve_tools: 10_000,
                cooldown_ms: 1000,
                min_reduction: 1000,
                max_attempts: 2,
            },
            maximum: obs(500_000),
            configured: obs(420_000),
            evidence: EvidenceId::parse("auto-review").unwrap(),
            observed_ms: 1,
            expires_ms: 80,
            confirmed: true,
            native_threshold_verified: true,
        };
        let mut bad = r.clone();
        bad.connection = ConnectionId::parse("foreign").unwrap();
        assert!(p.clone().with_auto(bad, 1).is_err());
        assert!(p.clone().with_auto(r.clone(), 80).is_err());
        let p = p.with_auto(r, 2).unwrap();
        let v = p.params().unwrap();
        assert_eq!(v["config"]["model_auto_compact_token_limit"], 320_000);
        assert_eq!(v["config"]["model_auto_compact_token_limit_scope"], "total");
        assert_eq!(v["config"].as_object().unwrap().len(), 2);
        assert_eq!(v["sandbox"], "read-only");
        assert!(!p.current(80));
    }
    #[test]
    fn write_is_explicit_and_requests_only_bounded_workspace() {
        let p = write_plan();
        let v = p.params().unwrap();
        assert_eq!(v["sandbox"], "workspace-write");
        assert_eq!(v["approvalPolicy"], "on-request");
        assert_eq!(
            v["config"]["sandbox_workspace_write"]["network_access"],
            false
        );
        assert_eq!(
            v["config"]["sandbox_workspace_write"]["exclude_slash_tmp"],
            true
        );
        assert_eq!(
            v["config"]["sandbox_workspace_write"]["exclude_tmpdir_env_var"],
            true
        );
        assert_eq!(
            v["config"]["sandbox_workspace_write"]["writable_roots"],
            serde_json::json!([])
        );
        let mut w = p.write.clone().unwrap();
        w.confirmed = false;
        assert!(w.check(&p.review, 1).is_err());
        assert!(p.write.as_ref().unwrap().check(&p.review, 80).is_err());
    }
    #[test]
    fn effective_write_reply_rejects_network_temp_and_extra_roots() {
        let p = write_plan();
        let mut v = response(&p);
        v["result"]["approvalPolicy"] = Value::from("on-request");
        v["result"]["sandbox"] = serde_json::json!({"type":"workspaceWrite","networkAccess":false,
            "excludeSlashTmp":true,"excludeTmpdirEnvVar":true,"writableRoots":[]});
        assert!(valid(&p, &v));
        for (k, value) in [
            ("networkAccess", Value::Bool(true)),
            ("excludeSlashTmp", Value::Bool(false)),
            ("excludeTmpdirEnvVar", Value::Bool(false)),
            ("writableRoots", serde_json::json!(["/outside"])),
        ] {
            let mut other = v.clone();
            other["result"]["sandbox"][k] = value;
            assert!(!valid(&p, &other));
        }
        let mut other = v;
        other["result"]["approvalPolicy"] = Value::from("never");
        assert!(!valid(&p, &other));
    }
    #[test]
    fn live_response_must_match_model_workspace_and_policy() {
        let p = plan(false);
        let v = response(&p);
        assert!(valid(&p, &v));
        for (key, changed) in [
            ("model", Value::from("other")),
            ("modelProvider", Value::from("other")),
            ("approvalPolicy", Value::from("on-request")),
            ("approvalsReviewer", Value::from("auto_review")),
            ("serviceTier", Value::from("fast")),
            ("cwd", Value::from("/other")),
        ] {
            let mut other = v.clone();
            other["result"][key] = changed;
            assert!(!valid(&p, &other));
        }
        let mut other = v.clone();
        other["result"]["sandbox"]["networkAccess"] = Value::Bool(true);
        assert!(!valid(&p, &other));
    }
    #[test]
    fn resumed_thread_cannot_rejoin_active_or_foreign_session() {
        let p = plan(true);
        let v = response(&p);
        assert!(valid(&p, &v));
        let mut other = v.clone();
        other["result"]["thread"]["id"] = Value::from("foreign");
        assert!(!valid(&p, &other));
        let mut other = v.clone();
        other["result"]["thread"]["status"]["type"] = Value::from("active");
        assert!(!valid(&p, &other));
        let mut other = v.clone();
        other["result"]["thread"]["turns"] = serde_json::json!([{}]);
        assert!(!valid(&p, &other));
    }
    #[test]
    fn plan_is_exactly_bound_and_expires() {
        let p = plan(false);
        let r = p.review.clone();
        let args = |r: Review, now| {
            Plan::new(
                r,
                &p.review.lease,
                &p.review.connection,
                &p.review.binding,
                None,
                [2; 32],
                [3; 32],
                [4; 32],
                now,
            )
        };
        assert!(args(r.clone(), 90).is_err());
        let mut changed = r.clone();
        changed.lease.deadline_ms += 1;
        assert!(args(changed, 1).is_err());
        let mut changed = r.clone();
        changed.configuration_verified = false;
        assert!(args(changed, 1).is_err());
        let mut changed = r;
        changed.native_identity = [8; 32];
        assert!(args(changed, 1).is_err());
    }
}
