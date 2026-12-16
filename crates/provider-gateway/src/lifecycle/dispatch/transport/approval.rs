//! Native approval boundary, deliberately limited to one outstanding request.
//! Exact host-reviewed effects only; no session grants or policy amendments.
use super::{Error, Limited};
use crate::lifecycle::{Digest, Lease};
use crate::{ThreadBinding, codex};
use ai_domain::EvidenceId;
use ai_tool_broker::{Action, Approval, Policy, Request, Scope};
use serde_json::{Map, Value};
use sha2::{Digest as _, Sha256};
use std::{collections::HashSet, io::Write};

const MAX_REQUESTS: usize = 1024;
const MAX_ID_BYTES: usize = 256;
const MAX_APPROVAL_MS: u64 = 120_000;

/// Native RPC IDs are never shown as UI evidence or logged.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum RequestId {
    Text(String),
    Signed(i64),
    Unsigned(u64),
}
impl std::fmt::Debug for RequestId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RequestId(redacted)")
    }
}
impl RequestId {
    pub fn from_value(v: &Value) -> Result<Self, Error> {
        match v {
            Value::String(s) if !s.is_empty() && s.len() <= MAX_ID_BYTES => {
                Ok(Self::Text(s.clone()))
            }
            Value::Number(n) => {
                if let Some(i) = n.as_i64() {
                    if i < 0 {
                        Ok(Self::Signed(i))
                    } else {
                        Ok(Self::Unsigned(i as u64))
                    }
                } else {
                    n.as_u64().map(Self::Unsigned).ok_or(Error::Decode)
                }
            }
            _ => Err(Error::Decode),
        }
    }
    pub(super) fn from_frame(line: &str) -> Result<Self, Error> {
        // Transport already checked envelope shape and duplicate known keys.
        let v: Value = serde_json::from_str(line).map_err(|_| Error::Decode)?;
        Self::from_value(v.get("id").ok_or(Error::Decode)?)
    }
    fn value(&self) -> Value {
        match self {
            Self::Text(s) => Value::String(s.clone()),
            Self::Signed(n) => Value::from(*n),
            Self::Unsigned(n) => Value::from(*n),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    AcceptOnce,
    Cancel,
}
/// Trusted pinned decoder output; effect_digest must cover canonical args,
/// targets, cwd, preconditions, effective limits and complete permission scope.
/// Requests for extra permission/network/root or human commands are unsupported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Proposal {
    pub thread: codex::NativeThreadRef,
    pub turn: codex::NativeTurnRef,
    pub effect_digest: Digest,
    pub preview: EvidenceId,
    pub expires_ms: u64,
    pub ordinary_effect_verified: bool,
    pub accept_once_supported: bool,
    pub cancel_supported: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    id: RequestId,
    connection: codex::ConnectionId,
    lease: Lease,
    proposal: Proposal,
    policy_revision: Digest,
    request: Request,
    pinned: Option<codex::wire_v2::approvals::Checked>,
}
impl Challenge {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn preview(&self) -> &EvidenceId {
        &self.proposal.preview
    }
    pub fn expires_ms(&self) -> u64 {
        self.proposal.expires_ms
    }
    pub fn pinned(&self) -> Option<&codex::wire_v2::approvals::Checked> {
        self.pinned.as_ref()
    }
}
#[derive(Default)]
pub(super) struct Gate {
    pending: Option<Challenge>,
    awaiting_resolution: Option<(RequestId, u64)>,
    seen: HashSet<RequestId>,
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}
impl Gate {
    pub(super) fn pending(&self) -> Option<&Challenge> {
        self.pending.as_ref()
    }
    pub(super) fn unresolved(&self) -> bool {
        self.pending.is_some() || self.awaiting_resolution.is_some()
    }
    pub(super) fn expired(&self, now: u64) -> bool {
        self.pending.as_ref().is_some_and(|p| now >= p.expires_ms())
            || self
                .awaiting_resolution
                .as_ref()
                .is_some_and(|(_, deadline)| now >= *deadline)
    }

