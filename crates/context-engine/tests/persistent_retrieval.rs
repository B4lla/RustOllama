#![cfg(feature = "fts-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::{Scope, persistent_retrieval::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn reference(name: &str, text: &str) -> Reference {
    Reference::direct(SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(text.as_bytes()),
    })
}
fn g<'a>(s: &'a Scope, r: &'a Reference) -> Grant<'a> {
    Grant {
        scope: s,
        reference: r,
        admission: Admission::ApprovedLocalText,
    }
}
fn limits() -> Limits {
    Limits {
        source_bytes: 256,
        index_bytes: 512,
        chunk_bytes: 32,
        chunk_lines: 1,
        sources: 8,
        chunks: 32,
    }
}
fn b() -> QueryBudget {
    QueryBudget {
        bytes: 256,
        chunks: 16,
    }
}
async fn db(s: &Scope) -> IndexDb {
    IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn durable_reopen_and_revision_bound_materialization() {
    let s = scope("chat");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.sqlite");
    let opts = SqliteConnectOptions::new()
        .filename(&path)
        .create_if_missing(true);
    let mut i = IndexDb::create(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap();
    let text = "first\nneedle α\n";
    let r = reference("docs/a.txt", text);
    assert_eq!(
        i.replace(&g(&s, &r), 0, None, text, Chunking::WholeLines, || false)
            .await
            .unwrap(),
        1
    );
    i.audit(&s, 1).await.unwrap();
    i.close().await.unwrap();
    let mut i = IndexDb::open(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap();
    let sel = i
        .search(&s, 1, &[g(&s, &r)], None, "needle", b(), || false)
        .await
        .unwrap();
    assert_eq!(sel.ordering(), Ordering::Bm25FullCorpus);
    assert_eq!(sel.hits()[0].lines(), (2, 2));
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, text, 32)
            .await
            .unwrap(),
        "needle α\n"
    );
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, "changed", 32).await,
        Err(Error::Stale)
    );
}
#[tokio::test]
async fn atomic_incremental_replacement_and_stale_preview() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let old = reference("a", "old");
    i.replace(&g(&s, &old), 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let sel = i
        .search(&s, 1, &[g(&s, &old)], None, "old", b(), || false)
        .await
        .unwrap();
    let new = reference("a", "new");
    assert_eq!(
        i.replace(&g(&s, &new), 1, None, "new", Chunking::WholeLines, || false)
            .await,
        Err(Error::Stale)
    );
    assert_eq!(
        i.replace(
            &g(&s, &new),
            1,
            Some(&old),
            "new",
            Chunking::WholeLines,
            || false
        )
        .await,
        Ok(2)
    );
    assert_eq!(
        i.materialize(&s, &g(&s, &old), &sel, 0, "old", 32).await,
        Err(Error::Stale)
    );
    assert!(
        i.search(&s, 2, &[g(&s, &new)], None, "old", b(), || false)
            .await
            .unwrap()
            .hits()
            .is_empty()
    );
    assert_eq!(
        i.replace(
            &g(&s, &new),
            2,
            Some(&new),
            "new",
            Chunking::WholeLines,
            || false
        )
        .await,
        Ok(2)
    );
}
#[tokio::test]
async fn subset_ranking_no_ungranted_sources_or_folder_prefix_leak() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let a = reference("src/a", "needle");
    let z = reference("src/secret", "needle needle");
    let outside = reference("src2/x", "needle");
    for (rev, r, t) in [
        (0, &a, "needle"),
        (1, &z, "needle needle"),
        (2, &outside, "needle"),
    ] {
        i.replace(&g(&s, r), rev, None, t, Chunking::WholeLines, || false)
            .await
            .unwrap();
    }
    let folder = Label::parse("src").unwrap();
    let sel = i
        .search(
            &s,
            3,
            &[g(&s, &a), g(&s, &outside)],
            Some(&folder),
            "needle",
            b(),
            || false,
        )
        .await
        .unwrap();
    assert_eq!(sel.ordering(), Ordering::StableAuthorizedSubset);
    assert_eq!(sel.hits().len(), 1);
    assert_eq!(sel.hits()[0].reference(), &a);
    assert!(
        i.search(&s, 3, &[], None, "needle", b(), || false)
            .await
            .unwrap()
            .hits()
            .is_empty()
    );
    let mut denied = g(&s, &z);
    denied.admission = Admission::Sensitive;
    assert_eq!(
        i.search(&s, 3, &[denied], None, "needle", b(), || false)
            .await
            .err(),
        Some(Error::Denied)
    );
}
#[tokio::test]
async fn cancellation_rolls_back_replacement_and_withdraw_is_all_or_nothing() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let a = reference("a", "old");
    let z = reference("z", "old");
    i.replace(&g(&s, &a), 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    i.replace(&g(&s, &z), 1, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let new = reference("a", "new\nmore");
    let mut calls = 0;
    assert_eq!(
        i.replace(
            &g(&s, &new),
            2,
            Some(&a),
            "new\nmore",
            Chunking::WholeLines,
            || {
                calls += 1;
                calls >= 3
            }
        )
        .await,
        Err(Error::Cancelled)
    );
    assert_eq!(i.revision(&s).await, Ok(2));
    assert_eq!(
        i.withdraw(&s, 2, &[a.clone(), new]).await,
        Err(Error::Invalid)
    );
    assert_eq!(
        i.withdraw(&s, 2, &[a.clone(), reference("missing", "x")])
            .await,
        Err(Error::Stale)
    );
    assert_eq!(
        i.search(&s, 2, &[g(&s, &a), g(&s, &z)], None, "old", b(), || false)
            .await
            .unwrap()
            .hits()
            .len(),
        2
    );
    assert_eq!(i.withdraw(&s, 2, &[a, z]).await, Ok(3));
    i.audit(&s, 3).await.unwrap();
}
#[tokio::test]
async fn scope_binding_and_create_only_schema() {
    let s = scope("chat");
    let other = scope("other");
    let dir = tempfile::tempdir().unwrap();
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("index"))
        .create_if_missing(true);
    IndexDb::create(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap()
    .close()
    .await
    .unwrap();
    assert_eq!(
        IndexDb::create(
            SqliteConnection::connect_with(&opts).await.unwrap(),
            s.clone(),
            limits()
        )
        .await
        .err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        IndexDb::open(
            SqliteConnection::connect_with(&opts).await.unwrap(),
            other,
            limits()
        )
        .await
        .err(),
        Some(Error::Denied)
    );
    assert_eq!(
        IndexDb::open(
            SqliteConnection::connect_with(&opts).await.unwrap(),
            s,
            Limits {
                chunk_bytes: 16,
                ..limits()
            }
        )
        .await
        .err(),
        Some(Error::Denied)
    );
}
#[tokio::test]
async fn document_lineage_is_bound_to_original_and_extractor() {
    use ai_context_engine::document_attachments as d;
    let s = scope("chat");
    let bytes = b"%PDF-1.7 fixture";
    let orig = SourceRef {
        label: Label::parse("a.pdf").unwrap(),
        hash: content_hash(bytes),
    };
    let grant = d::Grant {
        scope: &s,
        revision: 1,
        source: &orig,
        admission: d::AdmissionState::ApprovedLocal,
    };
    let mut doc = d::Document::new(
        &s,
        1,
        &orig,
        &grant,
        d::Media::Pdf,
        bytes,
        d::Limits {
            original_bytes: 128,
            page_bytes: 64,
            aggregate_bytes: 128,
            pages: 8,
        },
    )
    .unwrap();
    let text = "needle";
    let part = doc
        .import(
            &grant,
            d::Location::Page(1),
            d::Extractor {
                executable_hash: [1; 32],
                configuration_hash: [2; 32],
                method: d::Method::PdfText,
            },
            orig.hash,
            text.as_bytes(),
        )
        .unwrap();
    let r = Reference::document(part);
    assert_eq!(r.original, orig);
    assert_ne!(r.provenance, [0; 32]);
    let mut i = db(&s).await;
    i.replace(&g(&s, &r), 0, None, text, Chunking::SplitLongLines, || {
        false
    })
    .await
    .unwrap();
    let forged = Reference::direct(r.indexed.clone());
    assert_eq!(
        i.search(&s, 1, &[g(&s, &forged)], None, "needle", b(), || false)
            .await
            .err(),
        Some(Error::Stale)
    );
    let sel = i
        .search(&s, 1, &[g(&s, &r)], None, "needle", b(), || false)
        .await
        .unwrap();
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, text, 32)
            .await
            .unwrap(),
        text
    );
}
#[tokio::test]
async fn budgets_and_literal_query_syntax() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let r = reference("a", "needle\nneedle\n");
    i.replace(
        &g(&s, &r),
        0,
        None,
        "needle\nneedle\n",
        Chunking::WholeLines,
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search(
            &s,
            1,
            &[g(&s, &r)],
            None,
            "needle",
            QueryBudget {
                bytes: 7,
                chunks: 1,
            },
            || false,
        )
        .await
        .unwrap();
    assert_eq!(sel.hits().len(), 1);
    assert_eq!(sel.omitted(), 1);
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, "needle\nneedle\n", 2)
            .await,
        Err(Error::Capacity)
    );
    assert_eq!(
        i.search(&s, 1, &[g(&s, &r)], None, "\"*", b(), || false)
            .await
            .err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        i.search(&s, 1, &[g(&s, &r)], None, "needle", b(), || true)
            .await
            .err(),
        Some(Error::Cancelled)
    );
}
