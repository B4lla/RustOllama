#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{Scope, retrieval::*};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};

fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: Some(ProjectId::parse("project").unwrap()),
        conversation: ConversationId::parse(chat).unwrap(),
    }
}

fn limits() -> Limits {
    Limits {
        source_bytes: 64,
        index_bytes: 128,
        chunk_bytes: 16,
        chunk_lines: 2,
        sources: 4,
        chunks: 12,
    }
}

fn budget(bytes: usize, chunks: usize) -> QueryBudget {
    QueryBudget { bytes, chunks }
}
fn label(s: &str) -> Label {
    Label::parse(s).unwrap()
}
fn fixture() -> (Scope, Index) {
    let s = scope("chat");
    let i = Index::new(s.clone(), limits()).unwrap();
    (s, i)
}
fn add(i: &mut Index, s: &Scope, name: &str, data: &[u8]) -> SourceRef {
    i.upsert(
        s,
        i.revision(),
        label(name),
        Admission::ApprovedLocalText,
        data,
    )
    .unwrap()
}

#[test]
fn exact_hash_and_line_ranges_with_unicode_crlf() {
    let (s, mut i) = fixture();
    let data = include_bytes!("fixtures/retrieval.txt");
    let r = add(&mut i, &s, "src/fixture.txt", data);
    let hash: String = r
        .hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join("");
    assert_eq!(
        hash,
        "971a2566cf50cc245d6424da653e957a8803f17444ee81efffc76bc80e28ecbf"
    );
    let selection = i
        .search(
            &s,
            i.revision(),
            std::slice::from_ref(&r),
            "needle",
            budget(64, 4),
        )
        .unwrap();
    let chunks = i.materialize(&s, &[r], &selection, budget(64, 4)).unwrap();
    assert_eq!(chunks.len(), 2);
    assert_eq!(chunks[0].reference.lines(), (3, 4));
    assert_eq!(chunks[0].text, "\nneedle α\r\n");
    assert_eq!(chunks[1].reference.lines(), (5, 5));
    assert_eq!(chunks[1].text, "needle fin");
    for c in chunks {
        assert_eq!(c.text.as_bytes(), &data[c.reference.byte_range()]);
    }
}

#[test]
fn every_line_is_preserved_including_empty_and_terminal_lf() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "a", b"hit\n\nhit\n");
    let selection = i
        .search(
            &s,
            i.revision(),
            std::slice::from_ref(&r),
            "hit",
            budget(64, 4),
        )
        .unwrap();
    let chunks = i.materialize(&s, &[r], &selection, budget(64, 4)).unwrap();
    assert_eq!(chunks[0].text, "hit\n\n");
    assert_eq!(chunks[0].reference.lines(), (1, 2));
    assert_eq!(chunks[1].reference.lines(), (3, 3));
    assert_eq!(chunks[1].text, "hit\n");
}

#[test]
fn deterministic_selection_and_budget_skip() {
    let (s, mut i) = fixture();
    let z = add(&mut i, &s, "z", b"hit\n");
    let a = add(&mut i, &s, "a", b"hit 1234567890\n");
    let b = add(&mut i, &s, "b", b"hit\n");
    let selection = i
        .search(&s, i.revision(), &[z, a, b], "hit", budget(4, 1))
        .unwrap();
    assert_eq!(selection.references().len(), 1);
    assert_eq!(selection.references()[0].source().label.as_str(), "b");
    assert_eq!(selection.bytes(), 4);
    assert_eq!(selection.omitted(), 2);
}

