#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{Harness, Limits, Usage, questions::*};
use ai_domain::{ConversationId, EvidenceId, OwnerId, RunId, WorkspaceId};
use ai_tool_broker::Scope;
use std::collections::BTreeSet;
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

use ai_agent_core::response_blocks as b;
fn context() -> b::Context {
    b::Context {
        scope: Scope {
            owner: owner(),
            workspace: WorkspaceId::parse("ws").unwrap(),
            project: None,
            conversation: Some(ConversationId::parse("chat").unwrap()),
        },
        run: RunId::parse("run").unwrap(),
        turn: 1,
        workspace_revision: R,
    }
}
fn key(id: &str, revision: u32) -> b::Key {
    b::Key {
        context: context(),
        block: id.into(),
        revision,
    }
}
fn store() -> b::Store {
    b::Store::new(context()).unwrap()
}
const METRIC: &str = r#"{"schema_version":1,"provenance":"example","evidence":[],"body":{"kind":"metric","payload":{"label":"Files","value":12,"unit":"items"}}}"#;
const CHECK: &str = r#"{"schema_version":1,"provenance":"proposal","evidence":[],"body":{"kind":"checklist","payload":{"items":[{"id":"a","label":"Review files"},{"id":"b","label":"Check tests"}]}}}"#;
#[test]
fn complete_typed_block_and_idempotent_event() {
    let mut s = store();
    let k = key("metric", 1);
    let r = s.ingest(k.clone(), "event", METRIC, &[], 1).unwrap();
    assert_eq!(r, b::Receipt::Accepted(k.clone()));
    assert_eq!(s.ingest(k.clone(), "event", METRIC, &[], 1).unwrap(), r);
    assert_eq!(s.events().len(), 2);
    assert_eq!(s.events()[0].kind, b::EventKind::Created);
    assert_eq!(s.ingest(k, "event", CHECK, &[], 1), Err(b::Error::Conflict));
    assert!(s.blocks().next().unwrap().fallback.contains("[example]"));
}
#[test]
fn rejected_update_preserves_previous_block_and_revision() {
    let mut s = store();
    s.ingest(key("metric", 1), "one", METRIC, &[], 1).unwrap();
    let raw = METRIC.replace(
        "\"unit\":\"items\"",
        "\"unit\":\"items\",\"on_click\":\"run\"",
    );
    let k = key("metric", 2);
    assert_eq!(
        s.ingest(k.clone(), "bad", &raw, &[], 2).unwrap(),
        b::Receipt::Rejected(b::Error::Schema)
    );
    assert_eq!(s.blocks().next().unwrap().key.revision, 1);
    assert_eq!(
        s.ingest(k.clone(), "good", METRIC, &[], 2).unwrap(),
        b::Receipt::Accepted(k)
    );
    assert_eq!(s.events().last().unwrap().kind, b::EventKind::Validated);
}
#[test]
fn rejects_partial_unknown_and_duplicate_fields_without_raw_fallback() {
    let mut s = store();
    for (i,raw) in ["{",r#"{"schema_version":1,"schema_version":1}"#,r#"{"schema_version":1,"provenance":"proposal","evidence":[],"body":{"kind":"question","payload":{}}}"#].iter().enumerate(){
        assert_eq!(s.ingest(key("x",1),&format!("bad-{i}"),raw,&[],1).unwrap(),b::Receipt::Rejected(b::Error::Schema));
    }
    assert_eq!(s.blocks().count(), 0);
}
#[test]
fn foreign_scope_or_out_of_order_revision_never_mutates() {
    let mut s = store();
    let mut k = key("x", 1);
    k.context.turn = 2;
    assert_eq!(s.ingest(k, "event", METRIC, &[], 1), Err(b::Error::Scope));
    assert_eq!(
        s.ingest(key("x", 2), "event", METRIC, &[], 1),
        Err(b::Error::Stale)
    );
    assert!(s.events().is_empty());
}
#[test]
fn measured_requires_exact_host_review_of_body_revision_and_scope() {
    let mut s = store();
    let raw = METRIC
        .replace("\"example\"", "\"measured\"")
        .replace("\"evidence\":[]", "\"evidence\":[\"ev\"]");
    let p = b::Proposal::parse(&raw).unwrap();
    let mut e = b::Evidence {
        id: EvidenceId::parse("ev").unwrap(),
        scope: context().scope,
        revision: R,
        reviewed_body: p.body.fingerprint().unwrap(),
        provenance: b::Provenance::Measured,
        observed_ms: 1,
    };
    assert_eq!(
        s.ingest(key("m", 1), "missing", &raw, &[], 2).unwrap(),
        b::Receipt::Rejected(b::Error::Reference)
    );
    e.reviewed_body = [9; 32];
    assert_eq!(
        s.ingest(key("m", 1), "wrong", &raw, &[e.clone()], 2)
            .unwrap(),
        b::Receipt::Rejected(b::Error::Reference)
    );
    e.reviewed_body = p.body.fingerprint().unwrap();
    e.observed_ms = 3;
    assert_eq!(
        s.ingest(key("m", 1), "future", &raw, &[e.clone()], 2)
            .unwrap(),
        b::Receipt::Rejected(b::Error::Reference)
    );
    e.observed_ms = 1;
    assert_eq!(
        s.ingest(key("m", 1), "good", &raw, &[e], 2).unwrap(),
        b::Receipt::Accepted(key("m", 1))
    );
}
#[test]
fn local_checklist_state_is_not_completion_and_resets_on_revision() {
    let mut s = store();
    let k = key("checks", 1);
    s.ingest(k.clone(), "one", CHECK, &[], 1).unwrap();
    s.check(&k, "a", true).unwrap();
    assert_eq!(s.checked(&k).unwrap(), vec!["a"]);
    assert!(
        s.blocks()
            .next()
            .unwrap()
            .fallback
            .contains("[ ] Review files")
    );
    let next = key("checks", 2);
    s.ingest(next.clone(), "two", CHECK, &[], 2).unwrap();
    assert_eq!(s.check(&k, "a", false), Err(b::Error::Stale));
    assert!(s.checked(&next).unwrap().is_empty());
}
#[test]
fn question_is_broker_owned_and_answered_state_is_not_interactive() {
    let mut h = harness("chat");
    let q = form(&mut h);
    let mut s = store();
    let k = key("q", 1);
    assert_eq!(
        s.attach_question(k.clone(), "q1", &h).unwrap(),
        b::Receipt::Accepted(k.clone())
    );
    assert!(s.question_active(&k, &h, 4).unwrap());
    assert_eq!(
        s.attach_question(key("duplicate", 1), "q2", &h),
        Err(b::Error::Conflict)
    );
    assert_eq!(
        s.ingest(key("q", 2), "overwrite", METRIC, &[], 3).unwrap(),
        b::Receipt::Rejected(b::Error::Question)
    );
    answer(&mut h, &q);
    assert!(!s.question_active(&k, &h, 4).unwrap());
}
#[test]
fn typed_table_sort_filter_and_missing_values() {
    use b::{Cell, Column, ColumnType, Row, Table};
    let t = Table {
        columns: vec![Column {
            id: "n".into(),
            label: "Count".into(),
            kind: ColumnType::Integer,
            unit: Some("items".into()),
        }],
        rows: vec![
            Row {
                id: "a".into(),
                cells: vec![Cell::Integer(9)],
            },
            Row {
                id: "b".into(),
                cells: vec![Cell::Unknown],
            },
            Row {
                id: "c".into(),
                cells: vec![Cell::Integer(2)],
            },
        ],
    };
    assert_eq!(t.view("n", false, None, 0, 10).unwrap(), vec![2, 0, 1]);
    assert_eq!(t.view("n", true, None, 0, 10).unwrap(), vec![0, 2, 1]);
    assert_eq!(t.view("n", true, Some("unknown"), 0, 10).unwrap(), vec![1]);
    let mut invalid = t.clone();
    invalid.rows[0].cells[0] = Cell::Text("9".into());
    assert_eq!(invalid.view("n", false, None, 0, 10), Err(b::Error::Schema));
}
#[test]
fn chart_gaps_are_not_zero_and_bar_has_zero_baseline() {
    use b::{Chart, ChartKind, Point, Series};
    let mut c = Chart {
        kind: ChartKind::Bar,
        unit: "ms".into(),
        series: vec![Series {
            id: "a".into(),
            label: "A".into(),
            points: vec![
                Point {
                    label: "one".into(),
                    value: Some(8),
                },
                Point {
                    label: "two".into(),
                    value: None,
                },
            ],
        }],
    };
    assert_eq!(c.domain(), Ok(Some((0, 8))));
    c.kind = ChartKind::Line;
    assert_eq!(c.domain(), Ok(Some((7, 9))));
    c.series[0].points[0].value = None;
    assert_eq!(c.domain(), Ok(None));
    let mut other = c.series[0].clone();
    other.id = "b".into();
    other.points[0].label = "different".into();
    c.series.push(other);
    assert_eq!(c.domain(), Err(b::Error::Schema));
}
fn diagram() -> b::diagram::Spec {
    use b::diagram::*;
    b::diagram::Spec {
        kind: b::diagram::Kind::Flow,
        direction: Direction::TopBottom,
        nodes: vec![
            Node {
                id: "a".into(),
                label: "Start".into(),
                group: None,
            },
            Node {
                id: "b".into(),
                label: "Work".into(),
                group: None,
            },
            Node {
                id: "c".into(),
                label: "End".into(),
                group: None,
            },
        ],
        edges: vec![
            Edge {
                from: "a".into(),
                to: "b".into(),
                label: None,
            },
            Edge {
                from: "b".into(),
                to: "c".into(),
                label: None,
            },
        ],
        groups: vec![],
    }
}
#[test]
fn deterministic_ranked_graph_and_cycle_fallback() {
    use b::diagram::*;
    let mut d = diagram();
    let first = d.layout().unwrap();
    assert_eq!(first.algorithm, Algorithm::RankedDag);
    assert!(first.nodes[0].rect.y < first.nodes[1].rect.y);
    d.nodes.reverse();
    d.edges.reverse();
    assert_eq!(d.layout().unwrap(), first);
    d.edges.push(Edge {
        from: "c".into(),
        to: "a".into(),
        label: Some("repeat".into()),
    });
    assert_eq!(d.layout().unwrap().algorithm, Algorithm::CyclicGrid);
    assert!(d.plain().contains("c -> a"));
}
#[test]
fn graph_references_limits_and_duplicate_edges_are_checked() {
    let mut d = diagram();
    d.edges[0].to = "missing".into();
    assert_eq!(d.layout(), Err(b::Error::Reference));
    d = diagram();
    d.edges.push(d.edges[0].clone());
    assert_eq!(d.layout(), Err(b::Error::Schema));
    d = diagram();
    d.nodes[0].group = Some("missing".into());
    assert_eq!(d.layout(), Err(b::Error::Reference));
    d = diagram();
    d.nodes = (0..201)
        .map(|i| b::diagram::Node {
            id: format!("n-{i}"),
            label: "node".into(),
            group: None,
        })
        .collect();
    assert_eq!(d.layout(), Err(b::Error::Bounds));
}
#[test]
fn markup_is_inert_plain_fallback_and_never_action() {
    let mut s = store();
    let raw = r#"{"schema_version":1,"provenance":"proposal","evidence":[],"body":{"kind":"markdown","payload":{"source":"<script>alert(1)</script>"}}}"#;
    s.ingest(key("text", 1), "text", raw, &[], 1).unwrap();
    assert!(
        s.blocks()
            .next()
            .unwrap()
            .fallback
            .contains("<script>alert(1)</script>")
    );
    assert_eq!(
        s.check(&key("text", 1), "script", true),
        Err(b::Error::Schema)
    );
}

