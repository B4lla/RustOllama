#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{
    Scope,
    index_reconcile::*,
    retrieval::{Label, SourceRef, content_hash},
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn label(n: &str) -> Label {
    Label::parse(n).unwrap()
}
fn r(n: &str, t: &str) -> SourceRef {
    SourceRef {
        label: label(n),
        hash: content_hash(t.as_bytes()),
    }
}
fn changed<'a>(sequence: u64, l: &'a Label) -> Hint<'a> {
    Hint {
        sequence,
        kind: HintKind::Changed,
        label: Some(l),
        renamed_to: None,
    }
}
#[test]
fn coalesce_rename_and_acknowledge_only_current_generation() {
    let s = scope("chat");
    let mut q = Queue::new(s.clone(), 4, 0).unwrap();
    let a = label("a");
    let b = label("b");
    q.push(&s, changed(1, &a)).unwrap();
    q.push(&s, changed(2, &a)).unwrap();
    let old = q.pending(&s).unwrap();
    q.push(
        &s,
        Hint {
            sequence: 3,
            kind: HintKind::Renamed,
            label: Some(&a),
            renamed_to: Some(&b),
        },
    )
    .unwrap();
    assert_eq!(q.acknowledge(&s, &old), Err(Error::Stale));
    let current = q.pending(&s).unwrap();
    assert_eq!(current.work(), &Work::Dirty(vec![a, b]));
    q.acknowledge(&s, &current).unwrap();
    assert_eq!(q.pending(&s).unwrap().work(), &Work::Dirty(vec![]));
}
#[test]
fn overflow_gap_and_capacity_require_full_scan() {
    let s = scope("chat");
    let a = label("a");
    let b = label("b");
    let mut q = Queue::new(s.clone(), 1, 0).unwrap();
    q.push(&s, changed(1, &a)).unwrap();
    q.push(&s, changed(2, &b)).unwrap();
    assert_eq!(q.pending(&s).unwrap().work(), &Work::FullRescan);
    let x = q.pending(&s).unwrap();
    q.acknowledge(&s, &x).unwrap();
    q.push(&s, changed(4, &a)).unwrap();
    assert_eq!(q.pending(&s).unwrap().work(), &Work::FullRescan);
    assert_eq!(q.push(&s, changed(4, &a)), Err(Error::Stale));
    let x = q.pending(&s).unwrap();
    q.acknowledge(&s, &x).unwrap();
    q.push(
        &s,
        Hint {
            sequence: 5,
            kind: HintKind::Overflow,
            label: None,
            renamed_to: None,
        },
    )
    .unwrap();
    assert_eq!(q.pending(&s).unwrap().work(), &Work::FullRescan);
}
#[test]
fn complete_reconcile_only_changes_exact_hashes() {
    let s = scope("chat");
    let a = r("a", "old");
    let b = r("b", "same");
    let c = r("c", "gone");
    let new = r("a", "new");
    let d = r("d", "added");
    let plan = reconcile(
        &s,
        &s,
        Coverage::Full,
        &[a.clone(), b.clone(), c.clone()],
        &[new.clone(), b, d.clone()],
        || false,
    )
    .unwrap();
    assert_eq!(plan.unchanged, 1);
    assert_eq!(
        plan.changes,
        vec![
            Change::Replace { old: a, new },
            Change::Withdraw(c),
            Change::Add(d)
        ]
    );
}
#[test]
fn partial_coverage_never_removes_unscanned_sources() {
    let s = scope("chat");
    let a = r("a", "old");
    let b = r("b", "same");
    let dirty = [a.label.clone()];
    let plan = reconcile(
        &s,
        &s,
        Coverage::Incremental(&dirty),
        &[a.clone(), b.clone()],
        &[],
        || false,
    )
    .unwrap();
    assert_eq!(plan.changes, vec![Change::Withdraw(a.clone())]);
    assert_eq!(
        reconcile(&s, &s, Coverage::Incremental(&dirty), &[a], &[b], || false).err(),
        Some(Error::Invalid)
    );
}
#[test]
fn cross_scope_duplicate_cancel_and_malformed_hints_fail_closed() {
    let s = scope("chat");
    let other = scope("other");
    let a = r("a", "a");
    let mut q = Queue::new(s.clone(), 3, 0).unwrap();
    assert_eq!(q.push(&other, changed(1, &a.label)), Err(Error::Denied));
    assert_eq!(
        q.push(
            &s,
            Hint {
                sequence: 1,
                kind: HintKind::Renamed,
                label: Some(&a.label),
                renamed_to: None
            }
        ),
        Err(Error::Invalid)
    );
    assert_eq!(q.pending(&s).unwrap().generation(), 0);
    assert_eq!(
        reconcile(&s, &other, Coverage::Full, &[], &[], || false).err(),
        Some(Error::Denied)
    );
    assert_eq!(
        reconcile(&s, &s, Coverage::Full, &[a.clone(), a], &[], || false).err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        reconcile(&s, &s, Coverage::Full, &[], &[], || true).err(),
        Some(Error::Cancelled)
    );
}
