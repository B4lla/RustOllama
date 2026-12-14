#![cfg(feature = "fts-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::{
    Scope,
    index_reconcile::{Hint, HintKind, Queue},
    persistent_retrieval::*,
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection};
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
fn r(n: &str, t: &str) -> Reference {
    Reference::direct(SourceRef {
        label: label(n),
        hash: content_hash(t.as_bytes()),
    })
}
fn g<'a>(s: &'a Scope, r: &'a Reference) -> Grant<'a> {
    Grant {
        scope: s,
        reference: r,
        admission: Admission::ApprovedLocalText,
    }
}
fn snapshot<'a>(s: &'a Scope, rel: &'a Label, r: &'a Reference, t: &'a str) -> Snapshot<'a> {
    Snapshot {
        relative: rel,
        grant: g(s, r),
        text: t,
        mode: IndexMode::Text(Chunking::SplitLongLines),
    }
}
fn limits() -> Limits {
    Limits {
        source_bytes: 128,
        index_bytes: 256,
        chunk_bytes: 32,
        chunk_lines: 2,
        sources: 8,
        chunks: 32,
    }
}
fn b() -> QueryBudget {
    QueryBudget {
        bytes: 128,
        chunks: 16,
    }
}
async fn db(s: &Scope, l: Limits) -> IndexDb {
    IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        l,
    )
    .await
    .unwrap()
}
fn full(s: &Scope) -> Queue {
    let mut q = Queue::new(s.clone(), 8, 0).unwrap();
    q.push(
        s,
        Hint {
            sequence: 1,
            kind: HintKind::Overflow,
            label: None,
            renamed_to: None,
        },
    )
    .unwrap();
    q
}
#[tokio::test]
async fn full_then_dirty_scan_preserves_unmanaged_and_unchanged_sources() {
    let s = scope("chat");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a");
    let z = label("z");
    let ra = r("workspace/a", "one");
    let rz = r("workspace/z", "two");
    let external = r("attachment/a", "external");
    i.replace(
        &g(&s, &external),
        0,
        None,
        "external",
        Chunking::WholeLines,
        || false,
    )
    .await
    .unwrap();
    let mut q = full(&s);
    let batch = q.pending(&s).unwrap();
    let snaps = [snapshot(&s, &a, &ra, "one"), snapshot(&s, &z, &rz, "two")];
    let applied = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(applied.revision(), 2);
    assert_eq!(applied.inserted(), 2);
    assert_eq!(applied.known(), &[a.clone(), z.clone()]);
    q.acknowledge(&s, applied.batch()).unwrap();
    q.push(
        &s,
        Hint {
            sequence: 2,
            kind: HintKind::Changed,
            label: Some(&a),
            renamed_to: None,
        },
    )
    .unwrap();
    let batch = q.pending(&s).unwrap();
    let next = r("workspace/a", "changed");
    let snaps = [snapshot(&s, &a, &next, "changed")];
    let applied = i
        .reconcile_scan(
            2,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(applied.revision(), 3);
    assert_eq!(applied.replaced(), 1);
    assert_eq!(applied.known(), &[a, z]);
    assert_eq!(i.inventory(&s, 3).await.unwrap(), vec![external, next, rz]);
}
#[tokio::test]
async fn changed_original_removes_derivatives_not_unrelated_namespace() {
    let s = scope("chat");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a");
    let old = r("workspace/a", "old");
    let d = Reference {
        indexed: r("document/a/1", "page").indexed,
        original: old.original.clone(),
        provenance: [1; 32],
    };
    let other = r("workspace2/a", "other");
    for (rev, v, t) in [(0, &old, "old"), (1, &d, "page"), (2, &other, "other")] {
        i.replace(&g(&s, v), rev, None, t, Chunking::WholeLines, || false)
            .await
            .unwrap();
    }
    let new = r("workspace/a", "new");
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let snaps = [snapshot(&s, &a, &new, "new")];
    let done = i
        .reconcile_scan(
            3,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(done.withdrawn(), 1);
    assert_eq!(done.replaced(), 1);
    assert_eq!(i.inventory(&s, 4).await.unwrap(), vec![new, other]);
    i.audit(&s, 4).await.unwrap();
}
#[tokio::test]
async fn final_state_capacity_allows_replacement_and_no_partial_on_overflow() {
    let s = scope("chat");
    let mut i = db(
        &s,
        Limits {
            sources: 1,
            ..limits()
        },
    )
    .await;
    let ns = label("workspace");
    let a = label("a");
    let z = label("z");
    let old = r("workspace/a", "old");
    i.replace(
        &g(&s, &old),
        0,
        None,
        "old",
        Chunking::SplitLongLines,
        || false,
    )
    .await
    .unwrap();
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let new = r("workspace/z", "new");
    let snaps = [snapshot(&s, &z, &new, "new")];
    let done = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(done.withdrawn(), 1);
    assert_eq!(done.inserted(), 1);
    assert_eq!(i.inventory(&s, 2).await.unwrap(), vec![new.clone()]);
    let unrelated = r("attachment/x", "x");
    assert_eq!(
        i.replace(
            &g(&s, &unrelated),
            2,
            None,
            "x",
            Chunking::WholeLines,
            || false
        )
        .await,
        Err(Error::Capacity)
    );
    let snaps = [snapshot(&s, &z, &new, "new"), snapshot(&s, &a, &old, "old")];
    assert_eq!(
        i.reconcile_scan(
            2,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps
            },
            || true,
            || false
        )
        .await
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(i.revision(&s).await, Ok(2));
}
#[tokio::test]
async fn stale_scope_wrong_hash_and_revoked_grant_leave_index_unchanged() {
    let s = scope("chat");
    let other = scope("other");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a");
    let v = r("workspace/a", "one");
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let other_q = full(&other);
    let other_batch = other_q.pending(&other).unwrap();
    let snaps = [snapshot(&s, &a, &v, "one")];
    assert_eq!(
        i.reconcile_scan(
            0,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &other_batch,
                snapshots: &snaps
            },
            || true,
            || false
        )
        .await
        .err(),
        Some(Error::Denied)
    );
    let snaps = [snapshot(&s, &a, &v, "wrong")];
    assert_eq!(
        i.reconcile_scan(
            0,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps
            },
            || true,
            || false
        )
        .await
        .err(),
        Some(Error::Stale)
    );
    let mut snap = snapshot(&s, &a, &v, "one");
    snap.grant.admission = Admission::Sensitive;
    assert_eq!(
        i.reconcile_scan(
            0,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &[snap]
            },
            || true,
            || false
        )
        .await
        .err(),
        Some(Error::Denied)
    );
    assert_eq!(i.revision(&s).await, Ok(0));
}
#[tokio::test]
async fn concurrent_generation_or_cancel_rolls_back_even_after_writes() {
    let s = scope("chat");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a");
    let old = r("workspace/a", "old");
    i.replace(&g(&s, &old), 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let new = r("workspace/a", "new");
    let snaps = [snapshot(&s, &a, &new, "new")];
    let mut checks = 0;
    let err = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || {
                checks += 1;
                checks < 8
            },
            || false,
        )
        .await
        .err();
    assert_eq!(err, Some(Error::Stale));
    assert_eq!(i.revision(&s).await, Ok(1));
    let sel = i
        .search(&s, 1, &[g(&s, &old)], None, "old", b(), || false)
        .await
        .unwrap();
    assert_eq!(sel.hits().len(), 1);
    assert_eq!(
        i.reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps
            },
            || true,
            || true
        )
        .await
        .err(),
        Some(Error::Cancelled)
    );
}
#[tokio::test]
async fn unchanged_full_scan_does_not_bump_and_missing_covered_file_is_withdrawn() {
    let s = scope("chat");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a");
    let old = r("workspace/a", "old");
    i.replace(
        &g(&s, &old),
        0,
        None,
        "old",
        Chunking::SplitLongLines,
        || false,
    )
    .await
    .unwrap();
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let snaps = [snapshot(&s, &a, &old, "old")];
    let applied = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(applied.unchanged(), 1);
    assert_eq!(applied.revision(), 1);
    let applied = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &[],
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(applied.withdrawn(), 1);
    assert!(applied.known().is_empty());
    assert_eq!(applied.revision(), 2);
}
#[cfg(feature = "syntax-lab")]
#[tokio::test]
async fn structured_reconciliation_persists_symbols_and_changes_mode() {
    let s = scope("chat");
    let mut i = db(&s, limits()).await;
    let ns = label("workspace");
    let a = label("a.rs");
    let t = "fn hello() {}";
    let v = r("workspace/a.rs", t);
    let q = full(&s);
    let batch = q.pending(&s).unwrap();
    let mut snap = snapshot(&s, &a, &v, t);
    snap.mode = IndexMode::Structured(
        Chunking::SplitLongLines,
        ai_context_engine::structural_retrieval::Limits {
            input_bytes: 128,
            nodes: 256,
            symbols: 16,
        },
    );
    let done = i
        .reconcile_scan(
            0,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &[snap],
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(done.revision(), 1);
    assert_eq!(
        i.search_symbols(
            &s,
            1,
            &[g(&s, &v)],
            None,
            "hello",
            SymbolMatch::Exact,
            b(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .len(),
        1
    );
    let snaps = [snapshot(&s, &a, &v, t)];
    let done = i
        .reconcile_scan(
            1,
            Scan {
                scope: &s,
                namespace: &ns,
                batch: &batch,
                snapshots: &snaps,
            },
            || true,
            || false,
        )
        .await
        .unwrap();
    assert_eq!(done.replaced(), 1);
    assert!(
        i.search_symbols(
            &s,
            2,
            &[g(&s, &v)],
            None,
            "hello",
            SymbolMatch::Exact,
            b(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .is_empty()
    );
}