#[test]
fn stream_assembles_split_utf8_before_publication() {
    use b::stream::Frame;
    let mut s = store();
    let k = key("stream", 1);
    let raw = METRIC.replace("Files", "Fichéros");
    let bytes = raw.as_bytes();
    let i = bytes.iter().position(|b| *b == 0xc3).unwrap() + 1;
    let mut f = Frame::new(k.clone(), "stream-event".into(), 1, 10).unwrap();
    f.push(2, 0, &bytes[..i]).unwrap();
    assert_eq!(s.blocks().count(), 0);
    f.push(3, 1, &bytes[i..]).unwrap();
    assert_eq!(f.finish(4, &mut s, &[]).unwrap(), b::Receipt::Accepted(k));
    assert!(s.blocks().next().unwrap().fallback.contains("Fichéros"));
}
#[test]
fn stream_poison_and_timeout_never_publish_prefix() {
    use b::stream::Frame;
    let mut s = store();
    let mut f = Frame::new(key("bad", 1), "bad".into(), 1, 10).unwrap();
    f.push(2, 0, b"{").unwrap();
    assert_eq!(f.push(3, 2, b"}"), Err(b::Error::Conflict));
    assert_eq!(
        f.finish(4, &mut s, &[]).unwrap(),
        b::Receipt::Rejected(b::Error::Conflict)
    );
    assert!(s.rejection_text("bad").is_some());
    let mut f = Frame::new(key("late", 1), "late".into(), 1, 5).unwrap();
    f.push(2, 0, METRIC.as_bytes()).unwrap();
    assert_eq!(
        f.finish(5, &mut s, &[]).unwrap(),
        b::Receipt::Rejected(b::Error::Stale)
    );
    assert_eq!(s.blocks().count(), 0);
}
#[test]
fn block_order_is_creation_order_even_after_update() {
    let mut s = store();
    s.ingest(key("z", 1), "first", METRIC, &[], 1).unwrap();
    s.ingest(key("a", 1), "second", METRIC, &[], 1).unwrap();
    s.ingest(key("z", 2), "update", METRIC, &[], 2).unwrap();
    assert_eq!(
        s.blocks().map(|b| b.key.block.as_str()).collect::<Vec<_>>(),
        vec!["z", "a"]
    );
}
fn insert_graph(s: &mut b::Store, d: b::diagram::Spec) -> b::Key {
    let p = b::Proposal {
        schema_version: 1,
        provenance: b::Provenance::Proposal,
        evidence: vec![],
        body: b::Body::Diagram(d),
    };
    let k = key("graph", 1);
    s.ingest(
        k.clone(),
        "graph",
        &serde_json::to_string(&p).unwrap(),
        &[],
        1,
    )
    .unwrap();
    k
}
#[test]
fn static_svg_escapes_all_markup_and_keeps_provenance() {
    let mut s = store();
    let mut d = diagram();
    d.nodes[0].label = "<script> & \"text\"".into();
    d.edges[0].label = Some("</text><image href='remote'>".into());
    let k = insert_graph(&mut s, d);
    let svg = s.diagram_svg(&k).unwrap();
    assert!(svg.starts_with("<svg xmlns="));
    assert!(svg.contains("proposal diagram"));
    assert!(svg.contains("&lt;script&gt;"));
    assert!(svg.contains("&amp;"));
    assert!(!svg.contains("<script"));
    assert!(!svg.contains("<image"));
    assert!(!svg.contains("<foreignObject"));
    assert_eq!(s.diagram_svg(&key("graph", 2)), Err(b::Error::Stale));
}
#[test]
fn diagram_source_is_revision_bound_not_a_filesystem_grant() {
    use b::diagram::{SourceRef, SourceState};
    let mut s = store();
    let k = insert_graph(&mut s, diagram());
    let mut link = SourceRef {
        key: k.clone(),
        body: s.blocks().next().unwrap().fingerprint,
        node: "a".into(),
        root: "root".into(),
        relative: "src/main.rs".into(),
        file_sha256: [7; 32],
        start_line: 1,
        end_line: 4,
        evidence: EvidenceId::parse("src-review").unwrap(),
    };
    assert_eq!(
        s.source(&k, &link, R, Some([7; 32]), false),
        Err(b::Error::Scope)
    );
    assert_eq!(
        s.source(&k, &link, R, Some([7; 32]), true),
        Ok(SourceState::Current)
    );
    assert_eq!(
        s.source(&k, &link, [9; 32], Some([7; 32]), true),
        Ok(SourceState::Stale)
    );
    assert_eq!(s.source(&k, &link, R, None, true), Ok(SourceState::Unknown));
    link.relative = "../outside".into();
    assert_eq!(
        s.source(&k, &link, R, Some([7; 32]), true),
        Err(b::Error::Reference)
    );
}
#[test]
fn question_projection_expires_without_displaying_an_active_form() {
    let mut h = harness("chat");
    form(&mut h);
    let mut s = store();
    let k = key("q", 1);
    s.attach_question(k.clone(), "q", &h).unwrap();
    assert!(s.question_active(&k, &h, 4).unwrap());
    assert!(!s.question_active(&k, &h, 33).unwrap());
}

