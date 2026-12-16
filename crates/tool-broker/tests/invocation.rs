#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, OwnerId, RunId, WorkspaceId};
use ai_tool_broker::{
    Action, Decision, Policy, Rule, Scope,
    connectors::{self as c, invocation as i},
    schema,
    toolset::*,
};
use sha2::{Digest, Sha256};
const SCHEMA: &str = r#"{"type":"object","properties":{"name":{"type":"string","minLength":1,"maxLength":8},"count":{"type":"integer","minimum":1,"maximum":4}},"required":["name"],"additionalProperties":false}"#;
fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(chat).unwrap()),
    }
}
fn fixture() -> (
    c::ConnectorManager,
    ToolRegistry,
    c::Binding,
    ToolDescriptor,
) {
    let s = scope("chat");
    let mut m = c::ConnectorManager::new(s.clone(), [1; 32]).unwrap();
    let b = c::Binding {
        key: c::AccountKey {
            connector: "stripe".into(),
            account: "a".into(),
        },
        manifest_sha256: [2; 32],
        target_sha256: [3; 32],
        environment: c::Environment::Test,
        policy_revision: 1,
    };
    let d = ToolDescriptor {
        key: ToolKey {
            connector: "stripe".into(),
            account: "a".into(),
            name: "fixture".into(),
            version: "v1".into(),
        },
        description: "Synthetic tool".into(),
        schema_sha256: Sha256::digest(SCHEMA.as_bytes()).into(),
        action: Action::Write,
    };
    m.install_reviewed(c::Manifest {
        connector: "stripe".into(),
        version: "v1".into(),
        manifest_sha256: [2; 32],
        transport: c::Transport::RemoteHttp,
    })
    .unwrap();
    m.observe_connection(b.clone(), vec![d.clone()], 1, 100)
        .unwrap();
    m.select(&b, &d.key, ToolExposureMode::OnDemand, 2).unwrap();
    let mut r = ToolRegistry::new(s).unwrap();
    r.replace(vec![d.clone()], 1, 100).unwrap();
    r.select(&d.key, ToolExposureMode::OnDemand, 2).unwrap();
    (m, r, b, d)
}
fn gate(m: &c::ConnectorManager, run: &str) -> i::Gate {
    i::Gate::new(m, RunId::parse(run).unwrap()).unwrap()
}
fn prepare(
    g: &mut i::Gate,
    m: &mut c::ConnectorManager,
    r: &mut ToolRegistry,
    b: &c::Binding,
    d: &ToolDescriptor,
    now: u64,
    args: &str,
) -> Result<i::Review, i::Error> {
    if g.phase() != i::Phase::Idle {
        return Err(i::Error::State);
    }
    let h = r.search("fixture", 1, now).unwrap().remove(0).handle;
    let snapshot = r
        .snapshot(g.current_turn() + 1, vec![(h, SCHEMA.into())], 1024, now)
        .unwrap();
    g.begin_turn(r, snapshot, now)?;
    g.prepare(m, r, b, &d.key, args, now, 20)
}
fn policy(review: &i::Review, decision: Decision) -> Policy {
    Policy::new(vec![Rule {
        scope: review.request.scope.clone(),
        action: review.request.action,
        decision,
        fingerprint: Some(review.request.fingerprint),
    }])
}
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
#[test]
fn schema_canonicalizes_keys_and_validates_unicode_and_integer_bounds() {
    let s = schema::Schema::parse(SCHEMA).unwrap();
    let a = s.arguments(r#"{"name":"é","count":2}"#).unwrap();
    let b = s.arguments(r#" { "count":2,"name":"é" } "#).unwrap();
    assert_eq!(a.canonical(), r#"{"count":2,"name":"é"}"#);
    assert_eq!(a.sha256(), b.sha256());
    for x in [
        r#"{}"#,
        r#"{"name":""}"#,
        r#"{"name":"x","count":5}"#,
        r#"{"name":"x","count":"2"}"#,
        r#"{"name":"x","extra":0}"#,
        r#"{"name":"x","name":"y"}"#,
        r#"{"name":"x","count":1.0}"#,
    ] {
        assert!(s.arguments(x).is_err(), "{x}");
    }
}
#[test]
fn unsupported_schema_features_and_duplicate_keys_fail_closed() {
    for s in [
        r#"{"type":"object","properties":{}}"#,
        r#"{"type":"object","properties":{},"additionalProperties":true}"#,
        r#"{"type":"object","properties":{},"additionalProperties":false,"$ref":"https://example.invalid"}"#,
        r#"{"type":"object","properties":{"a":{"type":"string","pattern":"x"}},"additionalProperties":false}"#,
        r#"{"type":"object","type":"object","properties":{},"additionalProperties":false}"#,
        r#"{"type":"object","properties":{},"required":["unknown"],"additionalProperties":false}"#,
    ] {
        assert!(schema::Schema::parse(s).is_err(), "{s}");
    }
}
#[test]
fn nested_objects_and_arrays_are_strict() {
    let s=schema::Schema::parse(r#"{"type":"object","properties":{"items":{"type":"array","minItems":1,"maxItems":2,"items":{"type":"object","properties":{"ok":{"type":"boolean"}},"required":["ok"],"additionalProperties":false}}},"required":["items"],"additionalProperties":false}"#).unwrap();
    assert!(s.arguments(r#"{"items":[{"ok":true}]}"#).is_ok());
    for x in [
        r#"{"items":[]}"#,
        r#"{"items":[{"ok":true,"x":1}]}"#,
        r#"{"items":[{"ok":1}]}"#,
        r#"{"items":[{"ok":true,"ok":false}]}"#,
    ] {
        assert!(s.arguments(x).is_err());
    }
}
#[test]
fn lazy_prompt_snapshot_is_exact_and_off_revokes() {
    let (_, mut r, _, d) = fixture();
    assert!(r.snapshot(1, vec![], 1024, 3).unwrap().tools().is_empty());
    let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
    assert!(
        r.snapshot(2, vec![(h.clone(), SCHEMA.into())], 1, 3)
            .is_err()
    );
    let snap = r.snapshot(2, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
    assert_eq!(snap.schema_bytes(), SCHEMA.len());
    assert_eq!(snap.tools().len(), 1);
    r.check_snapshot(&snap, 3).unwrap();
    r.select(&d.key, ToolExposureMode::Off, 4).unwrap();
    assert_eq!(
        r.check_snapshot(&snap, 4),
        Err(ai_tool_broker::toolset::Error::Stale)
    );
}
#[test]
fn all_always_exposed_schemas_are_required() {
    let (_, mut r, _, d) = fixture();
    r.select(&d.key, ToolExposureMode::AlwaysExposed, 3)
        .unwrap();
    assert!(r.snapshot(1, vec![], 1024, 3).is_err());
    let h = r.prompt_entries(3).unwrap().remove(0).handle;
    assert!(
        r.snapshot(
            1,
            vec![(h.clone(), SCHEMA.into()), (h, SCHEMA.into())],
            1024,
            3
        )
        .is_err()
    );
}
#[test]
fn exact_approval_and_single_use_dispatch() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let pol = policy(&p, Decision::Ask);
    let a = pol.approve(&p.request, 3, 10).unwrap();
    let t = g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4).unwrap();
    assert_eq!(t.canonical_arguments(), r#"{"name":"x"}"#);
    let a = pol.approve(&p.request, 4, 10).unwrap();
    assert!(g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4).is_err());
    g.finish(t, i::Outcome::Completed, b"fixture", ev("out"), true, 5)
        .unwrap();
    assert_eq!(g.records().len(), 1);
    assert_eq!(g.phase(), i::Phase::Idle);
    let p2 = prepare(&mut g, &mut m, &mut r, &b, &d, 6, r#"{"name":"x"}"#).unwrap();
    assert_ne!(p.request.fingerprint, p2.request.fingerprint);
}
#[test]
fn allow_rule_cannot_bypass_ask_policy() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let a = policy(&p, Decision::Ask)
        .approve(&p.request, 3, 10)
        .unwrap();
    assert!(matches!(
        g.dispatch(&mut m, &mut r, &b, &p, &policy(&p, Decision::Allow), a, 4),
        Err(i::Error::Denied)
    ));
    assert_eq!(g.phase(), i::Phase::Idle);
}
#[test]
fn off_or_target_change_invalidates_pending_approval() {
    for case in 0..2 {
        let (mut m, mut r, mut b, d) = fixture();
        let mut g = gate(&m, "run");
        let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
        let pol = policy(&p, Decision::Ask);
        let a = pol.approve(&p.request, 3, 10).unwrap();
        if case == 0 {
            r.select(&d.key, ToolExposureMode::Off, 4).unwrap();
        } else {
            b.target_sha256 = [9; 32];
        }
        assert!(matches!(
            g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4),
            Err(i::Error::Stale)
        ));
        assert_eq!(g.phase(), i::Phase::Idle);
    }
}
#[test]
fn cross_run_approval_cannot_be_replayed() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let mut other = gate(&m, "other");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let q = prepare(&mut other, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    assert_ne!(p.request.fingerprint, q.request.fingerprint);
    let a = policy(&p, Decision::Ask)
        .approve(&p.request, 3, 10)
        .unwrap();
    assert!(matches!(
        other.dispatch(&mut m, &mut r, &b, &q, &policy(&q, Decision::Ask), a, 4),
        Err(i::Error::Denied)
    ));
}
#[test]
fn interruption_and_reconciliation_never_mark_success() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let pol = policy(&p, Decision::Ask);
    let a = pol.approve(&p.request, 3, 10).unwrap();
    let t = g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4).unwrap();
    g.interrupt(5).unwrap();
    assert_eq!(g.phase(), i::Phase::Unknown);
    assert_eq!(
        g.finish(t, i::Outcome::Completed, b"late", ev("late"), true, 6),
        Err(i::Error::State)
    );
    assert_eq!(
        prepare(&mut g, &mut m, &mut r, &b, &d, 6, r#"{"name":"x"}"#),
        Err(i::Error::State)
    );
    assert_eq!(
        g.reconcile(&p, ev("review"), false, true, 6),
        Err(i::Error::Evidence)
    );
    g.reconcile(&p, ev("review"), true, true, 6).unwrap();
    assert_eq!(g.records()[0].outcome, i::Outcome::Ambiguous);
    assert_eq!(g.phase(), i::Phase::Idle);
}
#[test]
fn live_revocation_and_expiry_keep_unknown_effects() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let pol = policy(&p, Decision::Ask);
    let a = pol.approve(&p.request, 3, 10).unwrap();
    let _t = g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4).unwrap();
    m.disconnect(&b.key).unwrap();
    assert_eq!(
        g.revalidate(&mut m, &mut r, &b, &pol, 5),
        Err(i::Error::Denied)
    );
    assert_eq!(g.uncertain(), Some(&p));
}
#[test]
fn bounded_output_and_unknown_cleanup_do_not_certify_effect() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let pol = policy(&p, Decision::Ask);
    let a = pol.approve(&p.request, 3, 10).unwrap();
    let t = g.dispatch(&mut m, &mut r, &b, &p, &pol, a, 4).unwrap();
    assert_eq!(
        g.finish(
            t,
            i::Outcome::Completed,
            &vec![0; i::MAX_OUTPUT_BYTES + 1],
            ev("out"),
            true,
            5
        ),
        Err(i::Error::Evidence)
    );
    assert_eq!(g.phase(), i::Phase::Unknown);
    assert!(g.records().is_empty());
}

