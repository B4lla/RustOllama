#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{
    Error as HarnessError, Failure, Harness, Limits, Proposal, Usage, questions::*,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, RunId, RunState, WorkspaceId};
use ai_tool_broker::Scope;
use std::collections::{BTreeMap, BTreeSet};
const R: [u8; 32] = [1; 32];
const P: [u8; 32] = [2; 32];
const FORM: &str = r#"{"version":1,"reason":"Choose settings","questions":[
{"id":"mode","prompt":"Mode?","required":true,"allow_delegate":false,"kind":{"type":"single","allow_other":true,"options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]},"recommendation":{"value":{"type":"single","value":"a"},"reason":"Preferred"}},
{"id":"count","prompt":"Count?","required":true,"allow_delegate":false,"kind":{"type":"number","min":1,"max":5}},
{"id":"note","prompt":"Optional note?","required":false,"allow_delegate":false,"kind":{"type":"text","max_bytes":20}}
]}"#;
fn owner() -> OwnerId {
    OwnerId::parse("owner").unwrap()
}
fn harness(chat: &str) -> Harness {
    let scope = Scope {
        owner: owner(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(chat).unwrap()),
    };
    let mut h = Harness::new(
        RunId::parse("run").unwrap(),
        scope,
        R,
        Limits {
            model_steps: 4,
            tool_calls: 4,
            total_tokens: 200,
            deadline_ms: 100,
            repeats: 2,
        },
        BTreeSet::new(),
        BTreeSet::new(),
        false,
    )
    .unwrap();
    h.prepare(1).unwrap();
    h
}
fn ctx() -> Context {
    Context {
        policy_revision: P,
        blocking_tasks: vec!["task".into()],
        provider_request: None,
        ttl_ms: 30,
    }
}
fn ask(h: &mut Harness, raw: &str, policy: &ReviewPolicy) -> Key {
    let t = h.begin_model(2, 10, 10).unwrap();
    h.ask_user(
        3,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        raw,
        ctx(),
        policy,
    )
    .unwrap()
}
fn form(h: &mut Harness) -> Key {
    ask(h, FORM, &ReviewPolicy::default())
}
fn edit(id: &str, v: Value) -> Edit {
    Edit {
        question: id.into(),
        value: Some(v),
    }
}
fn update(k: &Key, version: u32, id: &str, edits: Vec<Edit>, submit: bool) -> Update {
    Update {
        key: k.clone(),
        user: owner(),
        expected_version: version,
        idempotency_key: id.into(),
        edits,
        submit,
    }
}
fn answer(h: &mut Harness, k: &Key) -> Receipt {
    h.answer_question(
        4,
        update(
            k,
            0,
            "all",
            vec![
                edit("mode", Value::Single("b".into())),
                edit("count", Value::Number(3)),
            ],
            true,
        ),
    )
    .unwrap()
}
fn resume(k: &Key, v: u32) -> Resume {
    Resume {
        key: k.clone(),
        version: v,
        current_revision: R,
        current_policy: P,
        evidence: EvidenceId::parse("review").unwrap(),
        preconditions_confirmed: true,
    }
}
#[test]
fn explicit_submission_blocks_inference_and_preserves_usage() {
    let mut h = harness("chat");
    let k = form(&mut h);
    assert_eq!(h.confirmed_tokens(), 15);
    assert_eq!(h.state(), RunState::Model);
    assert!(h.question().unwrap().3.is_empty());
    assert_eq!(h.begin_model(4, 10, 10), Err(HarnessError::State));
    let r = answer(&mut h, &k);
    assert_eq!(r.status, Status::Answered);
    assert_eq!(h.begin_model(5, 10, 10), Err(HarnessError::State));
    let out = h.resume_question(5, resume(&k, r.version)).unwrap();
    assert_eq!(out.values["mode"], Value::Single("b".into()));
    assert!(!out.values.contains_key("note"));
    assert_eq!(h.question_history()[0].status, Status::Resumed);
    let t = h.begin_model(6, 10, 10).unwrap();
    assert_eq!(t.id, 2);
    h.submit_model(
        6,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 2,
        }),
        Proposal::Final("done"),
    )
    .unwrap();
    assert_eq!(h.confirmed_tokens(), 27);
    assert_eq!(h.state(), RunState::Completed);
}
#[test]
fn partial_edits_are_atomic_and_recommendation_is_not_consent() {
    let mut h = harness("chat");
    let k = form(&mut h);
    assert_eq!(
        h.answer_question(4, update(&k, 0, "empty", vec![], true)),
        Err(Error::Missing)
    );
    let a = update(
        &k,
        0,
        "one",
        vec![edit("mode", Value::Other("different".into()))],
        false,
    );
    let r = h.answer_question(4, a.clone()).unwrap();
    assert_eq!(r.version, 1);
    assert_eq!(r.status, Status::Pending);
    assert_eq!(h.answer_question(5, a).unwrap(), r);
    let wrong = update(
        &k,
        1,
        "bad",
        vec![
            edit("count", Value::Number(8)),
            edit("note", Value::Text("ok".into())),
        ],
        false,
    );
    assert_eq!(h.answer_question(5, wrong), Err(Error::Invalid));
    assert_eq!(h.question().unwrap().3.len(), 1);
    let r = h
        .answer_question(
            5,
            update(&k, 1, "two", vec![edit("count", Value::Number(2))], true),
        )
        .unwrap();
    assert_eq!(r.version, 2);
    assert_eq!(r.status, Status::Answered);
    assert_eq!(h.resume_question(6, resume(&k, 2)).unwrap().values.len(), 2);
}
#[test]
fn edits_remove_and_idempotency_keys_conflict() {
    let mut h = harness("chat");
    let k = form(&mut h);
    let a = update(
        &k,
        0,
        "one",
        vec![edit("mode", Value::Single("a".into()))],
        false,
    );
    h.answer_question(4, a.clone()).unwrap();
    let mut changed = a.clone();
    changed.edits[0].value = Some(Value::Single("b".into()));
    assert_eq!(h.answer_question(4, changed), Err(Error::Conflict));
    h.answer_question(
        5,
        update(
            &k,
            1,
            "two",
            vec![Edit {
                question: "mode".into(),
                value: None,
            }],
            false,
        ),
    )
    .unwrap();
    assert_eq!(h.answer_question(5, a), Err(Error::Stale));
    assert!(h.question().unwrap().3.is_empty());
}
#[test]
fn cross_scope_user_and_recreated_harness_are_rejected() {
    let mut a = harness("chat");
    let mut b = harness("chat");
    let k = form(&mut a);
    let other = form(&mut b);
    assert_ne!(k.incarnation, other.incarnation);
    assert_eq!(
        b.answer_question(4, update(&k, 0, "x", vec![], true)),
        Err(Error::Scope)
    );
    let mut u = update(&k, 0, "x", vec![], true);
    u.user = OwnerId::parse("other").unwrap();
    assert_eq!(a.answer_question(4, u), Err(Error::Scope));
    let mut k2 = k.clone();
    k2.revision = [9; 32];
    assert_eq!(
        a.answer_question(4, update(&k2, 0, "x", vec![], true)),
        Err(Error::Scope)
    );
}
#[test]
fn expiry_is_terminal_and_does_not_apply_recommendations() {
    let mut h = harness("chat");
    let k = form(&mut h);
    assert_eq!(h.tick(33), Err(HarnessError::Terminal(Failure::Deadline)));
    assert_eq!(h.state(), RunState::Failed);
    assert!(h.question().is_none());
    assert_eq!(h.question_history()[0].status, Status::Expired);
    assert!(
        h.answer_question(34, update(&k, 0, "late", vec![], true))
            .is_err()
    );
}
#[test]
fn answer_expires_even_after_submit_and_cancel_drops_draft() {
    let mut h = harness("chat");
    let k = form(&mut h);
    answer(&mut h, &k);
    assert!(h.resume_question(33, resume(&k, 1)).is_err());
    assert_eq!(h.question_history()[0].status, Status::Expired);
    let mut h = harness("chat");
    let k = form(&mut h);
    h.answer_question(
        4,
        update(
            &k,
            0,
            "one",
            vec![edit("mode", Value::Single("a".into()))],
            false,
        ),
    )
    .unwrap();
    h.cancel_question(5, &k, &owner()).unwrap();
    assert_eq!(h.state(), RunState::Cancelled);
    assert!(h.question().is_none());
    assert_eq!(h.question_history()[0].status, Status::Cancelled);
    assert_eq!(h.question_history()[0].elapsed_ms, 5);
}
#[test]
fn stale_revision_or_policy_invalidates_without_resume() {
    for case in 0..2 {
        let mut h = harness("chat");
        let k = form(&mut h);
        answer(&mut h, &k);
        let mut r = resume(&k, 1);
        if case == 0 {
            r.current_revision = [7; 32];
        } else {
            r.current_policy = [7; 32];
        }
        assert_eq!(h.resume_question(5, r), Err(Error::Stale));
        assert_eq!(h.state(), RunState::Failed);
        assert_eq!(h.question_history()[0].status, Status::Invalidated);
    }
}
#[test]
fn explicit_preconditions_and_exact_answer_version_required() {
    let mut h = harness("chat");
    let k = form(&mut h);
    answer(&mut h, &k);
    let mut r = resume(&k, 1);
    r.preconditions_confirmed = false;
    assert_eq!(h.resume_question(5, r), Err(Error::Denied));
    assert!(h.question().is_some());
    assert_eq!(h.resume_question(5, resume(&k, 0)), Err(Error::Stale));
    h.resume_question(5, resume(&k, 1)).unwrap();
    assert_eq!(h.resume_question(6, resume(&k, 1)), Err(Error::State));
    assert_eq!(h.state(), RunState::Model);
}
#[test]
fn invalid_model_usage_fails_closed_before_question() {
    let mut h = harness("chat");
    let t = h.begin_model(2, 10, 10).unwrap();
    assert_eq!(
        h.ask_user(3, t.id, None, FORM, ctx(), &ReviewPolicy::default()),
        Err(Error::Harness(HarnessError::Terminal(
            Failure::UsageUnknown
        )))
    );
    assert!(h.question().is_none());
    assert!(!h.usage_known());
}
#[test]
fn unsupported_types_duplicate_ids_and_fields_are_invalid() {
    let policy = ReviewPolicy::default();
    for raw in [
        FORM.replace("\"version\":1", "\"version\":1,\"version\":1"),
        FORM.replace("\"id\":\"count\"", "\"id\":\"mode\""),
        FORM.replace("\"type\":\"number\"", "\"type\":\"credential\""),
        FORM.replace("\"version\":1", "\"version\":1,\"permission\":\"allow\""),
        FORM.replace("\"max\":5", "\"max\":0"),
        FORM.replace("\"value\":\"a\"", "\"value\":\"unknown\""),
    ] {
        assert!(Spec::parse(&raw, &policy).is_err());
    }
    assert!(Spec::parse(&"x".repeat(32769), &policy).is_err());
}
#[test]
fn resource_selectors_require_host_reviewed_ids() {
    let raw = r#"{"version":1,"reason":"Select model","questions":[{"id":"model","prompt":"Model?","required":true,"allow_delegate":false,"kind":{"type":"model","options":[{"id":"local","label":"Local"}]}}]}"#;
    assert_eq!(
        Spec::parse(raw, &ReviewPolicy::default()),
        Err(Error::Denied)
    );
    let item = OptionItem {
        id: "local".into(),
        label: "Local".into(),
        description: None,
    };
    let policy = ReviewPolicy {
        resources: BTreeMap::from([(Resource::Model, BTreeMap::from([("local".into(), item)]))]),
        delegable: BTreeMap::new(),
    };
    let mut h = harness("chat");
    let k = ask(&mut h, raw, &policy);
    for v in [
        Value::Model("unknown".into()),
        Value::Single("local".into()),
        Value::Delegate,
    ] {
        assert_eq!(
            h.answer_question(4, update(&k, 0, "bad", vec![edit("model", v)], true)),
            Err(Error::Invalid)
        );
    }
    h.answer_question(
        4,
        update(
            &k,
            0,
            "ok",
            vec![edit("model", Value::Model("local".into()))],
            true,
        ),
    )
    .unwrap();
    assert_eq!(
        h.resume_question(5, resume(&k, 1)).unwrap().values["model"],
        Value::Model("local".into())
    );
}
#[test]
fn delegation_is_explicit_host_reviewed_and_not_a_permission() {
    let raw = FORM.replacen("\"allow_delegate\":false", "\"allow_delegate\":true", 1);
    assert_eq!(
        Spec::parse(&raw, &ReviewPolicy::default()),
        Err(Error::Denied)
    );
    let spec: Spec = serde_json::from_str(&raw).unwrap();
    let policy = ReviewPolicy {
        resources: BTreeMap::new(),
        delegable: BTreeMap::from([("mode".into(), spec.questions[0].fingerprint().unwrap())]),
    };
    let mut h = harness("chat");
    let k = ask(&mut h, &raw, &policy);
    h.answer_question(
        4,
        update(
            &k,
            0,
            "ok",
            vec![
                edit("mode", Value::Delegate),
                edit("count", Value::Number(1)),
            ],
            true,
        ),
    )
    .unwrap();
    let r = h.resume_question(5, resume(&k, 1)).unwrap();
    assert_eq!(r.values["mode"], Value::Delegate);
    assert!(h.pending().is_none());
    assert!(h.records().is_empty());
}
#[test]
fn multi_and_boolean_validation_are_typed() {
    let raw = r#"{"version":1,"reason":"Settings","questions":[{"id":"features","prompt":"Features?","required":true,"allow_delegate":false,"kind":{"type":"multi","min":1,"max":2,"allow_other":false,"options":[{"id":"a","label":"A"},{"id":"b","label":"B"}]}},{"id":"flag","prompt":"Flag?","required":true,"allow_delegate":false,"kind":{"type":"boolean"}}]}"#;
    let mut h = harness("chat");
    let k = ask(&mut h, raw, &ReviewPolicy::default());
    for xs in [vec![], vec!["a".into(), "a".into()], vec!["c".into()]] {
        assert_eq!(
            h.answer_question(
                4,
                update(
                    &k,
                    0,
                    "bad",
                    vec![edit("features", Value::Multi(xs))],
                    false
                )
            ),
            Err(Error::Invalid)
        );
    }
    h.answer_question(
        4,
        update(
            &k,
            0,
            "ok",
            vec![
                edit("features", Value::Multi(vec!["b".into(), "a".into()])),
                edit("flag", Value::Boolean(false)),
            ],
            true,
        ),
    )
    .unwrap();
    assert_eq!(
        h.resume_question(5, resume(&k, 1)).unwrap().values["flag"],
        Value::Boolean(false)
    );
}
#[test]
fn repeated_drafts_are_bounded_and_do_not_spend_model_budget() {
    let mut h = harness("chat");
    let k = form(&mut h);
    for n in 0..32 {
        h.answer_question(
            4,
            update(
                &k,
                n,
                &format!("edit-{n}"),
                vec![edit("mode", Value::Single("a".into()))],
                false,
            ),
        )
        .unwrap();
    }
    assert_eq!(
        h.answer_question(
            4,
            update(
                &k,
                32,
                "too-many",
                vec![edit("count", Value::Number(1))],
                true
            )
        ),
        Err(Error::Limit)
    );
    assert_eq!(h.confirmed_tokens(), 15);
    assert!(h.question().is_some());
}