    pub(super) fn register(
        &mut self,
        now: u64,
        lease: &Lease,
        connection: &codex::ConnectionId,
        binding: &ThreadBinding,
        policy_revision: Digest,
        method: codex::Method,
        id: RequestId,
        proposal: Proposal,
    ) -> Result<(), Error> {
        if self.unresolved() || self.seen.contains(&id) {
            return Err(Error::Correlation);
        }
        if self.seen.len() >= MAX_REQUESTS {
            return Err(Error::Limit);
        }
        if proposal.effect_digest == [0; 32]
            || policy_revision == [0; 32]
            || !proposal.ordinary_effect_verified
            || !proposal.cancel_supported
            || proposal.expires_ms <= now
            || proposal.expires_ms > lease.deadline_ms
            || proposal.expires_ms - now > MAX_APPROVAL_MS
        {
            return Err(Error::Unsupported);
        }
        let (action, kind) = match method {
            codex::Method::CommandApproval => (Action::Execute, b"command".as_slice()),
            codex::Method::FileApproval => (Action::Write, b"file".as_slice()),
            _ => return Err(Error::Unsupported),
        };
        let selection = binding.binding().selection();
        let scope = Scope {
            owner: selection.scope.owner.clone(),
            workspace: selection.scope.workspace.clone(),
            project: selection.scope.project.clone(),
            conversation: Some(selection.scope.conversation.clone()),
        };
        let mut h = Sha256::new();
        for bytes in [
            b"rust-ai/native-approval/v1".as_slice(),
            kind,
            &lease.worker.epoch,
            &lease.worker.id.to_le_bytes(),
            lease.run.as_str().as_bytes(),
            connection.as_str().as_bytes(),
            selection.account.provider.as_str().as_bytes(),
            selection.account.account.as_str().as_bytes(),
            selection.model.as_str().as_bytes(),
            binding.id().as_str().as_bytes(),
            proposal.thread.as_str().as_bytes(),
            proposal.turn.as_str().as_bytes(),
            &policy_revision,
            &proposal.effect_digest,
            proposal.preview.as_str().as_bytes(),
            &proposal.expires_ms.to_le_bytes(),
        ] {
            field(&mut h, bytes);
        }
        let id_bytes = serde_json::to_vec(&id.value()).map_err(|_| Error::Decode)?;
        field(&mut h, &id_bytes);
        let request = Request {
            scope,
            action,
            fingerprint: h.finalize().into(),
        };
        self.seen.insert(id.clone());
        self.pending = Some(Challenge {
            id,
            connection: connection.clone(),
            lease: lease.clone(),
            proposal,
            policy_revision,
            request,
            pinned: None,
        });
        Ok(())
    }

