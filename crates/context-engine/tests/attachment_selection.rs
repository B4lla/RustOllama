#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{Scope, retrieval::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn index(s: &Scope) -> Index {
    Index::new(
        s.clone(),
        Limits {
            source_bytes: 64,
            index_bytes: 256,
            chunk_bytes: 8,
            chunk_lines: 1,
            sources: 8,
            chunks: 32,
        },
    )
    .unwrap()
}
fn add(i: &mut Index, s: &Scope, name: &str, text: &str) -> SourceRef {
    let rev = i.revision();
    i.upsert_with_chunking(
        s,
        rev,
        Label::parse(name).unwrap(),
        Admission::ApprovedLocalText,
        text.as_bytes(),
        Chunking::SplitLongLines,
    )
    .unwrap()
}
fn budget() -> QueryBudget {
    QueryBudget {
        bytes: 64,
        chunks: 16,
    }
}

#[test]
fn overlapping_targets_deduplicate_and_folder_does_not_leak() {
    let s = scope("chat");
    let mut i = index(&s);
    let a = add(&mut i, &s, "src/a.txt", "first\nsecond\n");
    let b = add(&mut i, &s, "src/b.txt", "third\n");
    let _secret = add(&mut i, &s, "src/secret.txt", "secret");
    let outside = add(&mut i, &s, "src2/x.txt", "outside");
    let t = [
        Target::Folder(Label::parse("src").unwrap()),
        Target::File(a.clone()),
        Target::Lines {
            source: a.clone(),
            first: 1,
            last: 1,
        },
    ];
    let refs = [a.clone(), b.clone(), outside];
    let sel = i
        .select_targets(&s, i.revision(), &refs, &t, budget(), || false)
        .unwrap();
    assert_eq!(sel.references().len(), 3);
    let parts = i.materialize(&s, &refs, &sel, budget()).unwrap();
    assert_eq!(
        parts.iter().map(|f| f.text).collect::<Vec<_>>(),
        vec!["first\n", "second\n", "third\n"]
    );
}
#[test]
fn exact_targets_require_current_grants_and_valid_line_range() {
    let s = scope("chat");
    let mut i = index(&s);
    let a = add(&mut i, &s, "a", "one\ntwo\n");
    let rev = i.revision();
    assert_eq!(
        i.select_targets(&s, rev, &[], &[Target::File(a.clone())], budget(), || false)
            .err(),
        Some(Error::Denied)
    );
    assert_eq!(
        i.select_targets(
            &s,
            rev,
            std::slice::from_ref(&a),
            &[Target::Lines {
                source: a.clone(),
                first: 2,
                last: 3
            }],
            budget(),
            || false
        )
        .err(),
        Some(Error::Missing)
    );
    assert_eq!(
        i.select_targets(
            &s,
            rev,
            std::slice::from_ref(&a),
            &[Target::Lines {
                source: a.clone(),
                first: 0,
                last: 1
            }],
            budget(),
            || false
        )
        .err(),
        Some(Error::Invalid)
    );
    let sel = i
        .select_targets(
            &s,
            rev,
            std::slice::from_ref(&a),
            &[Target::Lines {
                source: a.clone(),
                first: 2,
                last: 2,
            }],
            budget(),
            || false,
        )
        .unwrap();
    assert_eq!(
        i.materialize(&s, &[a], &sel, budget()).unwrap()[0].text,
        "two\n"
    );
}
#[test]
fn explicit_preview_is_bounded_and_cancelled_without_partial_selection() {
    let s = scope("chat");
    let mut i = index(&s);
    let a = add(&mut i, &s, "a", "aaa\nbbb\nccc");
    let rev = i.revision();
    let t = [Target::File(a.clone())];
    let b = QueryBudget {
        bytes: 4,
        chunks: 1,
    };
    let sel = i
        .select_targets(&s, rev, std::slice::from_ref(&a), &t, b, || false)
        .unwrap();
    assert_eq!(sel.bytes(), 4);
    assert_eq!(sel.omitted(), 2);
    let mut calls = 0;
    assert_eq!(
        i.select_targets(&s, rev, &[a], &t, b, || {
            calls += 1;
            calls >= 3
        })
        .err(),
        Some(Error::Cancelled)
    );
}
#[test]
fn batch_invalidation_is_atomic_and_reclaims_capacity() {
    let s = scope("chat");
    let mut i = index(&s);
    let a = add(&mut i, &s, "a", "hit");
    let b = add(&mut i, &s, "b", "hit");
    let old = i
        .select_targets(
            &s,
            2,
            &[a.clone(), b.clone()],
            &[Target::File(a.clone())],
            budget(),
            || false,
        )
        .unwrap();
    let wrong = SourceRef {
        label: b.label.clone(),
        hash: [0; 32],
    };
    assert_eq!(
        i.invalidate_sources(&s, 2, &[a.clone(), wrong]),
        Err(Error::Stale)
    );
    assert_eq!(i.revision(), 2);
    assert_eq!(
        i.invalidate_sources(&s, 2, &[a.clone(), a.clone()]),
        Err(Error::Invalid)
    );
    assert_eq!(
        i.invalidate_sources(&scope("other"), 2, &[a.clone(), b.clone()]),
        Err(Error::Denied)
    );
    assert_eq!(i.invalidate_sources(&s, 2, &[a.clone(), b.clone()]), Ok(2));
    assert_eq!(i.revision(), 3);
    assert_eq!(
        i.materialize(&s, &[], &old, budget()).err(),
        Some(Error::Stale)
    );
    assert_eq!(
        i.search(&s, 3, &[a, b], "hit", budget()).err(),
        Some(Error::Stale)
    );
    let new = add(&mut i, &s, "a", "new");
    assert_eq!(i.search(&s, 4, &[new], "new", budget()).unwrap().bytes(), 3);
}
#[test]
fn document_revocation_removes_only_its_indexed_derivatives() {
    use ai_context_engine::document_attachments as d;
    let s = scope("chat");
    let data = b"%PDF-1.7 fixture";
    let r = SourceRef {
        label: Label::parse("a.pdf").unwrap(),
        hash: content_hash(data),
    };
    let mut g = d::Grant {
        scope: &s,
        revision: 7,
        source: &r,
        admission: d::AdmissionState::ApprovedLocal,
    };
    let mut doc = d::Document::new(
        &s,
        7,
        &r,
        &g,
        d::Media::Pdf,
        data,
        d::Limits {
            original_bytes: 128,
            page_bytes: 64,
            aggregate_bytes: 128,
            pages: 8,
        },
    )
    .unwrap();
    let ex = d::Extractor {
        executable_hash: [1; 32],
        configuration_hash: [2; 32],
        method: d::Method::PdfText,
    };
    doc.import(&g, d::Location::Page(1), ex, r.hash, b"hit")
        .unwrap();
    doc.import(&g, d::Location::Page(2), ex, r.hash, b"second")
        .unwrap();
    assert_eq!(doc.derivatives(&g).unwrap().len(), 2);
    let mut i = index(&s);
    let page = doc.index_part(&g, d::Location::Page(1), &mut i, 0).unwrap();
    let outside = add(&mut i, &s, "outside", "hit");
    g.admission = d::AdmissionState::Revoked;
    assert_eq!(doc.derivatives(&g).err(), Some(d::Error::Denied));
    assert_eq!(
        doc.invalidate_indexed(&s, &r, &mut i, 2, &[page.clone(), outside.clone()]),
        Err(d::Error::Stale)
    );
    assert_eq!(
        doc.invalidate_indexed(&s, &r, &mut i, 2, std::slice::from_ref(&page)),
        Ok(1)
    );
    assert_eq!(
        i.search(&s, 3, &[page], "hit", budget()).err(),
        Some(Error::Stale)
    );
    assert_eq!(
        i.search(&s, 3, &[outside], "hit", budget())
            .unwrap()
            .references()
            .len(),
        1
    );
}