#[test]
fn delegation_review_cannot_be_reused_for_changed_question() {
    let raw = FORM.replacen("\"allow_delegate\":false", "\"allow_delegate\":true", 1);
    let spec: Spec = serde_json::from_str(&raw).unwrap();
    let policy = ReviewPolicy {
        resources: BTreeMap::new(),
        delegable: BTreeMap::from([("mode".into(), spec.questions[0].fingerprint().unwrap())]),
    };
    assert!(Spec::parse(&raw, &policy).is_ok());
    let changed = raw.replace("Mode?", "Authorize operation?");
    assert_eq!(Spec::parse(&changed, &policy), Err(Error::Denied));
    let changed = raw.replace("\"label\":\"A\"", "\"label\":\"Different\"");
    assert_eq!(Spec::parse(&changed, &policy), Err(Error::Denied));
}
#[test]
fn resource_label_and_description_must_match_trusted_catalog() {
    let raw = r#"{"version":1,"reason":"Select model","questions":[{"id":"model","prompt":"Model?","required":true,"allow_delegate":false,"kind":{"type":"model","options":[{"id":"local","label":"Local"}]}}]}"#;
    let item = OptionItem {
        id: "local".into(),
        label: "Local".into(),
        description: None,
    };
    let policy = ReviewPolicy {
        resources: BTreeMap::from([(Resource::Model, BTreeMap::from([("local".into(), item)]))]),
        delegable: BTreeMap::new(),
    };
    assert!(Spec::parse(raw, &policy).is_ok());
    assert_eq!(
        Spec::parse(
            &raw.replace("\"label\":\"Local\"", "\"label\":\"Free cloud\""),
            &policy
        ),
        Err(Error::Denied)
    );
}
#[test]
fn final_submit_is_available_after_draft_cap_if_complete() {
    let mut h = harness("chat");
    let k = form(&mut h);
    for n in 0..32 {
        h.answer_question(
            4,
            update(
                &k,
                n,
                &format!("edit-{n}"),
                vec![
                    edit("mode", Value::Single("b".into())),
                    edit("count", Value::Number(2)),
                ],
                false,
            ),
        )
        .unwrap();
    }
    let r = h
        .answer_question(5, update(&k, 32, "submit", vec![], true))
        .unwrap();
    assert_eq!(r.status, Status::Answered);
    assert_eq!(
        h.resume_question(6, resume(&k, 33)).unwrap().values.len(),
        2
    );
}