#[test]
fn code_copy_is_literal_and_owner_revision_bound() {
    use b::consumer::CopyKind;
    let mut s = store();
    let k = key("code", 1);
    let raw = r#"{"schema_version":1,"provenance":"example","evidence":[],"body":{"kind":"code","payload":{"language":"rust","source":"fn main() {}\n"}}}"#;
    assert_eq!(
        s.ingest(k.clone(), "code", raw, &[], 1).unwrap(),
        b::Receipt::Accepted(k.clone())
    );
    assert_eq!(
        s.copy_payload(&k, &owner(), CopyKind::Code).unwrap(),
        "fn main() {}\n"
    );
    let other = OwnerId::parse("other").unwrap();
    assert_eq!(
        s.copy_payload(&k, &other, CopyKind::Code),
        Err(b::Error::Scope)
    );
    s.ingest(key("code", 2), "replace", METRIC, &[], 2).unwrap();
    assert_eq!(
        s.copy_payload(&k, &owner(), CopyKind::Code),
        Err(b::Error::Stale)
    );
}
#[test]
fn file_changes_are_preview_only_and_reject_bad_paths() {
    use b::consumer::CopyKind;
    let mut s = store();
    let k = key("diff", 1);
    let raw = r#"{"schema_version":1,"provenance":"proposal","evidence":[],"body":{"kind":"file_changes","payload":{"files":[{"path":"src/lib.rs","kind":"modified","lines":[{"kind":"removed","text":"old"},{"kind":"added","text":"new"}]}]}}}"#;
    assert_eq!(
        s.ingest(
            k.clone(),
            "bad",
            &raw.replace("src/lib.rs", "../lib.rs"),
            &[],
            1
        )
        .unwrap(),
        b::Receipt::Rejected(b::Error::Schema)
    );
    assert_eq!(
        s.ingest(k.clone(), "ok", raw, &[], 1).unwrap(),
        b::Receipt::Accepted(k.clone())
    );
    let copy = s.copy_payload(&k, &owner(), CopyKind::Plain).unwrap();
    assert!(copy.contains("not an applicable patch"));
    assert!(copy.contains("-old\n+new"));
    assert_eq!(
        s.copy_payload(&k, &owner(), CopyKind::Code),
        Err(b::Error::Schema)
    );
}
#[test]
fn native_question_consumer_uses_live_version_and_explicit_submit() {
    let mut h = harness("chat");
    form(&mut h);
    let mut s = store();
    let k = key("q", 1);
    s.attach_question(k.clone(), "q", &h).unwrap();
    let v = s.question_view(&k, &owner(), &h, 4).unwrap();
    assert!(v.interactive);
    assert!(v.values.is_empty());
    let other = OwnerId::parse("other").unwrap();
    assert_eq!(s.question_view(&k, &other, &h, 4), Err(b::Error::Scope));
    let edits = vec![
        edit("mode", Value::Single("b".into())),
        edit("count", Value::Number(3)),
    ];
    let receipt = s
        .edit_question(
            &k,
            &owner(),
            &mut h,
            4,
            v.version,
            "submit".into(),
            edits.clone(),
            true,
        )
        .unwrap();
    assert_eq!(receipt.status, Status::Answered);
    assert_eq!(
        s.edit_question(
            &k,
            &owner(),
            &mut h,
            4,
            v.version,
            "submit".into(),
            edits,
            true
        )
        .unwrap(),
        receipt
    );
    assert!(!s.question_view(&k, &owner(), &h, 4).unwrap().interactive);
    assert_eq!(
        s.copy_payload(&k, &owner(), b::consumer::CopyKind::Plain),
        Err(b::Error::Schema)
    );
}
#[test]
fn tool_history_is_scope_and_revision_bound() {
    let h = harness("chat");
    assert!(
        b::consumer::tool_history(&context(), &owner(), &h)
            .unwrap()
            .is_empty()
    );
    let mut wrong = context();
    wrong.workspace_revision = [3; 32];
    assert!(matches!(
        b::consumer::tool_history(&wrong, &owner(), &h),
        Err(b::Error::Scope)
    ));
}