#[test]
fn no_authority_from_labels_or_untrusted_admission() {
    let (s, mut i) = fixture();
    for admission in [Admission::Unknown, Admission::Sensitive, Admission::Ignored] {
        assert_eq!(
            i.upsert(&s, 0, label("secret"), admission, b"hit"),
            Err(Error::Denied)
        );
    }
    let r = add(&mut i, &s, "a", b"hit");
    let other = add(&mut i, &s, "other", b"hit");
    let none = i
        .search(&s, i.revision(), &[], "hit", budget(32, 4))
        .unwrap();
    assert!(none.references().is_empty());
    assert_eq!(none.omitted(), 0);
    let sel = i
        .search(
            &s,
            i.revision(),
            std::slice::from_ref(&r),
            "hit",
            budget(32, 4),
        )
        .unwrap();
    assert_eq!(sel.references().len(), 1);
    assert_eq!(sel.omitted(), 0);
    assert_eq!(
        i.materialize(&s, &[other], &sel, budget(32, 4)).err(),
        Some(Error::Denied)
    );
    assert_eq!(
        i.materialize(&s, &[], &sel, budget(32, 4)).err(),
        Some(Error::Denied)
    );
}

#[test]
fn wrong_scope_denies_every_operation() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "a", b"hit");
    let other = scope("other");
    let rev = i.revision();
    let selection = i
        .search(&s, rev, std::slice::from_ref(&r), "hit", budget(32, 4))
        .unwrap();
    assert_eq!(
        i.search(&other, rev, std::slice::from_ref(&r), "hit", budget(32, 4))
            .err(),
        Some(Error::Denied)
    );
    assert_eq!(
        i.materialize(&other, std::slice::from_ref(&r), &selection, budget(32, 4))
            .err(),
        Some(Error::Denied)
    );
    assert_eq!(i.remove(&other, rev, &r.label), Err(Error::Denied));
    assert_eq!(
        i.upsert(
            &other,
            rev,
            label("b"),
            Admission::ApprovedLocalText,
            b"hit"
        ),
        Err(Error::Denied)
    );
    assert_eq!(i.revision(), rev);
}

#[test]
fn changed_or_removed_source_invalidates_old_grants_and_selections() {
    let (s, mut i) = fixture();
    let old = add(&mut i, &s, "a", b"hit old");
    let selection = i
        .search(
            &s,
            i.revision(),
            std::slice::from_ref(&old),
            "hit",
            budget(32, 4),
        )
        .unwrap();
    let new = add(&mut i, &s, "a", b"hit new");
    assert_ne!(old.hash, new.hash);
    assert_eq!(
        i.materialize(&s, std::slice::from_ref(&new), &selection, budget(32, 4))
            .err(),
        Some(Error::Stale)
    );
    assert_eq!(
        i.search(&s, i.revision(), &[old], "hit", budget(32, 4))
            .err(),
        Some(Error::Stale)
    );
    let rev = i.revision();
    i.remove(&s, rev, &new.label).unwrap();
    assert_eq!(
        i.search(&s, i.revision(), &[new], "hit", budget(32, 4))
            .err(),
        Some(Error::Stale)
    );
}

#[test]
fn unchanged_content_is_idempotent_and_stale_mutations_fail() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "a", b"hit");
    let rev = i.revision();
    assert_eq!(add(&mut i, &s, "a", b"hit"), r);
    assert_eq!(i.revision(), rev);
    assert_eq!(i.remove(&s, 0, &r.label), Err(Error::Stale));
    assert_eq!(
        i.upsert(&s, 0, r.label, Admission::ApprovedLocalText, b"new"),
        Err(Error::Stale)
    );
}

#[test]
fn invalid_text_and_oversized_lines_fail_without_partial_replacement() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "a", b"hit");
    let rev = i.revision();
    for bytes in [&[0xff][..], b"a\0b", b"a\x1bb"] {
        assert_eq!(
            i.upsert(
                &s,
                rev,
                r.label.clone(),
                Admission::ApprovedLocalText,
                bytes
            ),
            Err(Error::UnsupportedText)
        );
    }
    assert_eq!(
        i.upsert(
            &s,
            rev,
            r.label.clone(),
            Admission::ApprovedLocalText,
            &[b'x'; 17]
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        i.upsert(
            &s,
            rev,
            r.label.clone(),
            Admission::ApprovedLocalText,
            &[b'x'; 65]
        ),
        Err(Error::Capacity)
    );
    assert_eq!(i.revision(), rev);
    let sel = i
        .search(&s, rev, std::slice::from_ref(&r), "hit", budget(32, 4))
        .unwrap();
    assert_eq!(
        i.materialize(&s, &[r], &sel, budget(32, 4)).unwrap()[0].text,
        "hit"
    );
}

