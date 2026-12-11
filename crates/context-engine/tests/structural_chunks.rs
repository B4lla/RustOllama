#![cfg(all(feature = "fts-lab", feature = "syntax-lab"))]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    Admission, Chunking, Label, Limits, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::structural_retrieval::Limits as SyntaxLimits;
use ai_context_engine::{Scope, persistent_retrieval::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn reference(text: &str) -> Reference {
    Reference::direct(SourceRef {
        label: Label::parse("a.rs").unwrap(),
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
        chunk_lines: 4,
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
async fn db(s: &Scope, l: Limits) -> IndexDb {
    IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        l,
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn fitting_declaration_is_lexical_chunk_and_gap_remains_searchable() {
    let s = scope();
    let mut i = db(&s, limits()).await;
    let text = "// header\nfn hello() {\n    let x = 1;\n}\n// footer\n";
    let r = reference(text);
    i.replace_structured(
        &g(&s, &r),
        0,
        None,
        text,
        Chunking::SplitLongLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search(&s, 1, &[g(&s, &r)], None, "hello", budget(), || false)
        .await
        .unwrap();
    let part = i
        .materialize(&s, &g(&s, &r), &sel, 0, text, 64)
        .await
        .unwrap();
    assert_eq!(part, "fn hello() {\n    let x = 1;\n}");
    assert_eq!(sel.hits()[0].lines(), (2, 4));
    assert_eq!(sel.hits()[0].columns(), (1, 2));
    for term in ["header", "footer"] {
        assert_eq!(
            i.search(&s, 1, &[g(&s, &r)], None, term, budget(), || false)
                .await
                .unwrap()
                .hits()
                .len(),
            1
        );
    }
    assert_eq!(i.inventory(&s, 1).await.unwrap(), vec![r]);
    i.audit(&s, 1).await.unwrap();
}
#[tokio::test]
async fn same_line_declarations_keep_absolute_utf8_coordinates() {
    let s = scope();
    let mut i = db(&s, limits()).await;
    let text = "/* α */ fn hello() {} fn next() {}";
    let r = reference(text);
    i.replace_structured(
        &g(&s, &r),
        0,
        None,
        text,
        Chunking::SplitLongLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search(&s, 1, &[g(&s, &r)], None, "next", budget(), || false)
        .await
        .unwrap();
    let start = text.find("fn next").unwrap();
    assert_eq!(sel.hits()[0].bytes(), start..text.len());
    assert_eq!(sel.hits()[0].columns(), (start + 1, text.len() + 1));
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, text, 64)
            .await
            .unwrap(),
        "fn next() {}"
    );
}
#[tokio::test]
async fn oversized_outer_declaration_can_use_nested_symbols_and_preserves_gaps() {
    let s = scope();
    let mut i = db(
        &s,
        Limits {
            chunk_bytes: 20,
            ..limits()
        },
    )
    .await;
    let text = "mod outer {\n    fn hello() {}\n    fn next() {}\n}\n";
    let r = reference(text);
    i.replace_structured(
        &g(&s, &r),
        0,
        None,
        text,
        Chunking::SplitLongLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    for term in ["hello", "next", "outer"] {
        let sel = i
            .search(&s, 1, &[g(&s, &r)], None, term, budget(), || false)
            .await
            .unwrap();
        assert_eq!(sel.hits().len(), 1);
        assert!(
            i.materialize(&s, &g(&s, &r), &sel, 0, text, 20)
                .await
                .unwrap()
                .contains(term)
        );
    }
}
#[tokio::test]
async fn structured_whole_lines_remains_legacy_and_inventory_checks_revision() {
    let s = scope();
    let mut i = db(&s, limits()).await;
    let text = "fn hello() {}\n";
    let r = reference(text);
    i.replace_structured(
        &g(&s, &r),
        0,
        None,
        text,
        Chunking::WholeLines,
        syntax(),
        || false,
    )
    .await
    .unwrap();
    let sel = i
        .search(&s, 1, &[g(&s, &r)], None, "hello", budget(), || false)
        .await
        .unwrap();
    assert_eq!(
        i.materialize(&s, &g(&s, &r), &sel, 0, text, 64)
            .await
            .unwrap(),
        text
    );
    assert_eq!(i.inventory(&s, 0).await, Err(Error::Stale));
}
