#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::policy::{Authority, Gate, Mode, Policy, Trigger};
use ai_context_engine::*;
use ai_domain::{
    ConversationId, EvidenceId, Observation, OwnerId, ProjectId, Support, WorkspaceId,
};

fn evidence() -> EvidenceId {
    EvidenceId::parse("fixture-only").unwrap()
}
fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: ConversationId::parse(chat).unwrap(),
    }
}
fn binding() -> Binding {
    Binding {
        model: [1; 32],
        tokenizer: [2; 32],
        template_and_tools: [3; 32],
    }
}
fn budget() -> Budget {
    Budget {
        window: 1000,
        output_reserve: 100,
        margin: 20,
    }
}
fn item(id: &str, category: Category) -> Item {
    Item {
        id: id.into(),
        category,
        content: [5; 32],
        origin: evidence(),
        bytes: 100,
        pinned: false,
        critical: false,
        confidentiality: Confidentiality::LocalOnly,
        sources: vec![],
        tokens: Observation::Estimated {
            value: 30,
            method: evidence(),
        },
    }
}
fn summary(id: &str, sources: &[&str]) -> Item {
    let mut i = item(id, Category::Summary);
    i.sources = sources.iter().map(|s| (*s).into()).collect();
    i
}
fn ledger() -> Ledger {
    let mut pinned = item("pinned", Category::History);
    pinned.pinned = true;
    Ledger::new(
        scope("chat"),
        binding(),
        budget(),
        vec![
            item("policy", Category::Policy),
            item("old1", Category::History),
            item("old2", Category::History),
            pinned,
            item("decision", Category::Decision),
            item("tool", Category::ToolCall),
            item("result", Category::ToolResult),
            item("user", Category::User),
        ],
    )
    .unwrap()
}
fn receipt(s: &Snapshot, n: u64) -> Receipt {
    Receipt {
        snapshot: s.fingerprint(),
        serialized_prompt: [8; 32],
        total: Observation::Measured {
            value: n,
            evidence: evidence(),
        },
    }
}
fn count(l: &mut Ledger, n: u64) {
    l.record_count(receipt(l.current(), n)).unwrap();
}
fn compact(l: &mut Ledger, n: u64) -> CompactionEvent {
    let p = l
        .preview(
            summary("sum", &["old1", "old2"]),
            evidence(),
            Activity::Idle,
        )
        .unwrap();
    let r = receipt(p.snapshot(), n);
    l.commit(p, r, 10, Activity::Idle).unwrap()
}
#[test]
fn exact_prompt_not_sum_of_items() {
    let mut l = ledger();
    assert_eq!(l.view().unwrap().headroom, Headroom::Unknown);
    count(&mut l, 800);
    let v = l.view().unwrap();
    assert_eq!(v.headroom, Headroom::Available(80));
    assert_eq!(v.attribution_estimated[&Category::History].sum, 90);
    assert_eq!(
        v.prompt,
        Observation::Measured {
            value: 800,
            evidence: evidence()
        }
    );
    count(&mut l, 900);
    assert_eq!(l.view().unwrap().headroom, Headroom::Exceeded(20));
}
#[test]
fn estimated_or_reported_not_authoritative() {
    let mut l = ledger();
    for total in [
        Observation::Estimated {
            value: 500,
            method: evidence(),
        },
        Observation::Reported {
            value: 500,
            evidence: evidence(),
        },
        Observation::Unknown,
    ] {
        let mut r = receipt(l.current(), 0);
        r.total = total;
        l.record_count(r).unwrap();
        assert_eq!(l.view().unwrap().headroom, Headroom::Unknown);
        let p = l
            .preview(
                summary("sum", &["old1", "old2"]),
                evidence(),
                Activity::Idle,
            )
            .unwrap();
        let r = receipt(p.snapshot(), 300);
        assert_eq!(
            l.commit(p, r, 10, Activity::Idle).unwrap_err(),
            Error::UnknownCount
        );
    }
}
#[test]
fn compaction_preserves_protected_order_and_originals() {
    let mut l = ledger();
    count(&mut l, 850);
    let e = compact(&mut l, 500);
    assert_eq!(e.before_tokens - e.after_tokens, 350);
    assert_eq!(
        l.current().active(),
        &[
            "policy", "sum", "pinned", "decision", "tool", "result", "user"
        ]
    );
    assert_eq!(l.item_state("old1"), Some(ItemState::Summarized));
    assert!(l.item("old2").is_some());
    assert_eq!(l.item_state("pinned"), Some(ItemState::Pinned));
    assert_eq!(l.view().unwrap().archived_count, 2);
}
#[test]
fn refuses_protected_or_noncontiguous_sources() {
    let l = ledger();
    for id in ["policy", "pinned", "decision", "tool", "result", "user"] {
        assert_eq!(
            l.preview(summary("sum", &[id]), evidence(), Activity::Idle)
                .unwrap_err(),
            Error::Protected
        );
    }
    assert_eq!(
        l.preview(
            summary("sum", &["old1", "pinned"]),
            evidence(),
            Activity::Idle
        )
        .unwrap_err(),
        Error::Missing
    );
    assert_eq!(
        l.preview(
            summary("sum", &["old1", "old1"]),
            evidence(),
            Activity::Idle
        )
        .unwrap_err(),
        Error::Duplicate
    );
    assert_eq!(
        l.preview(summary("sum", &[]), evidence(), Activity::Idle)
            .unwrap_err(),
        Error::Invalid
    );
}
#[test]
fn confidentiality_never_widened() {
    let l = ledger();
    let mut s = summary("sum", &["old1"]);
    s.confidentiality = Confidentiality::ExportAuthorized;
    assert_eq!(
        l.preview(s, evidence(), Activity::Idle).unwrap_err(),
        Error::Protected
    );
}
#[test]
fn no_recursive_summary() {
    let mut l = ledger();
    count(&mut l, 800);
    compact(&mut l, 500);
    assert_eq!(
        l.preview(summary("sum2", &["sum"]), evidence(), Activity::Idle)
            .unwrap_err(),
        Error::Protected
    );
}
#[test]
fn no_commit_without_measured_reduction() {
    let mut l = ledger();
    count(&mut l, 800);
    for (n, expected) in [(795, Error::NoReduction), (901, Error::OverBudget)] {
        let p = l
            .preview(summary("sum", &["old1"]), evidence(), Activity::Idle)
            .unwrap();
        let r = receipt(p.snapshot(), n);
        assert_eq!(l.commit(p, r, 10, Activity::Idle).unwrap_err(), expected);
    }
    assert_eq!(l.current().revision(), 1);
    assert!(l.item("sum").is_none());
}
#[test]
fn stale_preview_and_receipt_after_append() {
    let mut l = ledger();
    count(&mut l, 800);
    let old = receipt(l.current(), 800);
    let p = l
        .preview(summary("sum", &["old1"]), evidence(), Activity::Idle)
        .unwrap();
    let r = receipt(p.snapshot(), 500);
    l.append(item("next", Category::User), Activity::Idle)
        .unwrap();
    assert_eq!(l.record_count(old), Err(Error::Stale));
    assert_eq!(
        l.commit(p, r, 10, Activity::Idle).unwrap_err(),
        Error::Stale
    );
    assert_eq!(l.view().unwrap().headroom, Headroom::Unknown);
}
#[test]
fn no_compaction_during_tool_or_approval() {
    let mut l = ledger();
    count(&mut l, 800);
    for a in [
        Activity::Model,
        Activity::Tool,
        Activity::Approval,
        Activity::Reconciliation,
    ] {
        assert_eq!(
            l.preview(summary("sum", &["old1"]), evidence(), a)
                .unwrap_err(),
            Error::Busy
        );
    }
    let p = l
        .preview(summary("sum", &["old1"]), evidence(), Activity::Idle)
        .unwrap();
    let r = receipt(p.snapshot(), 500);
    assert_eq!(l.commit(p, r, 10, Activity::Tool).unwrap_err(), Error::Busy);
}
#[test]
fn undo_recounts_and_requires_fit() {
    let mut l = ledger();
    count(&mut l, 800);
    compact(&mut l, 500);
    let p = l.preview_undo(Activity::Idle).unwrap();
    let r = receipt(p.snapshot(), 900);
    assert_eq!(
        l.commit(p, r, 0, Activity::Idle).unwrap_err(),
        Error::OverBudget
    );
    let p = l.preview_undo(Activity::Idle).unwrap();
    let r = receipt(p.snapshot(), 800);
    assert!(l.commit(p, r, 0, Activity::Idle).unwrap().undo);
    assert_eq!(l.item_state("old1"), Some(ItemState::Active));
    assert_eq!(l.item_state("sum"), Some(ItemState::Archived));
    assert_eq!(l.current().revision(), 3);
}
#[test]
fn append_disables_undo() {
    let mut l = ledger();
    count(&mut l, 800);
    compact(&mut l, 500);
    l.append(item("new", Category::User), Activity::Idle)
        .unwrap();
    assert_eq!(l.preview_undo(Activity::Idle).unwrap_err(), Error::Missing);
}
#[test]
fn rebind_invalidates_estimates_and_receipts() {
    let mut l = ledger();
    count(&mut l, 800);
    let r = receipt(l.current(), 800);
    let mut b = binding();
    b.template_and_tools = [4; 32];
    l.rebind(b, budget(), Activity::Idle).unwrap();
    assert_eq!(l.record_count(r), Err(Error::Stale));
    assert_eq!(l.item("old1").unwrap().tokens, Observation::Unknown);
    assert_eq!(
        l.view().unwrap().attribution_estimated[&Category::History].unknown_items,
        3
    );
}
#[test]
fn scope_is_part_of_fingerprint() {
    let l = ledger();
    let mut other = Ledger::new(scope("other"), binding(), budget(), vec![]).unwrap();
    assert_eq!(
        other.record_count(receipt(l.current(), 100)),
        Err(Error::Stale)
    );
}
fn policy() -> Policy {
    Policy {
        mode: Mode::Percent(75),
        cooldown_ms: 100,
        min_reduction: 10,
        max_attempts: 2,
    }
}
#[test]
fn thresholds_respect_window_and_reserve() {
    assert_eq!(policy().threshold(budget()), Ok(Some(660)));
    assert_eq!(
        Policy {
            mode: Mode::Percent(100),
            ..policy()
        }
        .threshold(budget()),
        Ok(Some(880))
    );
    let p = Policy {
        mode: Mode::Absolute(400_000),
        ..policy()
    };
    assert_eq!(p.threshold(budget()), Err(Error::Invalid));
    assert_eq!(
        p.threshold(Budget {
            window: 500_000,
            output_reserve: 50_000,
            margin: 1000
        }),
        Ok(Some(400_000))
    );
}
#[test]
fn no_native_or_external_control_assumed() {
    let mut l = ledger();
    count(&mut l, 800);
    let g = Gate::default();
    let v = l.view().unwrap();
    assert_eq!(
        g.check(
            policy(),
            Authority::ProviderNative,
            &v,
            Activity::Idle,
            10,
            true
        ),
        Ok(Trigger::NativeOnly)
    );
    assert_eq!(
        g.check(
            policy(),
            Authority::External(Support::Supported),
            &v,
            Activity::Idle,
            10,
            true
        ),
        Ok(Trigger::ExternalNotIntegrated)
    );
}
#[test]
fn gate_cooldown_dedup_attempt_budget_and_clock() {
    let mut l = ledger();
    count(&mut l, 800);
    let mut g = Gate::default();
    let v = l.view().unwrap();
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 10, false),
        Ok(Trigger::Ready)
    );
    assert_eq!(
        g.begin(policy(), Authority::Local, &v, Activity::Idle, 10, false),
        Ok(Trigger::Ready)
    );
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 200, false),
        Ok(Trigger::AlreadyAttempted)
    );
    compact(&mut l, 500);
    let v = l.view().unwrap();
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 9, true),
        Ok(Trigger::Clock)
    );
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 20, true),
        Ok(Trigger::Cooldown)
    );
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 110, false),
        Ok(Trigger::BelowThreshold)
    );
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 110, true),
        Ok(Trigger::Ready)
    );
    assert_eq!(
        g.begin(policy(), Authority::Local, &v, Activity::Idle, 110, true),
        Ok(Trigger::Ready)
    );
    assert_eq!(
        g.check(policy(), Authority::Local, &v, Activity::Idle, 220, true),
        Ok(Trigger::Exhausted)
    );
}
#[test]
fn duplicate_ids_and_invalid_budget_rejected() {
    assert!(matches!(
        Ledger::new(
            scope("chat"),
            binding(),
            budget(),
            vec![item("x", Category::History), item("x", Category::History)]
        ),
        Err(Error::Duplicate)
    ));
    assert_eq!(
        Budget {
            window: 100,
            output_reserve: 100,
            margin: 1
        }
        .input_limit(),
        Err(Error::Invalid)
    );
}
#[test]
fn wrong_candidate_receipt_cannot_commit() {
    let mut l = ledger();
    count(&mut l, 800);
    let p = l
        .preview(summary("sum", &["old1"]), evidence(), Activity::Idle)
        .unwrap();
    let q = l
        .preview(summary("other", &["old2"]), evidence(), Activity::Idle)
        .unwrap();
    let r = receipt(q.snapshot(), 500);
    assert_eq!(
        l.commit(p, r, 10, Activity::Idle).unwrap_err(),
        Error::Stale
    );
    assert_eq!(l.current().revision(), 1);
}
#[test]
fn critical_old_history_cannot_be_removed() {
    let mut critical = item("critical", Category::History);
    critical.critical = true;
    let l = Ledger::new(scope("chat"), binding(), budget(), vec![critical]).unwrap();
    assert_eq!(
        l.preview(summary("sum", &["critical"]), evidence(), Activity::Idle)
            .unwrap_err(),
        Error::Protected
    );
}
#[test]
fn attribution_overflow_is_an_error_not_wrapped() {
    let mut a = item("a", Category::History);
    a.tokens = Observation::Estimated {
        value: u64::MAX,
        method: evidence(),
    };
    let l = Ledger::new(
        scope("chat"),
        binding(),
        budget(),
        vec![a, item("b", Category::History)],
    )
    .unwrap();
    assert_eq!(l.view().unwrap_err(), Error::Overflow);
}
#[test]
fn gate_manual_only_and_unknown_count_do_not_consume_attempts() {
    let mut l = ledger();
    let mut g = Gate::default();
    let p = Policy {
        mode: Mode::Manual,
        ..policy()
    };
    assert_eq!(
        g.begin(
            p,
            Authority::Local,
            &l.view().unwrap(),
            Activity::Idle,
            1,
            true
        ),
        Ok(Trigger::Unknown)
    );
    count(&mut l, 800);
    let v = l.view().unwrap();
    assert_eq!(
        g.begin(p, Authority::Local, &v, Activity::Idle, 1, false),
        Ok(Trigger::ManualOnly)
    );
    assert_eq!(
        g.begin(p, Authority::Local, &v, Activity::Tool, 1, true),
        Ok(Trigger::Busy)
    );
    assert_eq!(
        g.begin(p, Authority::Local, &v, Activity::Idle, 1, true),
        Ok(Trigger::Ready)
    );
}
