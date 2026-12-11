#![cfg(all(feature = "fts-lab", feature = "syntax-lab"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::structural_retrieval::Limits as SyntaxLimits;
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
        index_bytes: 1024,
        chunk_bytes: 64,
        chunk_lines: 1,
        sources: 8,
        chunks: 32,
    }
}
fn syntax() -> SyntaxLimits {
    SyntaxLimits {
        input_bytes: 256,
        nodes: 4096,
        symbols: 64,
    }
}
fn budget() -> QueryBudget {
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
async fn structural_reopen_materialization_and_lexical_match() {
    let s = scope("chat");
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
    let text = "fn hello() { }\n";
    let r = reference("a.rs", text);
    assert_eq!(
        i.replace_structured(
            &g(&s, &r),
            0,
            None,
            text,
            Chunking::SplitLongLines,
            syntax(),
            || false
        )
        .await,
        Ok(1)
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
        .search_symbols(
            &s,
            1,
            &[g(&s, &r)],
            None,
            "hel",
            SymbolMatch::Prefix,
            budget(),
            || false,
        )
        .await
        .unwrap();
    assert_eq!(sel.hits()[0].name(), "hello");
    assert_eq!(sel.hits()[0].kind(), "function");
    assert_eq!(sel.hits()[0].grammar(), "rust@0.24.2");
    assert!(!sel.hits()[0].partial());
    assert_eq!(
        i.materialize_symbol(&s, &g(&s, &r), &sel, 0, text, 64)
            .await
            .unwrap(),
        "fn hello() { }"
    );
    assert_eq!(
        i.materialize_symbol(&s, &g(&s, &r), &sel, 0, "changed", 64)
            .await,
        Err(Error::Stale)
    );
    assert_eq!(
        i.search(&s, 1, &[g(&s, &r)], None, "hello", budget(), || false)
            .await
            .unwrap()
            .hits()
            .len(),
        1
    );
}
#[tokio::test]
async fn replacement_and_original_withdraw_remove_symbols_and_text() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let old = reference("a.rs", "fn hello() {}");
    i.replace_structured(
        &g(&s, &old),
        0,
        None,
        "fn hello() {}",
        Chunking::WholeLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search_symbols(
            &s,
            1,
            &[g(&s, &old)],
            None,
            "hello",
            SymbolMatch::Exact,
            budget(),
            || false,
        )
        .await
        .unwrap();
    let new = reference("a.rs", "fn updated() {}");
    i.replace_structured(
        &g(&s, &new),
        1,
        Some(&old),
        "fn updated() {}",
        Chunking::WholeLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    assert_eq!(
        i.materialize_symbol(&s, &g(&s, &old), &sel, 0, "fn hello() {}", 64)
            .await,
        Err(Error::Stale)
    );
    assert!(
        i.search_symbols(
            &s,
            2,
            &[g(&s, &new)],
            None,
            "hello",
            SymbolMatch::Exact,
            budget(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .is_empty()
    );
    assert_eq!(i.withdraw_original(&s, 2, &old.original).await, Ok((2, 0)));
    assert_eq!(i.withdraw_original(&s, 2, &new.original).await, Ok((3, 1)));
    assert!(
        i.search(&s, 3, &[], None, "updated", budget(), || false)
            .await
            .unwrap()
            .hits()
            .is_empty()
    );
    i.audit(&s, 3).await.unwrap();
}
#[tokio::test]
async fn original_withdraw_cascades_exact_derivatives_without_removing_new_revision() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let orig = reference("a.pdf", "old").original;
    let current = reference("a.pdf", "new").original;
    let a = Reference {
        indexed: reference("document/a/1", "page one").indexed,
        original: orig.clone(),
        provenance: [1; 32],
    };
    let b = Reference {
        indexed: reference("document/a/2", "page two").indexed,
        original: orig.clone(),
        provenance: [2; 32],
    };
    let c = Reference {
        indexed: reference("document/new/1", "new page").indexed,
        original: current,
        provenance: [3; 32],
    };
    for (rev, r, t) in [
        (0, &a, "page one"),
        (1, &b, "page two"),
        (2, &c, "new page"),
    ] {
        i.replace(&g(&s, r), rev, None, t, Chunking::WholeLines, || false)
            .await
            .unwrap();
    }
    assert_eq!(i.withdraw_original(&s, 3, &orig).await, Ok((4, 2)));
    assert_eq!(
        i.search(&s, 4, &[g(&s, &a)], None, "page", budget(), || false)
            .await
            .err(),
        Some(Error::Stale)
    );
    assert_eq!(
        i.search(&s, 4, &[g(&s, &c)], None, "page", budget(), || false)
            .await
            .unwrap()
            .hits()
            .len(),
        1
    );
}
#[tokio::test]
async fn symbol_prefix_is_literal_and_scope_allowlist_is_exact() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let a = reference("src/a.rs", "fn hello() {}");
    let b = reference("src2/b.rs", "fn hello() {}");
    for (rev, r) in [(0, &a), (1, &b)] {
        i.replace_structured(
            &g(&s, r),
            rev,
            None,
            "fn hello() {}",
            Chunking::WholeLines,
            syntax(),
            || false,
        )
        .await
        .unwrap();
    }
    let folder = Label::parse("src").unwrap();
    let sel = i
        .search_symbols(
            &s,
            2,
            &[g(&s, &a), g(&s, &b)],
            Some(&folder),
            "hel",
            SymbolMatch::Prefix,
            budget(),
            || false,
        )
        .await
        .unwrap();
    assert_eq!(sel.hits().len(), 1);
    assert_eq!(sel.hits()[0].hit().reference(), &a);
    assert!(
        i.search_symbols(
            &s,
            2,
            &[g(&s, &a)],
            None,
            "%",
            SymbolMatch::Prefix,
            budget(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .is_empty()
    );
    assert!(
        i.search_symbols(
            &s,
            2,
            &[],
            None,
            "hel",
            SymbolMatch::Prefix,
            budget(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .is_empty()
    );
    let mut denied = g(&s, &b);
    denied.admission = Admission::Sensitive;
    assert_eq!(
        i.search_symbols(
            &s,
            2,
            &[denied],
            None,
            "hel",
            SymbolMatch::Prefix,
            budget(),
            || false
        )
        .await
        .err(),
        Some(Error::Denied)
    );
}
#[tokio::test]
async fn combined_uses_one_budget_and_suppresses_contained_chunks() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let t = "fn hello() {}";
    let r = reference("a.rs", t);
    i.replace_structured(
        &g(&s, &r),
        0,
        None,
        t,
        Chunking::WholeLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search_combined(
            &s,
            1,
            &[g(&s, &r)],
            None,
            "hello",
            SymbolMatch::Exact,
            "hello",
            budget(),
            || false,
        )
        .await
        .unwrap();
    assert_eq!(sel.order(), &[CombinedHit::Symbol(0)]);
    assert_eq!(sel.redundant(), 1);
    assert_eq!(sel.bytes(), t.len());
    assert!(sel.text(0).is_none());
    assert_eq!(
        i.materialize_combined(&s, &g(&s, &r), &sel, 0, t, 64)
            .await
            .unwrap(),
        t
    );
    let tight = i
        .search_combined(
            &s,
            1,
            &[g(&s, &r)],
            None,
            "hello",
            SymbolMatch::Exact,
            "hello",
            QueryBudget {
                bytes: 2,
                chunks: 1,
            },
            || false,
        )
        .await
        .unwrap();
    assert!(tight.order().is_empty());
    assert_eq!(tight.omitted(), 2);
}
#[tokio::test]
async fn parse_failure_and_cancellation_preserve_prior_revision() {
    let s = scope("chat");
    let mut i = db(&s).await;
    let old = reference("a.rs", "fn hello() {}");
    let new = reference("a.rs", "fn other() {}");
    i.replace_structured(
        &g(&s, &old),
        0,
        None,
        "fn hello() {}",
        Chunking::WholeLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    assert_eq!(
        i.replace_structured(
            &g(&s, &new),
            1,
            Some(&old),
            "fn other() {}",
            Chunking::WholeLines,
            SyntaxLimits {
                nodes: 1,
                ..syntax()
            },
            || false
        )
        .await,
        Err(Error::Capacity)
    );
    assert_eq!(
        i.replace_structured(
            &g(&s, &new),
            1,
            Some(&old),
            "fn other() {}",
            Chunking::WholeLines,
            syntax(),
            || true
        )
        .await,
        Err(Error::Cancelled)
    );
    assert_eq!(i.revision(&s).await, Ok(1));
    assert_eq!(
        i.search_symbols(
            &s,
            1,
            &[g(&s, &old)],
            None,
            "hello",
            SymbolMatch::Exact,
            budget(),
            || false
        )
        .await
        .unwrap()
        .hits()
        .len(),
        1
    );
}
#[tokio::test]
async fn old_schema_is_rejected_without_implicit_migration() {
    let s = scope("chat");
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::query("CREATE TABLE f09_meta(id INTEGER PRIMARY KEY,version INTEGER,binding BLOB,revision INTEGER)").execute(&mut conn).await.unwrap();
    sqlx::query("INSERT INTO f09_meta VALUES(1,1,zeroblob(32),0)")
        .execute(&mut conn)
        .await
        .unwrap();
    assert_eq!(
        IndexDb::open(conn, s, limits()).await.err(),
        Some(Error::Unsupported)
    );
}