#[test]
fn conversation_flow_keeps_turn_order_and_resumes_once() {
    use b::conversation::Conversation;
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    let t = h.begin_model(2, 10, 10).unwrap();
    let a = c
        .ingest(&h, &owner(), 2, 1, "metric", 1, "m", METRIC, &[])
        .unwrap();
    assert_eq!(a, b::Receipt::Accepted(key("metric", 1)));
    h.ask_user(
        3,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        FORM,
        ctx(),
        &ReviewPolicy::default(),
    )
    .unwrap();
    assert_eq!(
        c.ingest(&h, &owner(), 3, 1, "late", 1, "late", METRIC, &[]),
        Err(b::Error::Stale)
    );
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("question rejected"),
    };
    let v = c.question(&q, &owner(), &h, 3).unwrap();
    let r = c
        .answer(
            &q,
            &owner(),
            &mut h,
            4,
            v.version,
            "submit".into(),
            vec![
                edit("mode", Value::Single("b".into())),
                edit("count", Value::Number(3)),
            ],
            true,
        )
        .unwrap();
    let e = EvidenceId::parse("resume").unwrap();
    assert!(
        c.resume(&q, &owner(), &mut h, 5, r.version, P, e.clone(), false)
            .is_err()
    );
    let response = c
        .resume(&q, &owner(), &mut h, 5, r.version, P, e.clone(), true)
        .unwrap();
    assert_eq!(response.values.get("count"), Some(&Value::Number(3)));
    assert!(
        c.resume(&q, &owner(), &mut h, 5, r.version, P, e, true)
            .is_err()
    );
    assert!(c.question(&q, &owner(), &h, 5).is_err());
    h.begin_model(6, 10, 10).unwrap();
    assert_eq!(
        c.ingest(&h, &owner(), 6, 1, "late", 1, "late", METRIC, &[]),
        Err(b::Error::Stale)
    );
    c.ingest(&h, &owner(), 6, 2, "metric", 1, "m", METRIC, &[])
        .unwrap();
    let blocks = c.blocks(&owner(), 0, 2).unwrap();
    assert_eq!(
        blocks
            .iter()
            .map(|b| b.key.context.turn)
            .collect::<Vec<_>>(),
        vec![1, 1, 2]
    );
    assert_eq!(c.blocks(&owner(), 1, 1).unwrap().len(), 1);
}
#[test]
fn conversation_rejects_foreign_harness_and_owner() {
    use b::conversation::Conversation;
    let mut h = harness("chat");
    h.begin_model(2, 10, 10).unwrap();
    let mut c = Conversation::new(&h).unwrap();
    let other = OwnerId::parse("other").unwrap();
    assert_eq!(
        c.ingest(&h, &other, 2, 1, "x", 1, "x", METRIC, &[]),
        Err(b::Error::Scope)
    );
    let mut foreign = harness("other");
    foreign.begin_model(2, 10, 10).unwrap();
    assert_eq!(
        c.ingest(&foreign, &owner(), 2, 1, "x", 1, "x", METRIC, &[]),
        Err(b::Error::Scope)
    );
    assert!(matches!(c.blocks(&other, 0, 1), Err(b::Error::Scope)));
    assert!(c.blocks(&owner(), 0, 1).unwrap().is_empty());
}
#[test]
fn conversation_checklist_actions_are_revision_bound() {
    use b::conversation::Conversation;
    let mut h = harness("chat");
    h.begin_model(2, 10, 10).unwrap();
    let mut c = Conversation::new(&h).unwrap();
    c.ingest(&h, &owner(), 2, 1, "checks", 1, "one", CHECK, &[])
        .unwrap();
    let k = key("checks", 1);
    c.check(&k, &owner(), "a", true).unwrap();
    assert_eq!(c.checked(&k, &owner()).unwrap(), vec!["a"]);
    c.ingest(&h, &owner(), 2, 1, "checks", 2, "two", CHECK, &[])
        .unwrap();
    assert_eq!(c.check(&k, &owner(), "a", false), Err(b::Error::Stale));
    assert!(c.checked(&key("checks", 2), &owner()).unwrap().is_empty());
}