#[test]
fn rebuilt_registry_cannot_accept_old_handles_or_empty_snapshots() {
    let (mut m, mut r, b, d) = fixture();
    let empty = r.snapshot(1, vec![], 1024, 3).unwrap();
    let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
    let mut rebuilt = ToolRegistry::new(scope("chat")).unwrap();
    rebuilt.replace(vec![d.clone()], 1, 100).unwrap();
    rebuilt
        .select(&d.key, ToolExposureMode::OnDemand, 2)
        .unwrap();
    assert_eq!(r.revision(), rebuilt.revision());
    assert_eq!(
        rebuilt.check_call(&h, 3),
        Err(ai_tool_broker::toolset::Error::Stale)
    );
    assert_eq!(
        rebuilt.check_snapshot(&empty, 3),
        Err(ai_tool_broker::toolset::Error::Stale)
    );
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let pol = policy(&p, Decision::Ask);
    let a = pol.approve(&p.request, 3, 10).unwrap();
    assert!(matches!(
        g.dispatch(&mut m, &mut rebuilt, &b, &p, &pol, a, 4),
        Err(i::Error::Stale)
    ));
}
#[test]
fn separate_gates_for_same_run_have_distinct_approval_fingerprints() {
    let (mut m, mut r, b, d) = fixture();
    let mut first = gate(&m, "run");
    let mut second = gate(&m, "run");
    let p = prepare(&mut first, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let q = prepare(&mut second, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    assert_ne!(p.request.fingerprint, q.request.fingerprint);
    let a = policy(&p, Decision::Ask)
        .approve(&p.request, 3, 10)
        .unwrap();
    assert!(matches!(
        second.dispatch(&mut m, &mut r, &b, &q, &policy(&q, Decision::Ask), a, 4),
        Err(i::Error::Denied)
    ));
}
#[test]
fn approval_preview_exposes_exact_target_and_args_and_respects_catalog_ttl() {
    let (mut m, mut r, b, d) = fixture();
    r.replace(vec![d.clone()], 3, 8).unwrap();
    r.select(&d.key, ToolExposureMode::OnDemand, 3).unwrap();
    let mut g = gate(&m, "run");
    let p = prepare(
        &mut g,
        &mut m,
        &mut r,
        &b,
        &d,
        3,
        r#"{"count":2,"name":"x"}"#,
    )
    .unwrap();
    assert_eq!(p.deadline_ms, 8);
    let detail = g.review_details(&p).unwrap();
    assert_eq!(detail.binding, &b);
    assert_eq!(detail.descriptor, &d);
    assert_eq!(detail.canonical_arguments, r#"{"count":2,"name":"x"}"#);
    let mut forged = p.clone();
    forged.arguments_sha256 = [9; 32];
    assert!(matches!(g.review_details(&forged), Err(i::Error::Stale)));
    g.advance(8).unwrap();
    assert!(matches!(g.review_details(&p), Err(i::Error::State)));
}

#[test]
fn discovery_without_turn_membership_cannot_prepare() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    assert_eq!(
        g.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20),
        Err(i::Error::State)
    );
    let empty = r.snapshot(1, vec![], 1024, 3).unwrap();
    g.begin_turn(&mut r, empty, 3).unwrap();
    assert_eq!(
        g.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20),
        Err(i::Error::Denied)
    );
    let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
    let same = r
        .snapshot(1, vec![(h.clone(), SCHEMA.into())], 1024, 3)
        .unwrap();
    assert_eq!(g.begin_turn(&mut r, same, 3), Err(i::Error::Stale));
    let next = r.snapshot(2, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
    g.begin_turn(&mut r, next, 3).unwrap();
    let review = g
        .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
        .unwrap();
    assert_eq!(review.turn, 2);
}
#[test]
fn stale_new_turn_invalidates_previous_snapshot_and_cannot_replay() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
    let first = r
        .snapshot(1, vec![(h.clone(), SCHEMA.into())], 1024, 3)
        .unwrap();
    let next = r.snapshot(2, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
    g.begin_turn(&mut r, first.clone(), 3).unwrap();
    r.select(&d.key, ToolExposureMode::Off, 4).unwrap();
    assert_eq!(g.begin_turn(&mut r, next, 4), Err(i::Error::Stale));
    assert_eq!(g.current_turn(), 2);
    assert_eq!(g.begin_turn(&mut r, first, 4), Err(i::Error::Stale));
    assert_eq!(
        g.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 4, 20),
        Err(i::Error::State)
    );
}
#[test]
fn pending_turn_cannot_be_replaced_and_expired_approval_blocks_finish() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let p = prepare(&mut g, &mut m, &mut r, &b, &d, 3, r#"{"name":"x"}"#).unwrap();
    let next = r.snapshot(2, vec![], 1024, 3).unwrap();
    assert_eq!(g.begin_turn(&mut r, next, 3), Err(i::Error::State));
    let pol = policy(&p, Decision::Ask);
    let approval = pol.approve(&p.request, 3, 5).unwrap();
    let ticket = g
        .dispatch(&mut m, &mut r, &b, &p, &pol, approval, 4)
        .unwrap();
    assert_eq!(
        g.finish(ticket, i::Outcome::Completed, b"late", ev("late"), true, 5),
        Err(i::Error::State)
    );
    assert_eq!(g.uncertain(), Some(&p));
    assert!(g.records().is_empty());
}
#[test]
fn snapshot_from_other_scope_is_not_callable() {
    let (mut m, mut r, b, d) = fixture();
    let mut g = gate(&m, "run");
    let mut foreign = ToolRegistry::new(scope("foreign")).unwrap();
    foreign.replace(vec![d.clone()], 1, 100).unwrap();
    foreign
        .select(&d.key, ToolExposureMode::OnDemand, 2)
        .unwrap();
    let h = foreign.search("fixture", 1, 3).unwrap().remove(0).handle;
    let snapshot = foreign
        .snapshot(1, vec![(h, SCHEMA.into())], 1024, 3)
        .unwrap();
    assert_eq!(
        g.begin_turn(&mut foreign, snapshot, 3),
        Err(i::Error::Scope)
    );
    assert_eq!(
        g.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20),
        Err(i::Error::State)
    );
}

