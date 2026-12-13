#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{self as c, selection as s, token_cache::Cache};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
const R: c::Hash = [1; 32];
const P: c::Hash = [2; 32];
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn scope(chat: &str) -> c::Scope {
    c::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(chat).unwrap(),
    }
}
fn binding() -> c::Binding {
    c::Binding {
        model: [3; 32],
        tokenizer: [4; 32],
        template_and_tools: [5; 32],
    }
}
fn budget() -> c::Budget {
    c::Budget {
        window: 1000,
        output_reserve: 100,
        margin: 20,
    }
}
fn item(id: &str, category: c::Category, hash: u8) -> c::Item {
    c::Item {
        id: id.into(),
        category,
        content: [hash; 32],
        origin: ev("source"),
        bytes: 100,
        pinned: false,
        critical: false,
        confidentiality: c::Confidentiality::LocalOnly,
        sources: vec![],
        tokens: Observation::Estimated {
            value: 30,
            method: ev("estimate"),
        },
    }
}
fn hint(
    i: &c::Item,
    revision: Option<c::Hash>,
    deps: &[&str],
    terms: &[&str],
    may_exclude: bool,
) -> s::Hint {
    s::Hint {
        id: i.id.clone(),
        content: i.content,
        revision,
        priority: s::Priority::Normal,
        last_used_turn: 1,
        dependencies: deps.iter().map(|d| (*d).into()).collect(),
        terms: terms.iter().map(|t| (*t).into()).collect(),
        may_exclude,
        evidence: ev("classification"),
    }
}
fn fixture() -> s::Session {
    let items = vec![
        item("policy", c::Category::Policy, 10),
        item("old", c::Category::History, 11),
        item("base", c::Category::History, 12),
        item("dependent", c::Category::History, 13),
        item("file", c::Category::File, 14),
        item("call", c::Category::ToolCall, 15),
        item("result", c::Category::ToolResult, 16),
        item("objective", c::Category::Objective, 17),
    ];
    let hints = vec![
        hint(&items[0], None, &[], &[], false),
        hint(&items[1], None, &[], &["old"], true),
        hint(&items[2], None, &[], &["rust"], true),
        hint(&items[3], None, &["base"], &["rust", "context"], true),
        hint(&items[4], Some(R), &[], &["rust"], true),
        hint(&items[5], None, &[], &[], false),
        hint(&items[6], None, &["call"], &[], false),
        hint(&items[7], None, &["base"], &[], false),
    ];
    let l = c::Ledger::new(scope("chat"), binding(), budget(), items).unwrap();
    s::Session::new(l, R, P, 2, hints).unwrap()
}
fn receipt(s: &c::Snapshot, tokens: u64) -> c::Receipt {
    c::Receipt {
        snapshot: s.fingerprint(),
        serialized_prompt: [20; 32],
        total: Observation::Measured {
            value: tokens,
            evidence: ev("count"),
        },
    }
}
fn count(s: &mut s::Session, n: u64) {
    s.record_count(receipt(s.current(), n)).unwrap();
}
fn exclude(id: &str) -> s::Change {
    s::Change::Exclude(id.into())
}
fn restore(id: &str) -> s::Change {
    s::Change::Restore(id.into())
}
fn preview(s: &s::Session, changes: Vec<s::Change>, key: &str) -> s::Preview {
    s.preview(s.review(changes, ev(key)).unwrap(), c::Activity::Idle)
        .unwrap()
}
fn commit(s: &mut s::Session, p: s::Preview, n: u64) -> s::Event {
    let r = receipt(p.snapshot(), n);
    s.commit(p, r, true, c::Activity::Idle).unwrap()
}
#[test]
fn ranking_retains_old_required_dependency_and_uses_relevance() {
    let s = fixture();
    let ranked = s.rank(&["rust".into(), "context".into()]).unwrap();
    let base = ranked.iter().find(|r| r.id == "base").unwrap();
    assert_eq!(base.availability, s::Availability::Protected);
    let pos = |id: &str| ranked.iter().position(|r| r.id == id).unwrap();
    assert!(pos("base") < pos("dependent"));
    assert!(pos("dependent") < pos("old"));
}
#[test]
fn invalid_hints_and_forward_dependencies_fail_closed() {
    let a = item("a", c::Category::History, 10);
    let b = item("b", c::Category::History, 11);
    let l = c::Ledger::new(
        scope("chat"),
        binding(),
        budget(),
        vec![a.clone(), b.clone()],
    )
    .unwrap();
    assert!(matches!(
        s::Session::new(
            l,
            R,
            P,
            2,
            vec![
                hint(&a, None, &["b"], &[], true),
                hint(&b, None, &[], &[], true)
            ]
        ),
        Err(c::Error::Invalid)
    ));
    let l = c::Ledger::new(scope("chat"), binding(), budget(), vec![a.clone()]).unwrap();
    let mut h = hint(&a, None, &[], &[], true);
    h.content = [99; 32];
    assert!(matches!(
        s::Session::new(l, R, P, 2, vec![h]),
        Err(c::Error::Invalid)
    ));
}
#[test]
fn protected_categories_and_dependencies_cannot_be_excluded() {
    let s = fixture();
    for id in ["policy", "objective", "base", "call", "result"] {
        let r = s.review(vec![exclude(id)], ev("review")).unwrap();
        assert_eq!(
            s.preview(r, c::Activity::Idle).unwrap_err(),
            c::Error::Protected
        );
    }
}
#[test]
fn exclusion_restoration_preserve_original_order_and_content() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = preview(&s, vec![exclude("old"), exclude("dependent")], "one");
    assert_eq!(p.excluded(), &["old", "dependent"]);
    let e = commit(&mut s, p, 600);
    assert_eq!(e.before_tokens, Some(800));
    assert!(s.item("old").is_some());
    assert!(!s.current().active().contains(&"old".into()));
    let p = preview(&s, vec![restore("dependent"), restore("old")], "two");
    commit(&mut s, p, 800);
    assert_eq!(
        s.current().active(),
        &[
            "policy",
            "old",
            "base",
            "dependent",
            "file",
            "call",
            "result",
            "objective"
        ]
    );
}
#[test]
fn pinned_item_needs_explicit_unpin_and_undo_recounts() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = preview(&s, vec![s::Change::Pin("old".into())], "pin");
    commit(&mut s, p, 800);
    assert!(s.item("old").unwrap().pinned);
    assert_eq!(
        s.preview(
            s.review(vec![exclude("old")], ev("bad")).unwrap(),
            c::Activity::Idle
        )
        .unwrap_err(),
        c::Error::Protected
    );
    let p = preview(
        &s,
        vec![s::Change::Unpin("old".into()), exclude("old")],
        "unpin",
    );
    commit(&mut s, p, 750);
    let p = s.preview_undo(ev("undo"), c::Activity::Idle).unwrap();
    let r = receipt(p.snapshot(), 900);
    assert_eq!(
        s.commit(p, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::OverBudget
    );
    let p = s.preview_undo(ev("undo"), c::Activity::Idle).unwrap();
    commit(&mut s, p, 800);
    assert!(s.item("old").unwrap().pinned);
    assert!(s.current().active().contains(&"old".into()));
}
#[test]
fn exact_measured_receipt_and_reduction_required() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = preview(&s, vec![exclude("old")], "one");
    let r = receipt(p.snapshot(), 800);
    assert_eq!(
        s.commit(p, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::NoReduction
    );
    let p = preview(&s, vec![exclude("old")], "one");
    let mut r = receipt(p.snapshot(), 700);
    r.total = Observation::Estimated {
        value: 700,
        method: ev("estimate"),
    };
    assert_eq!(
        s.commit(p, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::UnknownCount
    );
    let p = preview(&s, vec![exclude("old")], "one");
    let r = receipt(p.snapshot(), 700);
    assert_eq!(
        s.commit(p, r, false, c::Activity::Idle).unwrap_err(),
        c::Error::Protected
    );
    assert_eq!(s.current().revision(), 1);
}
#[test]
fn stale_preview_and_undo_invalidated_by_append_and_rebind() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = preview(&s, vec![exclude("old")], "one");
    commit(&mut s, p, 700);
    let p = preview(&s, vec![restore("old")], "two");
    let i = item("new", c::Category::User, 18);
    let h = hint(&i, None, &[], &[], false);
    s.append(i, h, 3, c::Activity::Idle).unwrap();
    assert_eq!(
        s.preview_undo(ev("undo"), c::Activity::Idle).unwrap_err(),
        c::Error::Missing
    );
    let r = receipt(p.snapshot(), 800);
    assert_eq!(
        s.commit(p, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
    let p = preview(&s, vec![restore("old")], "two");
    let mut b = binding();
    b.template_and_tools = [9; 32];
    s.rebind(b, budget(), c::Activity::Idle).unwrap();
    let r = receipt(p.snapshot(), 800);
    assert_eq!(
        s.commit(p, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
    assert_eq!(s.item("old").unwrap().tokens, Observation::Unknown);
}
#[test]
fn cross_instance_preview_and_reused_review_evidence_denied() {
    let mut a = fixture();
    let b = fixture();
    let r = a.review(vec![exclude("old")], ev("one")).unwrap();
    assert_eq!(
        b.preview(r, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
    let p = preview(&a, vec![exclude("old")], "one");
    commit(&mut a, p, 700);
    assert_eq!(
        a.preview(
            a.review(vec![restore("old")], ev("one")).unwrap(),
            c::Activity::Idle
        )
        .unwrap_err(),
        c::Error::Stale
    );
}
#[test]
fn revision_change_marks_file_stale_and_requires_explicit_exclusion() {
    let mut s = fixture();
    let old = preview(&s, vec![exclude("old")], "before");
    s.update_revision([8; 32], P, 3, c::Activity::Idle).unwrap();
    assert_eq!(
        s.rank(&[])
            .unwrap()
            .iter()
            .find(|r| r.id == "file")
            .unwrap()
            .availability,
        s::Availability::Stale
    );
    let r = receipt(old.snapshot(), 700);
    assert_eq!(
        s.commit(old, r, true, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
    let r = s.review(vec![exclude("old")], ev("bad")).unwrap();
    assert_eq!(
        s.preview(r, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
    let p = preview(&s, vec![exclude("file")], "exclude-stale");
    commit(&mut s, p, 700);
    let r = s.review(vec![restore("file")], ev("restore")).unwrap();
    assert_eq!(
        s.preview(r, c::Activity::Idle).unwrap_err(),
        c::Error::Stale
    );
}
fn assembly(s: &s::Session) -> s::AssemblyReview {
    s::AssemblyReview {
        scope: scope("chat"),
        instance: s.instance(),
        snapshot: s.current().fingerprint(),
        workspace_revision: R,
        policy_revision: P,
        binding: binding(),
        serialized_prompt: [20; 32],
        input_tokens: 800,
        count_evidence: ev("count"),
        evidence: ev("assembly"),
        issued_ms: 0,
        expires_ms: 50,
        grants: s
            .current()
            .active()
            .iter()
            .map(|id| s::Grant {
                id: id.clone(),
                content: s.item(id).unwrap().content,
                evidence: ev(&format!("grant-{id}")),
            })
            .collect(),
    }
}
#[test]
fn local_assembly_requires_exact_ordered_live_grants_and_measured_count() {
    let mut s = fixture();
    let a = assembly(&s);
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Idle),
        Err(c::Error::UnknownCount)
    );
    count(&mut s, 800);
    let p = s.admit_local(&a, 1, true, c::Activity::Idle).unwrap();
    assert_eq!(p.input_tokens, 800);
    assert_eq!(p.references[0].category, c::Category::Policy);
    let mut wrong = a.clone();
    wrong.grants.swap(0, 1);
    assert_eq!(
        s.admit_local(&wrong, 1, true, c::Activity::Idle),
        Err(c::Error::Protected)
    );
    let mut wrong = a.clone();
    wrong.grants[0].content = [99; 32];
    assert_eq!(
        s.admit_local(&wrong, 1, true, c::Activity::Idle),
        Err(c::Error::Protected)
    );
    assert_eq!(
        s.admit_local(&a, 50, true, c::Activity::Idle),
        Err(c::Error::Protected)
    );
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Model),
        Err(c::Error::Busy)
    );
}
#[test]
fn stale_scope_or_revision_cannot_reuse_local_assembly() {
    let mut s = fixture();
    count(&mut s, 800);
    let a = assembly(&s);
    let mut wrong = a.clone();
    wrong.scope = scope("other");
    assert_eq!(
        s.admit_local(&wrong, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
    s.update_revision([8; 32], P, 3, c::Activity::Idle).unwrap();
    count(&mut s, 800);
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
    let mut fresh = assembly(&s);
    fresh.workspace_revision = [8; 32];
    assert_eq!(
        s.admit_local(&fresh, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
}
fn measured(n: u64) -> Observation<u64> {
    Observation::Measured {
        value: n,
        evidence: ev("measure"),
    }
}
#[test]
fn cache_exact_binding_and_scope_and_nonadditive_attribution() {
    let a = scope("chat");
    let mut cache = Cache::new(a.clone(), 2).unwrap();
    cache.record(&a, binding(), [10; 32], measured(12)).unwrap();
    assert_eq!(
        cache.get(&a, binding(), [10; 32]).unwrap(),
        Observation::Estimated {
            value: 12,
            method: ev("measure")
        }
    );
    let mut b = binding();
    b.tokenizer = [99; 32];
    assert_eq!(cache.get(&a, b, [10; 32]).unwrap(), Observation::Unknown);
    assert_eq!(
        cache.get(&scope("other"), binding(), [10; 32]),
        Err(c::Error::Protected)
    );
    assert_eq!(
        cache.record(&a, binding(), [10; 32], measured(13)),
        Err(c::Error::Stale)
    );
    assert_eq!(
        cache.record(&a, binding(), [11; 32], Observation::Unknown),
        Err(c::Error::UnknownCount)
    );
}
#[test]
fn cache_lru_and_binding_invalidation() {
    let a = scope("chat");
    let mut cache = Cache::new(a.clone(), 2).unwrap();
    cache.record(&a, binding(), [10; 32], measured(1)).unwrap();
    cache.record(&a, binding(), [11; 32], measured(2)).unwrap();
    cache.get(&a, binding(), [10; 32]).unwrap();
    cache.record(&a, binding(), [12; 32], measured(3)).unwrap();
    assert_eq!(cache.len(), 2);
    assert_eq!(
        cache.get(&a, binding(), [11; 32]).unwrap(),
        Observation::Unknown
    );
    let mut b = binding();
    b.template_and_tools = [99; 32];
    cache.retain_binding(&a, b).unwrap();
    assert!(cache.is_empty());
}

fn summary(id: &str, sources: &[&str]) -> c::Item {
    let mut i = item(id, c::Category::Summary, 30);
    i.sources = sources.iter().map(|x| (*x).into()).collect();
    i
}
#[test]
fn summary_reuses_ledger_and_unified_undo_without_duplicate_originals() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = s
        .preview_summary(
            summary("sum", &["old"]),
            ev("summary-review"),
            c::Activity::Idle,
        )
        .unwrap();
    let r = receipt(p.snapshot(), 700);
    let e = s.commit_summary(p, r, 10, true, c::Activity::Idle).unwrap();
    assert_eq!(e.summary.as_deref(), Some("sum"));
    assert_eq!(
        s.rank(&[])
            .unwrap()
            .iter()
            .find(|r| r.id == "old")
            .unwrap()
            .availability,
        s::Availability::Summarized
    );
    assert_eq!(
        s.preview(
            s.review(vec![restore("old")], ev("bad")).unwrap(),
            c::Activity::Idle
        )
        .unwrap_err(),
        c::Error::Protected
    );
    let p = s.preview_undo(ev("undo"), c::Activity::Idle).unwrap();
    commit(&mut s, p, 800);
    assert!(s.current().active().contains(&"old".into()));
    assert!(!s.current().active().contains(&"sum".into()));
}
#[test]
fn summary_expansion_after_append_restores_sources_in_original_order() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = s
        .preview_summary(
            summary("sum", &["old"]),
            ev("summary-review"),
            c::Activity::Idle,
        )
        .unwrap();
    let r = receipt(p.snapshot(), 700);
    s.commit_summary(p, r, 10, true, c::Activity::Idle).unwrap();
    let i = item("new", c::Category::User, 18);
    let h = hint(&i, None, &[], &[], false);
    s.append(i, h, 3, c::Activity::Idle).unwrap();
    assert_eq!(
        s.preview_undo(ev("undo"), c::Activity::Idle).unwrap_err(),
        c::Error::Missing
    );
    let p = preview(&s, vec![s::Change::ExpandSummary("sum".into())], "expand");
    commit(&mut s, p, 850);
    assert_eq!(
        s.current().active(),
        &[
            "policy",
            "old",
            "base",
            "dependent",
            "file",
            "call",
            "result",
            "objective",
            "new"
        ]
    );
}
#[test]
fn summary_cannot_remove_live_dependencies_or_widen_confidentiality() {
    let s = fixture();
    assert_eq!(
        s.preview_summary(summary("sum", &["base"]), ev("bad"), c::Activity::Idle)
            .unwrap_err(),
        c::Error::Protected
    );
    let mut a = summary("sum", &["old"]);
    a.confidentiality = c::Confidentiality::ExportAuthorized;
    assert_eq!(
        s.preview_summary(a, ev("bad"), c::Activity::Idle)
            .unwrap_err(),
        c::Error::Protected
    );
}
#[test]
fn summary_expansion_cannot_remove_a_newly_required_dependency() {
    let mut s = fixture();
    count(&mut s, 800);
    let p = s
        .preview_summary(
            summary("sum", &["old"]),
            ev("summary-review"),
            c::Activity::Idle,
        )
        .unwrap();
    let r = receipt(p.snapshot(), 700);
    s.commit_summary(p, r, 10, true, c::Activity::Idle).unwrap();
    let i = item("new", c::Category::User, 18);
    let h = hint(&i, None, &["sum"], &[], false);
    s.append(i, h, 3, c::Activity::Idle).unwrap();
    let r = s
        .review(vec![s::Change::ExpandSummary("sum".into())], ev("expand"))
        .unwrap();
    assert_eq!(
        s.preview(r, c::Activity::Idle).unwrap_err(),
        c::Error::Protected
    );
}
#[test]
fn assembly_review_pins_rendered_prompt_and_count_evidence() {
    let mut s = fixture();
    count(&mut s, 800);
    let a = assembly(&s);
    assert!(s.admit_local(&a, 1, true, c::Activity::Idle).is_ok());
    let mut r = receipt(s.current(), 800);
    r.serialized_prompt = [99; 32];
    s.record_count(r).unwrap();
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
    let mut r = receipt(s.current(), 800);
    r.total = Observation::Measured {
        value: 800,
        evidence: ev("new-count"),
    };
    s.record_count(r).unwrap();
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
    count(&mut s, 801);
    assert_eq!(
        s.admit_local(&a, 1, true, c::Activity::Idle),
        Err(c::Error::Stale)
    );
}

#[test]
fn checkpoint_review_is_historical_scoped_and_digest_bound() {
    use s::checkpoint::{Record, review_checkpoint};
    let mut session = fixture();
    count(&mut session, 400);
    let proposal = preview(&session, vec![exclude("old")], "review");
    commit(&mut session, proposal, 300);
    let record = session.checkpoint(c::Activity::Idle).unwrap();
    let view = review_checkpoint(&record, &scope("chat")).unwrap();
    assert_eq!(view.items.len(), 8);
    assert!(view.items.iter().any(|r| r.id == "old" && !r.active));
    assert_eq!(view.events.len(), 1);
    assert_eq!(view.events[0].before_tokens, Some(400));
    assert_eq!(view.events[0].after_tokens, 300);
    assert_eq!(view.panel.view.prompt, Observation::Unknown);
    assert!(matches!(
        review_checkpoint(&record, &scope("another")),
        Err(c::Error::Protected)
    ));
    let mut bytes = record.as_bytes().to_vec();
    bytes.push(b' ');
    let altered = Record::from_parts(record.head, bytes);
    assert!(matches!(
        review_checkpoint(&altered, &scope("chat")),
        Err(c::Error::Stale)
    ));
}