#[test]
fn historical_archive_is_scoped_read_only_and_excludes_answers() {
    use b::{
        archive::{Archive, HistoricalContent},
        conversation::Conversation,
    };
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    let t = h.begin_model(2, 10, 10).unwrap();
    c.ingest(&h, &owner(), 2, t.id, "metric", 1, "m", METRIC, &[])
        .unwrap();
    h.ask_user(
        3,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        FORM,
        ctx(),
        &ReviewPolicy::default(),
    )
    .unwrap();
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("rejected"),
    };
    c.answer(
        &q,
        &owner(),
        &mut h,
        4,
        0,
        "submit".into(),
        vec![
            edit("mode", Value::Single("b".into())),
            edit("count", Value::Number(3)),
            edit("note", Value::Text("private-answer".into())),
        ],
        true,
    )
    .unwrap();
    let export = c.export_history(&owner()).unwrap();
    assert!(
        !std::str::from_utf8(&export.bytes)
            .unwrap()
            .contains("private-answer")
    );
    let ctx = context();
    let history =
        Archive::decode(&export.bytes, export.digest, &ctx.scope, &ctx.run, &owner()).unwrap();
    assert_eq!(history.len(), 2);
    assert!(
        history.page(0, 1).unwrap()[0]
            .literal()
            .contains("not reverified")
    );
    let question = &history.page(1, 1).unwrap()[0];
    assert!(matches!(
        &question.content,
        HistoricalContent::Question { .. }
    ));
    assert!(question.literal().contains("not interactive"));
    assert!(history.page(2, 1).unwrap().is_empty());
    assert!(matches!(history.page(0, 129), Err(b::Error::Bounds)));
    let mut other = ctx.scope.clone();
    other.conversation = Some(ConversationId::parse("other").unwrap());
    assert!(matches!(
        Archive::decode(&export.bytes, export.digest, &other, &ctx.run, &owner()),
        Err(b::Error::Scope)
    ));
    let foreign = OwnerId::parse("other").unwrap();
    assert!(matches!(c.export_history(&foreign), Err(b::Error::Scope)));
    assert!(matches!(
        Archive::decode(&export.bytes, export.digest, &ctx.scope, &ctx.run, &foreign),
        Err(b::Error::Scope)
    ));
    let mut corrupt = export.bytes.clone();
    corrupt.push(b' ');
    assert!(matches!(
        Archive::decode(&corrupt, export.digest, &ctx.scope, &ctx.run, &owner()),
        Err(b::Error::Reference)
    ));
}