mod dispatcher_contract {
    use super::*;
    use i::dispatcher as dp;
    use std::{cell::RefCell, rc::Rc};

    #[derive(Default)]
    struct JournalFixture {
        permissions: Option<dp::Permissions>,
        pending: Option<dp::Intent>,
        terminal: Vec<i::Output>,
        events: Rc<RefCell<Vec<&'static str>>>,
        fail_begin: bool,
        fail_complete: bool,
    }
    impl dp::Journal for JournalFixture {
        fn load_permissions(&self, scope: &Scope) -> Result<dp::Permissions, dp::JournalError> {
            Ok(self
                .permissions
                .clone()
                .unwrap_or_else(|| dp::Permissions::new(scope.clone())))
        }
        fn save_permissions(
            &mut self,
            expected: u64,
            next: &dp::Permissions,
        ) -> Result<(), dp::JournalError> {
            if self
                .permissions
                .as_ref()
                .map_or(0, dp::Permissions::revision)
                != expected
            {
                return Err(dp::JournalError);
            }
            self.permissions = Some(next.clone());
            Ok(())
        }
        fn is_clear(&self, _: &Scope) -> Result<bool, dp::JournalError> {
            Ok(self.pending.is_none())
        }
        fn begin(&mut self, intent: &dp::Intent) -> Result<(), dp::JournalError> {
            self.events.borrow_mut().push("intent");
            if self.fail_begin
                || self.pending.is_some()
                || self
                    .terminal
                    .iter()
                    .any(|o| o.fingerprint == intent.review.request.fingerprint)
            {
                return Err(dp::JournalError);
            }
            self.pending = Some(intent.clone());
            Ok(())
        }
        fn complete(
            &mut self,
            intent: &dp::Intent,
            output: &i::Output,
        ) -> Result<(), dp::JournalError> {
            self.events.borrow_mut().push("terminal");
            if self.fail_complete || self.pending.as_ref() != Some(intent) {
                return Err(dp::JournalError);
            }
            self.terminal.push(output.clone());
            self.pending = None;
            Ok(())
        }
    }
    struct TransportFixture {
        events: Rc<RefCell<Vec<&'static str>>>,
        fail: bool,
    }
    impl dp::Transport for TransportFixture {
        fn quarantine(&mut self, _: [u8; 32]) {}
        fn invoke(&mut self, call: dp::Invocation<'_>) -> Result<dp::Report, dp::TransportError> {
            self.events.borrow_mut().push("invoke");
            assert_eq!(call.canonical_arguments(), r#"{"name":"x"}"#);
            assert_eq!(call.key().name, "fixture");
            assert_eq!(call.binding().key.account, "a");
            if self.fail {
                return Err(dp::TransportError);
            }
            Ok(dp::Report {
                result: None,
                outcome: i::Outcome::Completed,
                output: b"fixture".to_vec(),
                evidence: ev("transport-result"),
                effects_resolved: true,
            })
        }
    }
    fn rule(s: Scope, d: &ToolDescriptor, decision: Decision) -> dp::ScopedRule {
        dp::ScopedRule {
            scope: s,
            key: d.key.clone(),
            action: d.action,
            decision,
        }
    }
    fn setup(
        journal: JournalFixture,
        m: &c::ConnectorManager,
        r: &mut ToolRegistry,
        d: &ToolDescriptor,
    ) -> dp::Dispatcher<JournalFixture> {
        let mut dispatch =
            dp::Dispatcher::new(m, RunId::parse("dispatcher").unwrap(), journal).unwrap();
        dispatch
            .replace_permissions(0, vec![rule(scope("chat"), d, Decision::Allow)], 3)
            .unwrap();
        let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
        let snapshot = r.snapshot(1, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
        dispatch.begin_turn(r, snapshot, 3).unwrap();
        dispatch
    }
    fn confirm(
        dispatch: &mut dp::Dispatcher<JournalFixture>,
        m: &mut c::ConnectorManager,
        r: &mut ToolRegistry,
        b: &c::Binding,
        d: &ToolDescriptor,
    ) -> dp::Confirmation {
        let review = dispatch
            .prepare(m, r, b, &d.key, r#"{"name":"x"}"#, 3, 20)
            .unwrap();
        dispatch.confirm(&review, true, 3, 10).unwrap()
    }
    #[test]
    fn permission_hierarchy_is_exact_and_deny_wins() {
        let (_, _, _, d) = fixture();
        let mut chat = scope("chat");
        chat.project = Some(ai_domain::ProjectId::parse("project").unwrap());
        let mut project = chat.clone();
        project.conversation = None;
        let mut root = project.clone();
        root.project = None;
        let mut p = dp::Permissions::new(root.clone());
        assert_eq!(p.decide(&chat, &d.key, d.action), Decision::Deny);
        p.replace(
            0,
            vec![
                rule(root.clone(), &d, Decision::Allow),
                rule(project.clone(), &d, Decision::Ask),
                rule(chat.clone(), &d, Decision::Allow),
            ],
        )
        .unwrap();
        assert_eq!(p.decide(&chat, &d.key, d.action), Decision::Ask);
        let other = scope("other");
        assert_eq!(p.decide(&other, &d.key, d.action), Decision::Allow);
        p.replace(
            1,
            vec![
                rule(root.clone(), &d, Decision::Allow),
                rule(project, &d, Decision::Deny),
                rule(chat.clone(), &d, Decision::Allow),
            ],
        )
        .unwrap();
        assert_eq!(p.decide(&chat, &d.key, d.action), Decision::Deny);
        let mut foreign = chat.clone();
        foreign.owner = OwnerId::parse("foreign").unwrap();
        assert_eq!(p.decide(&foreign, &d.key, d.action), Decision::Deny);
        assert_eq!(
            p.replace(2, vec![rule(foreign, &d, Decision::Allow)]),
            Err(dp::Error::Invalid)
        );
        assert_eq!(p.replace(1, vec![]), Err(dp::Error::Stale));
        assert_eq!(p.revision(), 2);
    }
    #[test]
    fn write_ahead_and_terminal_wrap_exactly_one_effect() {
        let (mut m, mut r, b, d) = fixture();
        let journal = JournalFixture::default();
        let mut transport = TransportFixture {
            events: journal.events.clone(),
            fail: false,
        };
        let mut dispatch = setup(journal, &m, &mut r, &d);
        let approval = confirm(&mut dispatch, &mut m, &mut r, &b, &d);
        let result = dispatch
            .execute(&mut m, &mut r, &b, approval, &mut transport, || 4)
            .unwrap();
        assert_eq!(result.outcome, i::Outcome::Completed);
        assert_eq!(
            &*transport.events.borrow(),
            &["intent", "invoke", "terminal"]
        );
        assert_eq!(dispatch.journal().terminal.len(), 1);
        assert!(!dispatch.blocked());
    }
    #[test]
    fn denied_confirmation_or_revision_change_never_calls_transport() {
        let (mut m, mut r, b, d) = fixture();
        let journal = JournalFixture::default();
        let mut transport = TransportFixture {
            events: journal.events.clone(),
            fail: false,
        };
        let mut dispatch = setup(journal, &m, &mut r, &d);
        let review = dispatch
            .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
            .unwrap();
        assert!(matches!(
            dispatch.confirm(&review, false, 3, 10),
            Err(dp::Error::Denied)
        ));
        let approval = confirm(&mut dispatch, &mut m, &mut r, &b, &d);
        dispatch
            .replace_permissions(1, vec![rule(scope("chat"), &d, Decision::Deny)], 4)
            .unwrap();
        assert!(matches!(
            dispatch.execute(&mut m, &mut r, &b, approval, &mut transport, || 4),
            Err(dp::Error::Stale)
        ));
        assert_eq!(
            dispatch.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 4, 20),
            Err(dp::Error::Denied)
        );
        assert!(transport.events.borrow().is_empty());
    }
    #[test]
    fn failed_intent_or_expired_approval_after_intent_prevents_effect() {
        for fail_begin in [false, true] {
            let (mut m, mut r, b, d) = fixture();
            let journal = JournalFixture {
                fail_begin,
                ..Default::default()
            };
            let mut transport = TransportFixture {
                events: journal.events.clone(),
                fail: false,
            };
            let mut dispatch = setup(journal, &m, &mut r, &d);
            let approval = confirm(&mut dispatch, &mut m, &mut r, &b, &d);
            let mut ticks = [4, 10].into_iter();
            assert!(
                dispatch
                    .execute(&mut m, &mut r, &b, approval, &mut transport, || ticks
                        .next()
                        .unwrap())
                    .is_err()
            );
            assert_eq!(&*transport.events.borrow(), &["intent"]);
            assert!(dispatch.blocked());
        }
    }
    #[test]
    fn uncertain_transport_requires_reconciliation_no_replay() {
        let (mut m, mut r, b, d) = fixture();
        let journal = JournalFixture::default();
        let mut transport = TransportFixture {
            events: journal.events.clone(),
            fail: true,
        };
        let mut dispatch = setup(journal, &m, &mut r, &d);
        let approval = confirm(&mut dispatch, &mut m, &mut r, &b, &d);
        assert_eq!(
            dispatch.execute(&mut m, &mut r, &b, approval, &mut transport, || 4),
            Err(dp::Error::Transport)
        );
        assert!(dispatch.blocked());
        assert_eq!(
            dispatch.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 5, 20),
            Err(dp::Error::Unresolved)
        );
        let result = dispatch.reconcile(ev("manual"), true, true, 5).unwrap();
        assert_eq!(result.outcome, i::Outcome::Ambiguous);
        assert_eq!(
            &*transport.events.borrow(),
            &["intent", "invoke", "terminal"]
        );
        assert!(!dispatch.blocked());
    }
    #[test]
    fn terminal_write_failure_blocks_new_calls_even_if_gate_is_idle() {
        let (mut m, mut r, b, d) = fixture();
        let journal = JournalFixture {
            fail_complete: true,
            ..Default::default()
        };
        let mut transport = TransportFixture {
            events: journal.events.clone(),
            fail: false,
        };
        let mut dispatch = setup(journal, &m, &mut r, &d);
        let approval = confirm(&mut dispatch, &mut m, &mut r, &b, &d);
        assert_eq!(
            dispatch.execute(&mut m, &mut r, &b, approval, &mut transport, || 4),
            Err(dp::Error::Journal)
        );
        assert!(dispatch.blocked());
        assert!(dispatch.journal().pending.is_some());
        assert!(dispatch.records().is_empty());
        assert_eq!(
            dispatch.prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 5, 20),
            Err(dp::Error::Unresolved)
        );
    }
}

