#![cfg(feature = "embedding-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::{
    Scope,
    embedding_vectors::{Binding, Receipt, Vector},
    persistent_retrieval::*,
};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn reference(name: &str, t: &str) -> Reference {
    Reference::direct(SourceRef {
        label: Label::parse(name).unwrap(),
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
fn limits() -> Limits {
    Limits {
        source_bytes: 256,
        index_bytes: 1024,
        chunk_bytes: 64,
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
fn binding() -> Binding {
    Binding {
        model: [1; 32],
        configuration: [2; 32],
        dimensions: 2,
    }
}
fn receipt(t: &str, values: Vec<f32>) -> Receipt {
    Receipt::new(
        content_hash(t.as_bytes()),
        Vector::new(binding(), values).unwrap(),
    )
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
#[test]
fn vector_norm_roundtrip_and_reject_invalid() {
    use ai_context_engine::embedding_vectors::Error as E;
    assert_eq!(
        Vector::new(binding(), vec![0.0, 0.0]).err(),
        Some(E::ZeroNorm)
    );
    assert_eq!(
        Vector::new(binding(), vec![f32::NAN, 1.0]).err(),
        Some(E::NonFinite)
    );
    assert_eq!(Vector::new(binding(), vec![1.0]).err(), Some(E::Mismatch));
    let v = Vector::new(binding(), vec![3.0, 4.0]).unwrap();
    let w = Vector::from_bytes(binding(), &v.to_bytes()).unwrap();
    assert!((v.cosine(&w).unwrap() - 1.0).abs() < 1e-6);
    let other = Vector::new(
        Binding {
            model: [3; 32],
            ..binding()
        },
        vec![3.0, 4.0],
    )
    .unwrap();
    assert_eq!(v.cosine(&other), Err(E::Mismatch));
    assert!(Vector::from_bytes(binding(), &[0; 8]).is_err());
}
#[tokio::test]
async fn lazy_candidates_verified_inputs_and_semantic_ranking() {
    let s = scope();
    let mut i = db(&s).await;
    let t = "alpha\nbeta\n";
    let r = reference("a", t);
    i.replace(&g(&s, &r), 0, None, t, Chunking::WholeLines, || false)
        .await
        .unwrap();
    let m = i
        .missing_embeddings(&s, 1, &[g(&s, &r)], binding(), b(), || false)
        .await
        .unwrap();
    assert_eq!(m.candidates().len(), 2);
    assert_eq!(
        i.embedding_input(&s, &g(&s, &r), &m, 0, t, 64)
            .await
            .unwrap(),
        "alpha\n"
    );
    assert_eq!(
        i.embedding_input(&s, &g(&s, &r), &m, 0, "changed", 64)
            .await,
        Err(Error::Stale)
    );
    let a = receipt("alpha\n", vec![1., 0.]);
    let z = receipt("beta\n", vec![0., 1.]);
    let writes = [
        Write {
            candidate: &m.candidates()[0],
            receipt: &a,
        },
        Write {
            candidate: &m.candidates()[1],
            receipt: &z,
        },
    ];
    assert_eq!(
        i.store_embeddings(&s, 1, &[g(&s, &r)], binding(), &m, &writes, || false)
            .await,
        Ok(2)
    );
    let q = receipt("question", vec![0., 1.]);
    let sel = i
        .search_semantic(&s, 2, &[g(&s, &r)], None, &q, b"question", b(), || false)
        .await
        .unwrap();
    assert_eq!(sel.matched(), 2);
    assert_eq!(sel.missing(), 0);
    assert_eq!(
        i.materialize_semantic(&s, &g(&s, &r), &sel, 0, t, 64)
            .await
            .unwrap(),
        "beta\n"
    );
    assert!(
        i.missing_embeddings(&s, 2, &[g(&s, &r)], binding(), b(), || false)
            .await
            .unwrap()
            .candidates()
            .is_empty()
    );
}
#[tokio::test]
async fn batch_wrong_receipt_and_cancel_roll_back() {
    let s = scope();
    let mut i = db(&s).await;
    let t = "a\nb\n";
    let r = reference("a", t);
    i.replace(&g(&s, &r), 0, None, t, Chunking::WholeLines, || false)
        .await
        .unwrap();
    let m = i
        .missing_embeddings(&s, 1, &[g(&s, &r)], binding(), b(), || false)
        .await
        .unwrap();
    let a = receipt("a\n", vec![1., 0.]);
    let bad = receipt("wrong", vec![0., 1.]);
    let w = [
        Write {
            candidate: &m.candidates()[0],
            receipt: &a,
        },
        Write {
            candidate: &m.candidates()[1],
            receipt: &bad,
        },
    ];
    assert_eq!(
        i.store_embeddings(&s, 1, &[g(&s, &r)], binding(), &m, &w, || false)
            .await,
        Err(Error::Stale)
    );
    assert_eq!(i.revision(&s).await, Ok(1));
    let good = receipt("b\n", vec![0., 1.]);
    let w = [
        Write {
            candidate: &m.candidates()[0],
            receipt: &a,
        },
        Write {
            candidate: &m.candidates()[1],
            receipt: &good,
        },
    ];
    let mut calls = 0;
    assert_eq!(
        i.store_embeddings(&s, 1, &[g(&s, &r)], binding(), &m, &w, || {
            calls += 1;
            calls >= 2
        })
        .await,
        Err(Error::Cancelled)
    );
    assert_eq!(
        i.missing_embeddings(&s, 1, &[g(&s, &r)], binding(), b(), || false)
            .await
            .unwrap()
            .candidates()
            .len(),
        2
    );
}
#[tokio::test]
async fn source_replacement_and_purge_invalidate_vectors() {
    let s = scope();
    let mut i = db(&s).await;
    let r = reference("a", "old");
    i.replace(&g(&s, &r), 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let m = i
        .missing_embeddings(&s, 1, &[g(&s, &r)], binding(), b(), || false)
        .await
        .unwrap();
    let v = receipt("old", vec![1., 0.]);
    let w = [Write {
        candidate: &m.candidates()[0],
        receipt: &v,
    }];
    i.store_embeddings(&s, 1, &[g(&s, &r)], binding(), &m, &w, || false)
        .await
        .unwrap();
    let q = receipt("q", vec![1., 0.]);
    let sel = i
        .search_semantic(&s, 2, &[g(&s, &r)], None, &q, b"q", b(), || false)
        .await
        .unwrap();
    let new = reference("a", "new");
    i.replace(
        &g(&s, &new),
        2,
        Some(&r),
        "new",
        Chunking::WholeLines,
        || false,
    )
    .await
    .unwrap();
    assert_eq!(
        i.materialize_semantic(&s, &g(&s, &r), &sel, 0, "old", 64)
            .await,
        Err(Error::Stale)
    );
    assert_eq!(i.purge_embeddings(&s, 3, binding()).await, Ok((3, 0)));
    let m = i
        .missing_embeddings(&s, 3, &[g(&s, &new)], binding(), b(), || false)
        .await
        .unwrap();
    let v = receipt("new", vec![0., 1.]);
    i.store_embeddings(
        &s,
        3,
        &[g(&s, &new)],
        binding(),
        &m,
        &[Write {
            candidate: &m.candidates()[0],
            receipt: &v,
        }],
        || false,
    )
    .await
    .unwrap();
    assert_eq!(i.purge_embeddings(&s, 4, binding()).await, Ok((5, 1)));
    i.audit(&s, 5).await.unwrap();
}
#[tokio::test]
async fn authorized_only_missing_model_and_hybrid_dedup() {
    let s = scope();
    let mut i = db(&s).await;
    let a = reference("src/a", "needle");
    let z = reference("secret", "hidden");
    i.replace(&g(&s, &a), 0, None, "needle", Chunking::WholeLines, || {
        false
    })
    .await
    .unwrap();
    i.replace(&g(&s, &z), 1, None, "hidden", Chunking::WholeLines, || {
        false
    })
    .await
    .unwrap();
    let m = i
        .missing_embeddings(&s, 2, &[g(&s, &a)], binding(), b(), || false)
        .await
        .unwrap();
    assert_eq!(m.candidates().len(), 1);
    let v = receipt("needle", vec![1., 0.]);
    i.store_embeddings(
        &s,
        2,
        &[g(&s, &a)],
        binding(),
        &m,
        &[Write {
            candidate: &m.candidates()[0],
            receipt: &v,
        }],
        || false,
    )
    .await
    .unwrap();
    let q = receipt("needle", vec![1., 0.]);
    let h = i
        .search_hybrid(
            &s,
            3,
            &[g(&s, &a)],
            None,
            "needle",
            None,
            &q,
            b"needle",
            b(),
            || false,
        )
        .await
        .unwrap();
    assert_eq!(h.order().len(), 1);
    assert_eq!(h.redundant(), 1);
    assert_eq!(
        i.materialize_hybrid(&s, &g(&s, &a), &h, 0, "needle", 64)
            .await
            .unwrap(),
        "needle"
    );
    let other = Receipt::new(
        content_hash(b"needle"),
        Vector::new(
            Binding {
                configuration: [8; 32],
                ..binding()
            },
            vec![1., 0.],
        )
        .unwrap(),
    );
    let sel = i
        .search_semantic(&s, 3, &[g(&s, &a)], None, &other, b"needle", b(), || false)
        .await
        .unwrap();
    assert_eq!(sel.missing(), 1);
    assert!(sel.hits().is_empty());
    assert_eq!(
        i.search_semantic(&s, 3, &[g(&s, &a)], None, &q, b"wrong", b(), || false)
            .await
            .err(),
        Some(Error::Invalid)
    );
}
#[tokio::test]
async fn vectors_survive_reopen_and_original_withdraw() {
    let s = scope();
    let dir = tempfile::tempdir().unwrap();
    let opts = SqliteConnectOptions::new()
        .filename(dir.path().join("idx"))
        .create_if_missing(true);
    let mut i = IndexDb::create(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap();
    let r = reference("a", "hello");
    i.replace(&g(&s, &r), 0, None, "hello", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let m = i
        .missing_embeddings(&s, 1, &[g(&s, &r)], binding(), b(), || false)
        .await
        .unwrap();
    let v = receipt("hello", vec![1., 0.]);
    i.store_embeddings(
        &s,
        1,
        &[g(&s, &r)],
        binding(),
        &m,
        &[Write {
            candidate: &m.candidates()[0],
            receipt: &v,
        }],
        || false,
    )
    .await
    .unwrap();
    i.close().await.unwrap();
    let mut i = IndexDb::open(
        SqliteConnection::connect_with(&opts).await.unwrap(),
        s.clone(),
        limits(),
    )
    .await
    .unwrap();
    assert_eq!(
        i.search_semantic(&s, 2, &[g(&s, &r)], None, &v, b"hello", b(), || false)
            .await
            .unwrap()
            .matched(),
        1
    );
    assert_eq!(i.withdraw_original(&s, 2, &r.original).await, Ok((3, 1)));
    assert_eq!(i.purge_embeddings(&s, 3, binding()).await, Ok((3, 0)));
    i.audit(&s, 3).await.unwrap();
}