    pub(super) fn register_pinned(
        &mut self,
        now: u64,
        lease: &Lease,
        connection: &codex::ConnectionId,
        binding: &ThreadBinding,
        policy_revision: Digest,
        method: codex::Method,
        id: RequestId,
        checked: codex::wire_v2::approvals::Checked,
    ) -> Result<(), Error> {
        if checked.method() != method {
            return Err(Error::Correlation);
        }
        self.register(
            now,
            lease,
            connection,
            binding,
            policy_revision,
            method,
            id,
            checked.proposal().clone(),
        )?;
        self.pending.as_mut().ok_or(Error::Correlation)?.pinned = Some(checked);
        Ok(())
    }
    pub(super) fn answer(
        &mut self,
        now: u64,
        challenge: &Challenge,
        revision: Digest,
        decision: Decision,
        policy: &Policy,
        grant: Option<Approval>,
        limit: usize,
    ) -> Result<Vec<u8>, Error> {
        self.answer_reviewed(
            now, challenge, revision, decision, policy, grant, limit, false,
        )
    }
    pub(super) fn answer_reviewed(
        &mut self,
        now: u64,
        challenge: &Challenge,
        revision: Digest,
        decision: Decision,
        policy: &Policy,
        grant: Option<Approval>,
        limit: usize,
        reviewed: bool,
    ) -> Result<Vec<u8>, Error> {
        if challenge.pinned.is_some() && decision == Decision::AcceptOnce && !reviewed {
            return Err(Error::Unsupported);
        }
        if self.pending.as_ref() != Some(challenge)
            || challenge.policy_revision != revision
            || now >= challenge.proposal.expires_ms
        {
            return Err(Error::Correlation);
        }
        let wire = match decision {
            Decision::Cancel => {
                // A supplied grant cannot be recycled even on cancellation.
                drop(grant);
                "cancel"
            }
            Decision::AcceptOnce => {
                if !challenge.proposal.accept_once_supported
                    || grant.is_none()
                    || policy.decide(&challenge.request) != ai_tool_broker::Decision::Ask
                {
                    return Err(Error::Unsupported);
                }
                let authorized = policy
                    .authorize(&challenge.request, grant, now)
                    .map_err(|_| Error::Unsupported)?;
                if !authorized.matches(&challenge.request, now) {
                    return Err(Error::Unsupported);
                }
                "accept"
            }
        };
        let mut result = Map::new();
        result.insert("decision".to_owned(), Value::String(wire.to_owned()));
        let mut object = Map::new();
        object.insert("id".to_owned(), challenge.id.value());
        object.insert("result".to_owned(), Value::Object(result));
        let mut buffer = Limited::new(limit);
        serde_json::to_writer(&mut buffer, &object).map_err(|_| Error::Limit)?;
        buffer.write_all(b"\n").map_err(|_| Error::Limit)?;
        self.pending = None;
        self.awaiting_resolution = Some((challenge.id.clone(), challenge.expires_ms()));
        Ok(buffer.data)
    }
    pub(super) fn resolve(&mut self, id: &RequestId) -> Result<(), Error> {
        // Server cancellation/resolution before the user's response also
        // invalidates the challenge. Never emit a late approval.
        if self.pending.as_ref().is_some_and(|p| &p.id == id) {
            self.pending = None;
            return Ok(());
        }
        if self
            .awaiting_resolution
            .as_ref()
            .map(|(request, _)| request)
            != Some(id)
        {
            return Err(Error::Correlation);
        }
        self.awaiting_resolution = None;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::lifecycle::WorkerId;
    use crate::{
        AccountId, AccountKey, AccountSnapshot, AccountState, Billing, Binding, Capabilities, Mode,
        ModelId, Negotiated, NegotiationId, ProviderId, Selection, ThreadId, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, RunId, Support, Version, WorkspaceId};
    use ai_tool_broker::{Decision as RuleDecision, Rule};

    fn setup() -> (Gate, Challenge) {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = crate::Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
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
        let thread =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let lease = Lease {
            worker: WorkerId {
                epoch: [1; 32],
                id: 1,
            },
            run: RunId::parse("run").unwrap(),
            deadline_ms: 100,
        };
        let connection = codex::ConnectionId::parse("connection").unwrap();
        let proposal = Proposal {
            thread: codex::NativeThreadRef::parse("native").unwrap(),
            turn: codex::NativeTurnRef::parse("turn").unwrap(),
            effect_digest: [8; 32],
            preview: EvidenceId::parse("preview").unwrap(),
            expires_ms: 50,
            ordinary_effect_verified: true,
            accept_once_supported: true,
            cancel_supported: true,
        };
        let mut gate = Gate::default();
        gate.register(
            1,
            &lease,
            &connection,
            &thread,
            [9; 32],
            codex::Method::CommandApproval,
            RequestId::Text("native-id".into()),
            proposal,
        )
        .unwrap();
        let challenge = gate.pending().unwrap().clone();
        (gate, challenge)
    }
    fn policy(c: &Challenge, decision: RuleDecision) -> Policy {
        Policy::new(vec![Rule {
            scope: c.request.scope.clone(),
            action: c.request.action,
            decision,
            fingerprint: Some(c.request.fingerprint),
        }])
    }
    #[test]
    fn exact_user_grant_is_required_even_if_policy_allows() {
        let (mut g, c) = setup();
        let allow = policy(&c, RuleDecision::Allow);
        assert!(
            g.answer(2, &c, [9; 32], Decision::AcceptOnce, &allow, None, 4096)
                .is_err()
        );
        let ask = policy(&c, RuleDecision::Ask);
        let grant = ask.approve(c.request(), 1, 10).unwrap();
        let bytes = g
            .answer(
                2,
                &c,
                [9; 32],
                Decision::AcceptOnce,
                &ask,
                Some(grant),
                4096,
            )
            .unwrap();
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(value["id"], "native-id");
        assert_eq!(value["result"]["decision"], "accept");
        assert!(g.unresolved());
        assert!(g.pending().is_none());
        assert!(
            g.answer(3, &c, [9; 32], Decision::Cancel, &ask, None, 4096)
                .is_err()
        );
        g.resolve(&c.id).unwrap();
        assert!(!g.unresolved());
        assert!(g.resolve(&c.id).is_err());
    }
    #[test]
    fn wrong_revision_expired_grant_and_policy_deny_block_accept() {
        let (mut g, c) = setup();
        let ask = policy(&c, RuleDecision::Ask);
        let grant = ask.approve(c.request(), 1, 4).unwrap();
        assert!(
            g.answer(
                2,
                &c,
                [3; 32],
                Decision::AcceptOnce,
                &ask,
                Some(grant),
                4096
            )
            .is_err()
        );
        let grant = ask.approve(c.request(), 1, 4).unwrap();
        assert!(
            g.answer(
                4,
                &c,
                [9; 32],
                Decision::AcceptOnce,
                &ask,
                Some(grant),
                4096
            )
            .is_err()
        );
        let grant = ask.approve(c.request(), 1, 10).unwrap();
        assert!(
            g.answer(
                2,
                &c,
                [9; 32],
                Decision::AcceptOnce,
                &Policy::default(),
                Some(grant),
                4096
            )
            .is_err()
        );
        assert!(
            g.answer(50, &c, [9; 32], Decision::Cancel, &ask, None, 4096)
                .is_err()
        );
    }
    #[test]
    fn cancelled_or_resolved_challenge_cannot_be_approved() {
        let (mut g, c) = setup();
        g.resolve(&c.id).unwrap();
        assert!(!g.unresolved());
        let ask = policy(&c, RuleDecision::Ask);
        let grant = ask.approve(c.request(), 1, 10).unwrap();
        assert!(
            g.answer(
                2,
                &c,
                [9; 32],
                Decision::AcceptOnce,
                &ask,
                Some(grant),
                4096
            )
            .is_err()
        );
        let (mut g, c) = setup();
        let bytes = g
            .answer(
                2,
                &c,
                [9; 32],
                Decision::Cancel,
                &Policy::default(),
                None,
                4096,
            )
            .unwrap();
        let v: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(v["result"]["decision"], "cancel");
    }
    #[test]
    fn ids_preserve_type_and_reject_invalid_values() {
        assert_ne!(
            RequestId::from_value(&Value::from("12")).unwrap(),
            RequestId::from_value(&Value::from(12)).unwrap()
        );
        assert!(RequestId::from_value(&Value::Null).is_err());
        assert!(RequestId::from_value(&Value::from(1.5)).is_err());
        assert!(RequestId::from_value(&Value::from("x".repeat(257))).is_err());
    }
    #[test]
    fn pending_and_answered_approval_have_bounded_resolution_deadline() {
        let (mut g, c) = setup();
        assert!(!g.expired(49));
        assert!(g.expired(50));
        g.answer(
            2,
            &c,
            [9; 32],
            Decision::Cancel,
            &Policy::default(),
            None,
            4096,
        )
        .unwrap();
        assert!(!g.expired(49));
        assert!(g.expired(50));
        g.resolve(&c.id).unwrap();
        assert!(!g.expired(50));
    }
    #[test]
    fn oversized_response_never_consumes_pending_as_sent() {
        let (mut g, c) = setup();
        assert_eq!(
            g.answer(
                2,
                &c,
                [9; 32],
                Decision::Cancel,
                &Policy::default(),
                None,
                1
            ),
            Err(Error::Limit)
        );
        assert_eq!(g.pending(), Some(&c));
    }
}