mod mcp_contract {
    use super::*;
    use i::dispatcher::{self as dp, mcp};
    use std::{
        cell::{Cell, RefCell},
        rc::Rc,
    };

    struct SessionFixture {
        session: mcp::Session,
        calls: Rc<Cell<usize>>,
        quarantines: Rc<Cell<usize>>,
        mode: u8,
        cancellation: Option<dp::Cancellation>,
        structured: bool,
    }
    impl mcp::SdkSession for SessionFixture {
        fn live(&self) -> Result<mcp::Session, mcp::Error> {
            Ok(self.session.clone())
        }
        fn call_once(&mut self, mut call: mcp::Call<'_>) -> Result<mcp::Reply, mcp::Error> {
            self.calls.set(self.calls.get() + 1);
            if !call.checkpoint() {
                return Err(mcp::Error::Closed);
            }
            assert_eq!(call.name, "fixture");
            assert_eq!(call.arguments, r#"{"name":"x"}"#);
            assert_eq!(call.deadline_ms, 10);
            assert_eq!(call.max_output_bytes, i::MAX_OUTPUT_BYTES);
            if let Some(cancel) = &self.cancellation {
                cancel.cancel();
            }
            if self.mode == 1 {
                return Err(mcp::Error::Closed);
            }
            let request_id = if self.mode == 2 {
                [9; 32]
            } else {
                call.request_id
            };
            let incarnation = if self.mode == 3 {
                [9; 32]
            } else {
                call.session.incarnation
            };
            let output = if self.mode == 4 {
                vec![0; i::MAX_OUTPUT_BYTES + 1]
            } else if self.structured {
                br#"{"content":[],"structuredContent":{"count":12,"name":"secret-canary"}}"#
                    .to_vec()
            } else {
                br#"{"content":[{"type":"text","text":"secret-canary"}]}"#.to_vec()
            };
            if self.mode == 5 {
                self.session.incarnation = [8; 32];
            }
            Ok(mcp::Reply {
                incarnation,
                request_id,
                kind: if self.mode == 6 {
                    mcp::ReplyKind::Uncertain
                } else {
                    mcp::ReplyKind::Result {
                        is_error: self.mode == 7,
                        output,
                    }
                },
                evidence: ev("sdk-result"),
                effects_resolved: self.mode != 8,
            })
        }
        fn quarantine(&mut self, _: [u8; 32]) {
            self.quarantines.set(self.quarantines.get() + 1);
        }
    }
    #[derive(Default)]
    struct Journal {
        permissions: Option<dp::Permissions>,
        pending: Option<dp::Intent>,
        terminal: RefCell<Vec<i::Output>>,
    }
    impl dp::Journal for Journal {
        fn load_permissions(&self, s: &Scope) -> Result<dp::Permissions, dp::JournalError> {
            Ok(self
                .permissions
                .clone()
                .unwrap_or_else(|| dp::Permissions::new(s.clone())))
        }
        fn save_permissions(
            &mut self,
            expected: u64,
            next: &dp::Permissions,
        ) -> Result<(), dp::JournalError> {
            if self
                .permissions
                .as_ref()
                .map_or(0, dp::Permissions::revision)
                != expected
            {
                return Err(dp::JournalError);
            }
            self.permissions = Some(next.clone());
            Ok(())
        }
        fn is_clear(&self, _: &Scope) -> Result<bool, dp::JournalError> {
            Ok(self.pending.is_none())
        }
        fn begin(&mut self, intent: &dp::Intent) -> Result<(), dp::JournalError> {
            if self.pending.is_some() {
                return Err(dp::JournalError);
            }
            self.pending = Some(intent.clone());
            Ok(())
        }
        fn complete(
            &mut self,
            intent: &dp::Intent,
            output: &i::Output,
        ) -> Result<(), dp::JournalError> {
            if self.pending.as_ref() != Some(intent) {
                return Err(dp::JournalError);
            }
            self.terminal.borrow_mut().push(output.clone());
            self.pending = None;
            Ok(())
        }
    }
    fn session(b: &c::Binding) -> mcp::Session {
        mcp::Session {
            binding: b.clone(),
            incarnation: [7; 32],
            protocol_revision: "fixture-revision".into(),
        }
    }
    fn sdk(s: &mcp::Session, mode: u8) -> SessionFixture {
        SessionFixture {
            session: s.clone(),
            calls: Rc::new(Cell::new(0)),
            quarantines: Rc::new(Cell::new(0)),
            mode,
            cancellation: None,
            structured: false,
        }
    }
    #[test]
    fn exact_call_through_dispatcher_and_uncertain_responses() {
        for mode in 0..=8 {
            let (mut m, mut r, b, d) = fixture();
            let s = session(&b);
            let backend = sdk(&s, mode);
            let calls = backend.calls.clone();
            let quarantines = backend.quarantines.clone();
            let mut adapter = mcp::McpTransport::new(
                backend,
                s,
                vec![mcp::Tool {
                    key: d.key.clone(),
                    schema_sha256: d.schema_sha256,
                    output_schema: None,
                    consumer_fields: vec![],
                }],
            )
            .unwrap();
            let mut dispatch =
                dp::Dispatcher::new(&m, RunId::parse("mcp-run").unwrap(), Journal::default())
                    .unwrap();
            dispatch
                .replace_permissions(
                    0,
                    vec![dp::ScopedRule {
                        scope: scope("chat"),
                        key: d.key.clone(),
                        action: d.action,
                        decision: Decision::Ask,
                    }],
                    3,
                )
                .unwrap();
            let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
            let snapshot = r.snapshot(1, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
            dispatch.begin_turn(&mut r, snapshot, 3).unwrap();
            let review = dispatch
                .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
                .unwrap();
            let approval = dispatch.confirm(&review, true, 3, 10).unwrap();
            let result = dispatch.execute(&mut m, &mut r, &b, approval, &mut adapter, || 4);
            assert_eq!(calls.get(), 1);
            if mode == 0 || mode == 7 {
                assert_eq!(
                    result.unwrap().outcome,
                    if mode == 7 {
                        i::Outcome::FailedClean
                    } else {
                        i::Outcome::Completed
                    }
                );
                assert!(!adapter.is_closed());
                assert_eq!(quarantines.get(), 0);
            } else {
                assert_eq!(result, Err(dp::Error::Transport));
                assert!(adapter.is_closed());
                assert_eq!(quarantines.get(), 1);
                assert!(dispatch.blocked());
                assert_eq!(dispatch.phase(), i::Phase::Unknown);
            }
        }
    }
    #[test]
    fn wrong_session_account_or_duplicate_catalog_rejected() {
        let (_, _, b, d) = fixture();
        let s = session(&b);
        let tool = mcp::Tool {
            key: d.key.clone(),
            schema_sha256: d.schema_sha256,
            output_schema: None,
            consumer_fields: vec![],
        };
        assert!(
            mcp::McpTransport::new(sdk(&s, 0), s.clone(), vec![tool.clone(), tool.clone()])
                .is_err()
        );
        let mut foreign = tool.clone();
        foreign.key.account = "other".into();
        assert!(mcp::McpTransport::new(sdk(&s, 0), s.clone(), vec![foreign]).is_err());
        let mut stale = s.clone();
        stale.incarnation = [8; 32];
        assert!(mcp::McpTransport::new(sdk(&s, 0), stale, vec![tool]).is_err());
    }
    #[test]
    fn projection_released_only_after_terminal_commit() {
        let (mut m, mut r, b, d) = fixture();
        let s = session(&b);
        let mut backend = sdk(&s, 0);
        backend.structured = true;
        let mut adapter=mcp::McpTransport::new(backend,s,vec![mcp::Tool {
            key:d.key.clone(),schema_sha256:d.schema_sha256,
            output_schema:Some(r#"{"type":"object","properties":{"count":{"type":"integer"},"name":{"type":"string"}},"required":["count","name"],"additionalProperties":false}"#.into()),
            consumer_fields:vec![mcp::FieldRule{name:"count".into(),kind:mcp::FieldKind::Integer{min:0,max:20}}]
        }]).unwrap();
        let mut dispatch =
            dp::Dispatcher::new(&m, RunId::parse("mcp-run").unwrap(), Journal::default()).unwrap();
        dispatch
            .replace_permissions(
                0,
                vec![dp::ScopedRule {
                    scope: scope("chat"),
                    key: d.key.clone(),
                    action: d.action,
                    decision: Decision::Ask,
                }],
                3,
            )
            .unwrap();
        let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
        let snapshot = r.snapshot(1, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
        dispatch.begin_turn(&mut r, snapshot, 3).unwrap();
        let review = dispatch
            .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
            .unwrap();
        let approval = dispatch.confirm(&review, true, 3, 10).unwrap();
        let done = dispatch
            .execute_with_result(
                &mut m,
                &mut r,
                &b,
                approval,
                &mut adapter,
                &dp::Cancellation::default(),
                || 4,
            )
            .unwrap();
        assert_eq!(done.audit.outcome, i::Outcome::Completed);
        assert!(dispatch.journal().pending.is_none());
        assert_eq!(dispatch.journal().terminal.borrow().len(), 1);
        let result = done.result.unwrap();
        assert_eq!(result.fields().get("count"), Some(&dp::Scalar::Integer(12)));
        assert_eq!(result.fields().len(), 1);
    }
    #[test]
    fn cancellation_before_dispatch_and_during_sdk_call() {
        for early in [true, false] {
            let (mut m, mut r, b, d) = fixture();
            let cancel = dp::Cancellation::default();
            let s = session(&b);
            let mut backend = sdk(&s, 0);
            backend.cancellation = Some(cancel.clone());
            let calls = backend.calls.clone();
            let quarantines = backend.quarantines.clone();
            let mut adapter = mcp::McpTransport::new(
                backend,
                s,
                vec![mcp::Tool {
                    key: d.key.clone(),
                    schema_sha256: d.schema_sha256,
                    output_schema: None,
                    consumer_fields: vec![],
                }],
            )
            .unwrap();
            let mut dispatch =
                dp::Dispatcher::new(&m, RunId::parse("mcp-run").unwrap(), Journal::default())
                    .unwrap();
            dispatch
                .replace_permissions(
                    0,
                    vec![dp::ScopedRule {
                        scope: scope("chat"),
                        key: d.key.clone(),
                        action: d.action,
                        decision: Decision::Ask,
                    }],
                    3,
                )
                .unwrap();
            let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
            let snapshot = r.snapshot(1, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
            dispatch.begin_turn(&mut r, snapshot, 3).unwrap();
            let review = dispatch
                .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
                .unwrap();
            let approval = dispatch.confirm(&review, true, 3, 10).unwrap();
            if early {
                cancel.cancel();
            }
            assert_eq!(
                dispatch.execute_cancellable(
                    &mut m,
                    &mut r,
                    &b,
                    approval,
                    &mut adapter,
                    &cancel,
                    || 4
                ),
                Err(dp::Error::Cancelled)
            );
            assert_eq!(calls.get(), usize::from(!early));
            assert_eq!(quarantines.get(), usize::from(!early));
            assert_eq!(dispatch.blocked(), !early);
        }
    }
    #[test]
    fn schema_mismatch_or_invalidated_session_never_sends() {
        for invalidated in [false, true] {
            let (mut m, mut r, b, d) = fixture();
            let s = session(&b);
            let backend = sdk(&s, 0);
            let calls = backend.calls.clone();
            let digest = if invalidated {
                d.schema_sha256
            } else {
                [9; 32]
            };
            let mut adapter = mcp::McpTransport::new(
                backend,
                s,
                vec![mcp::Tool {
                    key: d.key.clone(),
                    schema_sha256: digest,
                    output_schema: None,
                    consumer_fields: vec![],
                }],
            )
            .unwrap();
            if invalidated {
                adapter.invalidate();
            }
            let mut dispatch =
                dp::Dispatcher::new(&m, RunId::parse("mcp-run").unwrap(), Journal::default())
                    .unwrap();
            dispatch
                .replace_permissions(
                    0,
                    vec![dp::ScopedRule {
                        scope: scope("chat"),
                        key: d.key.clone(),
                        action: d.action,
                        decision: Decision::Ask,
                    }],
                    3,
                )
                .unwrap();
            let h = r.search("fixture", 1, 3).unwrap().remove(0).handle;
            let snapshot = r.snapshot(1, vec![(h, SCHEMA.into())], 1024, 3).unwrap();
            dispatch.begin_turn(&mut r, snapshot, 3).unwrap();
            let review = dispatch
                .prepare(&mut m, &mut r, &b, &d.key, r#"{"name":"x"}"#, 3, 20)
                .unwrap();
            let approval = dispatch.confirm(&review, true, 3, 10).unwrap();
            assert_eq!(
                dispatch.execute(&mut m, &mut r, &b, approval, &mut adapter, || 4),
                Err(dp::Error::Transport)
            );
            assert_eq!(calls.get(), 0);
            assert!(dispatch.blocked());
        }
    }
}