fn tool_harness() -> Harness {
    use ai_agent_core::tools::ToolKind;
    let mut h = Harness::new(
        context().run,
        context().scope,
        R,
        Limits {
            model_steps: 4,
            tool_calls: 4,
            total_tokens: 200,
            deadline_ms: 100,
            repeats: 2,
        },
        BTreeSet::from([ToolKind::Read]),
        BTreeSet::new(),
        false,
    )
    .unwrap();
    h.prepare(1).unwrap();
    let t = h.begin_model(2, 10, 10).unwrap();
    h.submit_model(
        3,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        ai_agent_core::Proposal::Tool(
            r#"{"tool":"read","arguments":{"path":"src/lib.rs","start_line":1,"lines":2}}"#,
        ),
    )
    .unwrap();
    h
}
#[test]
fn tool_card_tracks_request_approval_running_and_verified_observation() {
    use ai_tool_broker::{Action, Decision, Policy, Rule};
    use b::consumer::{ToolStatus, tool_page};
    let mut h = tool_harness();
    let status = |h: &Harness| tool_page(&context(), &owner(), h, 0, 1).unwrap()[0].status;
    assert_eq!(status(&h), ToolStatus::Requested);
    let policy = Policy::new(vec![Rule {
        scope: context().scope,
        action: Action::Read,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    h.evaluate(4, &policy).unwrap();
    assert_eq!(status(&h), ToolStatus::AwaitingApproval);
    let approval = policy.approve(h.pending().unwrap().1, 4, 50).unwrap();
    let ticket = h.authorize(5, 5, &policy, Some(approval)).unwrap();
    assert_eq!(status(&h), ToolStatus::AuthorizedRunning);
    let ev = EvidenceId::parse("ev").unwrap();
    h.observe(
        6,
        ticket,
        ai_agent_core::Observation {
            outcome: ai_agent_core::Outcome::Success,
            revision: R,
            evidence: Some(ev.clone()),
        },
    )
    .unwrap();
    let ctx = context();
    let user = owner();
    let page = tool_page(&ctx, &user, &h, 0, 1).unwrap();
    assert_eq!(page[0].status, ToolStatus::ObservedSuccess);
    assert_eq!(page[0].evidence, Some(ev));
    assert_eq!(page[0].started_ms, Some(5));
    assert_eq!(page[0].updated_ms, 6);
    assert!(tool_page(&ctx, &user, &h, 1, 1).unwrap().is_empty());
}
#[test]
fn tool_card_failure_cancellation_and_foreign_scope() {
    use ai_tool_broker::{Action, Decision, Policy, Rule};
    use b::consumer::{ToolStatus, tool_page};
    let ctx = context();
    let user = owner();
    let mut denied = tool_harness();
    assert!(denied.evaluate(4, &Policy::default()).is_err());
    let card = tool_page(&ctx, &user, &denied, 0, 1).unwrap()[0];
    assert_eq!(card.status, ToolStatus::Failed);
    assert_eq!(card.failure, Some(ai_agent_core::Failure::Denied));
    assert!(card.evidence.is_none());
    assert!(!card.reconciliation_required);
    let mut h = tool_harness();
    let policy = Policy::new(vec![Rule {
        scope: ctx.scope.clone(),
        action: Action::Read,
        decision: Decision::Allow,
        fingerprint: None,
    }]);
    let _ticket = h.authorize(5, 5, &policy, None).unwrap();
    h.cancel(6).unwrap();
    let card = tool_page(&ctx, &user, &h, 0, 1).unwrap()[0];
    assert_eq!(card.status, ToolStatus::Cancelled);
    assert!(card.reconciliation_required);
    assert!(matches!(
        tool_page(&ctx, &OwnerId::parse("other").unwrap(), &h, 0, 1),
        Err(b::Error::Scope)
    ));
}

#[test]
fn conversation_stream_is_bound_to_original_turn_and_publishes_only_complete_frame() {
    use b::conversation::Conversation;
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    let t = h.begin_model(2, 10, 10).unwrap();
    c.begin_frame(&h, &owner(), 2, t.id, "metric", 1, "frame", 20)
        .unwrap();
    assert_eq!(
        c.begin_frame(&h, &owner(), 2, t.id, "other", 1, "second", 20),
        Err(b::Error::Conflict)
    );
    let bytes = METRIC.as_bytes();
    assert_eq!(
        c.push_frame(&h, &owner(), 3, t.id, "wrong", 0, &bytes[..10]),
        Err(b::Error::Stale)
    );
    c.push_frame(&h, &owner(), 3, t.id, "frame", 0, &bytes[..10])
        .unwrap();
    assert!(c.blocks(&owner(), 0, 1).unwrap().is_empty());
    c.push_frame(&h, &owner(), 4, t.id, "frame", 1, &bytes[10..])
        .unwrap();
    assert_eq!(
        c.finish_frame(&h, &owner(), 4, t.id, "frame", &[]).unwrap(),
        b::Receipt::Accepted(key("metric", 1))
    );
    c.begin_frame(&h, &owner(), 4, t.id, "late", 1, "late", 20)
        .unwrap();
    h.ask_user(
        5,
        t.id,
        Some(Usage {
            prompt_tokens: 10,
            output_tokens: 5,
        }),
        FORM,
        ctx(),
        &ReviewPolicy::default(),
    )
    .unwrap();
    assert_eq!(
        c.finish_frame(&h, &owner(), 5, t.id, "late", &[]),
        Err(b::Error::Stale)
    );
    assert_eq!(c.blocks(&owner(), 0, 1).unwrap().len(), 1);
}
#[test]
fn presentation_page_includes_tool_only_turn_and_historical_form() {
    use b::{conversation::Conversation, presentation::FormState};
    let mut tool = tool_harness();
    let c = Conversation::new(&tool).unwrap();
    assert_eq!(
        c.page(&owner(), &tool, 3, 0, 1).unwrap().turns[0]
            .tools
            .len(),
        1
    );
    tool.cancel(4).unwrap();
    assert!(
        c.page(&owner(), &tool, 4, 0, 1).unwrap().turns[0]
            .blocks
            .is_empty()
    );
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    form(&mut h);
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("rejected"),
    };
    let user = owner();
    {
        let p = c.page(&user, &h, 4, 0, 1).unwrap();
        assert!(matches!(&p.turns[0].blocks[0].form,Some(FormState::Live(v)) if v.interactive));
    }
    c.cancel_form(&q, &user, &mut h, 5).unwrap();
    let p = c.page(&user, &h, 5, 0, 1).unwrap();
    assert!(matches!(
        &p.turns[0].blocks[0].form,
        Some(FormState::Historical {
            status: Some(Status::Cancelled),
            ..
        })
    ));
    assert!(p.next_after.is_none());
}
#[test]
fn copy_action_calls_host_only_after_scope_and_revision_validation() {
    use b::{
        consumer::CopyKind,
        conversation::Conversation,
        presentation::{Clipboard, CopyError},
    };
    #[derive(Default)]
    struct Sink {
        writes: Vec<String>,
    }
    impl Clipboard for Sink {
        fn write_text(&mut self, s: &str) -> Result<(), CopyError> {
            self.writes.push(s.into());
            Ok(())
        }
    }
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    h.begin_model(2, 10, 10).unwrap();
    c.ingest(&h, &owner(), 2, 1, "metric", 1, "m", METRIC, &[])
        .unwrap();
    let mut sink = Sink::default();
    let k = key("metric", 1);
    assert_eq!(
        c.copy_to(
            &k,
            &OwnerId::parse("other").unwrap(),
            CopyKind::Plain,
            &mut sink
        ),
        Err(CopyError::Block(b::Error::Scope))
    );
    assert!(sink.writes.is_empty());
    c.copy_to(&k, &owner(), CopyKind::Plain, &mut sink).unwrap();
    assert_eq!(sink.writes.len(), 1);
    c.ingest(&h, &owner(), 2, 1, "metric", 2, "m2", METRIC, &[])
        .unwrap();
    assert_eq!(
        c.copy_to(&k, &owner(), CopyKind::Plain, &mut sink),
        Err(CopyError::Block(b::Error::Stale))
    );
    assert_eq!(sink.writes.len(), 1);
}

fn answered_conversation() -> (Harness, b::conversation::Conversation, b::Key) {
    let mut h = harness("chat");
    let mut c = b::conversation::Conversation::new(&h).unwrap();
    form(&mut h);
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("rejected"),
    };
    c.bind_answer_route(&q, &owner(), &h, 3, delivery_route())
        .unwrap();
    c.answer(
        &q,
        &owner(),
        &mut h,
        4,
        0,
        "submit".into(),
        vec![
            edit("mode", Value::Single("b".into())),
            edit("count", Value::Number(3)),
        ],
        true,
    )
    .unwrap();
    (h, c, q)
}
fn delivery_route() -> b::delivery::Route {
    let ctx = context();
    b::delivery::Route {
        scope: ctx.scope,
        run: ctx.run,
        binding: [7; 32],
        policy_revision: P,
        valid_until_ms: 25,
    }
}
struct TestAnswerTransport {
    route: b::delivery::Route,
    outcome: b::delivery::Outcome,
    calls: usize,
    payload: Vec<u8>,
}
impl b::delivery::AnswerTransport for TestAnswerTransport {
    fn live_route(&self) -> Option<b::delivery::Route> {
        Some(self.route.clone())
    }
    fn submit(&mut self, p: &b::delivery::AnswerPacket) -> b::delivery::Outcome {
        self.calls += 1;
        self.payload = p.payload().to_vec();
        assert_eq!(p.deadline_ms(), 25);
        self.outcome.clone()
    }
}
#[test]
fn answer_delivery_is_bound_to_route_and_consumes_only_once() {
    use b::delivery::{DeliveryError, Outcome, Status};
    let (mut h, mut c, q) = answered_conversation();
    let route = delivery_route();
    let mut wrong = route.clone();
    wrong.binding = [8; 32];
    let mut t = TestAnswerTransport {
        route: wrong,
        outcome: Outcome::Accepted {
            observed_ms: 6,
            evidence: EvidenceId::parse("ack").unwrap(),
        },
        calls: 0,
        payload: vec![],
    };
    let ev = EvidenceId::parse("resume").unwrap();
    assert_eq!(
        c.deliver_answer(&q, &owner(), &mut h, 5, 1, &route, ev.clone(), true, &mut t),
        Err(DeliveryError::Route)
    );
    assert_eq!(t.calls, 0);
    assert!(h.question().is_some());
    let switched = t.route.clone();
    assert_eq!(
        c.deliver_answer(
            &q,
            &owner(),
            &mut h,
            5,
            1,
            &switched,
            ev.clone(),
            true,
            &mut t
        ),
        Err(DeliveryError::Route)
    );
    assert_eq!(t.calls, 0);
    t.route = route.clone();
    let receipt = c
        .deliver_answer(&q, &owner(), &mut h, 5, 1, &route, ev.clone(), true, &mut t)
        .unwrap();
    assert_eq!(receipt.status, Status::Accepted);
    assert_eq!(t.calls, 1);
    assert_eq!(c.delivery_receipt(&q, &owner()).unwrap(), Some(&receipt));
    let payload: serde_json::Value = serde_json::from_slice(&t.payload).unwrap();
    assert_eq!(payload["answers"]["count"]["value"], 3);
    assert!(payload.get("policy_revision").is_none());
    assert!(
        c.deliver_answer(&q, &owner(), &mut h, 6, 1, &route, ev, true, &mut t)
            .is_err()
    );
    assert_eq!(t.calls, 1);
    assert!(!h.delivery_in_progress());
    h.begin_model(7, 10, 10).unwrap();
}
#[test]
fn ambiguous_answer_delivery_cannot_resume_or_retry() {
    use b::delivery::{Outcome, Status};
    let (mut h, mut c, q) = answered_conversation();
    let route = delivery_route();
    let mut t = TestAnswerTransport {
        route: route.clone(),
        outcome: Outcome::Unknown { observed_ms: 6 },
        calls: 0,
        payload: vec![],
    };
    let ev = EvidenceId::parse("resume").unwrap();
    let receipt = c
        .deliver_answer(&q, &owner(), &mut h, 5, 1, &route, ev.clone(), true, &mut t)
        .unwrap();
    assert_eq!(receipt.status, Status::Unknown);
    assert!(receipt.evidence.is_none());
    assert!(h.needs_reconciliation());
    assert_eq!(h.state(), ai_domain::RunState::Cancelled);
    assert!(h.begin_model(7, 10, 10).is_err());
    assert!(
        c.deliver_answer(&q, &owner(), &mut h, 7, 1, &route, ev, true, &mut t)
            .is_err()
    );
    assert_eq!(t.calls, 1);
}
#[test]
fn stale_acknowledgement_is_unknown_even_if_adapter_reports_success() {
    use b::delivery::{Outcome, Status};
    let (mut h, mut c, q) = answered_conversation();
    let route = delivery_route();
    let mut t = TestAnswerTransport {
        route: route.clone(),
        outcome: Outcome::Accepted {
            observed_ms: 25,
            evidence: EvidenceId::parse("ack").unwrap(),
        },
        calls: 0,
        payload: vec![],
    };
    let receipt = c
        .deliver_answer(
            &q,
            &owner(),
            &mut h,
            5,
            1,
            &route,
            EvidenceId::parse("resume").unwrap(),
            true,
            &mut t,
        )
        .unwrap();
    assert_eq!(receipt.status, Status::Unknown);
    assert!(receipt.evidence.is_none());
    assert!(h.needs_reconciliation());
    assert_eq!(h.state(), ai_domain::RunState::Cancelled);
}

#[test]
fn route_is_immutable_and_direct_resume_cannot_bypass_bound_delivery() {
    use b::{conversation::Conversation, delivery::DeliveryError};
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    form(&mut h);
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("rejected"),
    };
    let route = delivery_route();
    c.bind_answer_route(&q, &owner(), &h, 3, route.clone())
        .unwrap();
    c.bind_answer_route(&q, &owner(), &h, 3, route.clone())
        .unwrap();
    let mut switched = route.clone();
    switched.binding = [9; 32];
    assert_eq!(
        c.bind_answer_route(&q, &owner(), &h, 3, switched),
        Err(DeliveryError::Route)
    );
    c.answer(
        &q,
        &owner(),
        &mut h,
        4,
        0,
        "submit".into(),
        vec![
            edit("mode", Value::Single("b".into())),
            edit("count", Value::Number(3)),
        ],
        true,
    )
    .unwrap();
    assert_eq!(
        c.bind_answer_route(&q, &owner(), &h, 4, route),
        Err(DeliveryError::State)
    );
    assert!(matches!(
        c.resume(
            &q,
            &owner(),
            &mut h,
            5,
            1,
            P,
            EvidenceId::parse("resume").unwrap(),
            true
        ),
        Err(b::consumer::AnswerError::Block(b::Error::Conflict))
    ));
    assert!(h.question().is_some());
}