#[test]
fn aggregate_limits_reclaim_on_replace_and_remove() {
    let s = scope("chat");
    let mut i = Index::new(
        s.clone(),
        Limits {
            source_bytes: 8,
            index_bytes: 8,
            chunk_bytes: 8,
            chunk_lines: 1,
            sources: 2,
            chunks: 2,
        },
    )
    .unwrap();
    let a = add(&mut i, &s, "a", b"abcd");
    let b = add(&mut i, &s, "b", b"efgh");
    let rev = i.revision();
    assert_eq!(
        i.upsert(
            &s,
            rev,
            a.label.clone(),
            Admission::ApprovedLocalText,
            b"abcde"
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        i.upsert(
            &s,
            rev,
            a.label.clone(),
            Admission::ApprovedLocalText,
            b"a\nb"
        ),
        Err(Error::Capacity)
    );
    assert_eq!(
        i.upsert(&s, rev, label("c"), Admission::ApprovedLocalText, b""),
        Err(Error::Capacity)
    );
    let a = add(&mut i, &s, "a", b"a");
    i.remove(&s, i.revision(), &b.label).unwrap();
    let c = add(&mut i, &s, "c", b"1234567");
    let sel = i
        .search(&s, i.revision(), &[a, c], "123", budget(8, 2))
        .unwrap();
    assert_eq!(sel.bytes(), 7);
}

#[test]
fn malformed_queries_labels_limits_and_grants_are_rejected() {
    for bad in [
        "",
        "/etc/passwd",
        "a/../b",
        "a//b",
        "a/./b",
        "C:/a",
        "a\\b",
        "a. ",
        "x\0y",
    ] {
        assert_eq!(Label::parse(bad), Err(Error::Invalid));
    }
    let s = scope("chat");
    assert!(
        Index::new(
            s.clone(),
            Limits {
                chunk_bytes: 0,
                ..limits()
            }
        )
        .is_err()
    );
    let mut i = Index::new(s.clone(), limits()).unwrap();
    let r = add(&mut i, &s, "a", b"hit");
    let rev = i.revision();
    for q in ["", "  ", "hit\n"] {
        assert_eq!(
            i.search(&s, rev, std::slice::from_ref(&r), q, budget(32, 4))
                .err(),
            Some(Error::Invalid)
        );
    }
    assert_eq!(
        i.search(&s, rev, &[r.clone(), r.clone()], "hit", budget(32, 4))
            .err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        i.search(&s, rev, &[r], "hit", budget(0, 4)).err(),
        Some(Error::Invalid)
    );
}

#[test]
fn materialization_checks_budget_again_and_rejects_mismatched_index() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "a", b"hit");
    let sel = i
        .search(
            &s,
            i.revision(),
            std::slice::from_ref(&r),
            "hit",
            budget(32, 4),
        )
        .unwrap();
    assert_eq!(
        i.materialize(&s, std::slice::from_ref(&r), &sel, budget(2, 4))
            .err(),
        Some(Error::Capacity)
    );
    let mut j = Index::new(s.clone(), limits()).unwrap();
    let different = add(&mut j, &s, "a", b"different");
    assert_eq!(i.revision(), j.revision());
    assert_eq!(
        j.materialize(&s, &[different], &sel, budget(32, 4)).err(),
        Some(Error::Stale)
    );
}

#[test]
fn empty_source_produces_no_chunks_and_retrieval_never_guesses_tokens() {
    let (s, mut i) = fixture();
    let r = add(&mut i, &s, "empty", b"");
    let sel = i
        .search(&s, i.revision(), &[r], "x", budget(32, 4))
        .unwrap();
    assert_eq!(sel.bytes(), 0);
    assert!(sel.references().is_empty());
    assert_eq!(sel.omitted(), 0);
}