fn client_call(
    client: &b::client::ClientSession,
    c: &mut b::conversation::Conversation,
    h: &mut Harness,
    now: u64,
    action: serde_json::Value,
) -> serde_json::Value {
    let request = serde_json::json!({"version":1,"request":"test","action":action});
    let raw = serde_json::to_vec(&request).unwrap();
    serde_json::from_slice(&client.dispatch(c, h, now, &raw).unwrap()).unwrap()
}
#[test]
fn client_wire_roundtrip_form_and_historical_privacy() {
    use b::{client::ClientSession, conversation::Conversation};
    use serde_json::json;
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    form(&mut h);
    let q = match c.attach_question(&h, &owner(), 3, "form", "q").unwrap() {
        b::Receipt::Accepted(k) => k,
        _ => panic!("rejected"),
    };
    let client = ClientSession::new(&c, &h, &owner()).unwrap();
    let list = client_call(
        &client,
        &mut c,
        &mut h,
        3,
        json!({"op":"list","after_turn":0,"limit":1}),
    );
    let target = list["data"]["turns"][0]["blocks"][0].clone();
    let view = client_call(
        &client,
        &mut c,
        &mut h,
        3,
        json!({"op":"get","target":target.clone()}),
    );
    assert_eq!(view["data"]["content"]["interactive"], true);
    let response = client_call(
        &client,
        &mut c,
        &mut h,
        4,
        json!({"op":"edit_form","target":target.clone(),
        "version":0,"event":"edit","edits":[{"question":"mode","value":{"type":"single","value":"b"}},
        {"question":"count","value":{"type":"number","value":3}},
        {"question":"note","value":{"type":"text","value":"private-answer"}}],"submit":true}),
    );
    assert_eq!(response["data"]["status"], "answered");
    let stale = client_call(
        &client,
        &mut c,
        &mut h,
        4,
        json!({"op":"cancel_form","target":target.clone(),"version":0}),
    );
    assert_eq!(stale["error"], "stale");
    c.resume(
        &q,
        &owner(),
        &mut h,
        5,
        1,
        P,
        EvidenceId::parse("resume").unwrap(),
        true,
    )
    .unwrap();
    let history = client_call(
        &client,
        &mut c,
        &mut h,
        5,
        json!({"op":"get","target":target}),
    );
    assert_eq!(history["data"]["content"]["status"], "resumed");
    assert_eq!(history["data"]["content"]["interactive"], false);
    assert!(history["data"]["content"]["values"].is_null());
    assert!(!history.to_string().contains("private-answer"));
}
#[test]
fn client_wire_rejects_identity_claims_stale_targets_and_wrong_session() {
    use b::{
        client::{ClientSession, WireError},
        conversation::Conversation,
    };
    use serde_json::json;
    let mut h = harness("chat");
    let mut c = Conversation::new(&h).unwrap();
    h.begin_model(2, 10, 10).unwrap();
    c.ingest(&h, &owner(), 2, 1, "metric", 1, "m", METRIC, &[])
        .unwrap();
    let client = ClientSession::new(&c, &h, &owner()).unwrap();
    let list = client_call(
        &client,
        &mut c,
        &mut h,
        2,
        json!({"op":"list","after_turn":0,"limit":1}),
    );
    let target = list["data"]["turns"][0]["blocks"][0].clone();
    let copy = client_call(
        &client,
        &mut c,
        &mut h,
        2,
        json!({"op":"copy","target":target.clone(),"code":false}),
    );
    assert_eq!(copy["ok"], true);
    c.ingest(&h, &owner(), 2, 1, "metric", 2, "m2", METRIC, &[])
        .unwrap();
    let stale = client_call(
        &client,
        &mut c,
        &mut h,
        2,
        json!({"op":"copy","target":target,"code":false}),
    );
    assert_eq!(stale["error"], "stale");
    let claim=br#"{"version":1,"request":"test","owner":"owner","action":{"op":"list","after_turn":0,"limit":1}}"#;
    assert_eq!(
        client.dispatch(&mut c, &mut h, 2, claim),
        Err(WireError::Invalid)
    );
    let mut foreign = harness("other");
    let mut foreign_c = Conversation::new(&foreign).unwrap();
    assert_eq!(
        client.dispatch(&mut foreign_c, &mut foreign, 2, b"{}"),
        Err(WireError::Identity)
    );
    assert_eq!(
        client.dispatch(
            &mut c,
            &mut h,
            2,
            &vec![0; b::client::MAX_REQUEST_BYTES + 1]
        ),
        Err(WireError::Size)
    );
}
