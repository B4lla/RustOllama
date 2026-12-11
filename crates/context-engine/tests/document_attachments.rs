#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{
    self, Admission, Chunking, Index, Label, QueryBudget, SourceRef, content_hash,
};
use ai_context_engine::{Scope, document_attachments::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn source(name: &str, data: &[u8]) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(data),
    }
}
fn grant<'a>(s: &'a Scope, r: &'a SourceRef) -> Grant<'a> {
    Grant {
        scope: s,
        revision: 1,
        source: r,
        admission: AdmissionState::ApprovedLocal,
    }
}
fn limits() -> Limits {
    Limits {
        original_bytes: 128,
        page_bytes: 64,
        aggregate_bytes: 96,
        pages: 8,
    }
}
fn extractor(method: Method) -> Extractor {
    Extractor {
        executable_hash: [1; 32],
        configuration_hash: [2; 32],
        method,
    }
}
fn index(s: &Scope, chunk_bytes: usize, chunks: usize) -> Index {
    Index::new(
        s.clone(),
        retrieval::Limits {
            source_bytes: 256,
            index_bytes: 512,
            chunk_bytes,
            chunk_lines: 2,
            sources: 16,
            chunks,
        },
    )
    .unwrap()
}
fn budget() -> QueryBudget {
    QueryBudget {
        bytes: 256,
        chunks: 32,
    }
}
const PDF: &[u8] = b"%PDF-1.7 fixture only";

#[test]
fn long_lines_are_exact_utf8_slices_and_legacy_is_strict() {
    let s = scope("chat");
    let mut i = index(&s, 5, 32);
    let data = "a🦀bcdef\nfin\n";
    let label = Label::parse("file.txt").unwrap();
    assert_eq!(
        i.upsert(
            &s,
            0,
            label.clone(),
            Admission::ApprovedLocalText,
            data.as_bytes()
        ),
        Err(retrieval::Error::Capacity)
    );
    let r = i
        .upsert_with_chunking(
            &s,
            0,
            label,
            Admission::ApprovedLocalText,
            data.as_bytes(),
            Chunking::SplitLongLines,
        )
        .unwrap();
    // Different pieces of same line must both materialize correctly.
    for (q, range, cols) in [("🦀", 0..5, (1, 6)), ("bcdef", 5..10, (6, 11))] {
        let sel = i
            .search(&s, 1, std::slice::from_ref(&r), q, budget())
            .unwrap();
        let f = i
            .materialize(&s, std::slice::from_ref(&r), &sel, budget())
            .unwrap();
        assert_eq!(f[0].reference.byte_range(), range.clone());
        assert_eq!(f[0].reference.byte_columns(), cols);
        assert_eq!(f[0].reference.lines(), (1, 1));
        assert_eq!(f[0].text.as_bytes(), &data.as_bytes()[range]);
    }
}
#[test]
fn fragmentation_rejects_unsplittable_scalar_and_preserves_old_index() {
    let s = scope("chat");
    let mut i = index(&s, 3, 32);
    let label = Label::parse("a").unwrap();
    let old = i
        .upsert(&s, 0, label.clone(), Admission::ApprovedLocalText, b"hit")
        .unwrap();
    assert_eq!(
        i.upsert_with_chunking(
            &s,
            1,
            label,
            Admission::ApprovedLocalText,
            "🦀".as_bytes(),
            Chunking::SplitLongLines
        ),
        Err(retrieval::Error::Capacity)
    );
    assert_eq!(i.revision(), 1);
    assert_eq!(i.search(&s, 1, &[old], "hit", budget()).unwrap().bytes(), 3);
}
#[test]
fn changing_chunking_invalidates_old_selections_even_with_same_hash() {
    let s = scope("chat");
    let mut i = index(&s, 8, 32);
    let label = Label::parse("a").unwrap();
    let r = i
        .upsert(&s, 0, label.clone(), Admission::ApprovedLocalText, b"hit")
        .unwrap();
    let sel = i
        .search(&s, 1, std::slice::from_ref(&r), "hit", budget())
        .unwrap();
    let same = i
        .upsert_with_chunking(
            &s,
            1,
            label,
            Admission::ApprovedLocalText,
            b"hit",
            Chunking::SplitLongLines,
        )
        .unwrap();
    assert_eq!(r, same);
    assert_eq!(i.revision(), 2);
    assert_eq!(
        i.materialize(&s, &[same], &sel, budget()).err(),
        Some(retrieval::Error::Stale)
    );
}
#[test]
fn document_pages_have_exact_provenance_and_distinct_index_labels() {
    let s = scope("chat");
    let r = source("docs/manual.pdf", PDF);
    let g = grant(&s, &r);
    let mut d = Document::new(&s, 1, &r, &g, Media::Pdf, PDF, limits()).unwrap();
    let a = d
        .import(
            &g,
            Location::Page(1),
            extractor(Method::PdfText),
            r.hash,
            b"needle",
        )
        .unwrap()
        .clone();
    let b = d
        .import(
            &g,
            Location::Page(2),
            extractor(Method::PdfText),
            r.hash,
            b"needle",
        )
        .unwrap()
        .clone();
    assert_eq!(a.original, r);
    assert_eq!(a.reference.hash, b.reference.hash);
    assert_ne!(a.reference.label, b.reference.label);
    let mut i = index(&s, 4, 32);
    let ra = d.index_part(&g, Location::Page(1), &mut i, 0).unwrap();
    let rb = d.index_part(&g, Location::Page(2), &mut i, 1).unwrap();
    let sel = i
        .search(&s, 2, &[ra.clone(), rb.clone()], "need", budget())
        .unwrap();
    assert_eq!(sel.references().len(), 2);
    assert_eq!(
        i.materialize(&s, &[ra, rb], &sel, budget()).unwrap().len(),
        2
    );
}
#[test]
fn invalid_document_and_scope_fail_closed() {
    let s = scope("chat");
    let other = scope("other");
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    assert_eq!(
        Document::new(&other, 1, &r, &g, Media::Pdf, PDF, limits()).err(),
        Some(Error::Denied)
    );
    assert_eq!(
        Document::new(&s, 2, &r, &g, Media::Pdf, PDF, limits()).err(),
        Some(Error::Stale)
    );
    assert_eq!(
        Document::new(&s, 1, &r, &g, Media::Pdf, b"changed", limits()).err(),
        Some(Error::Stale)
    );
    let fake = source("a.pdf", b"text");
    let fg = grant(&s, &fake);
    assert_eq!(
        Document::new(&s, 1, &fake, &fg, Media::Pdf, b"text", limits()).err(),
        Some(Error::Unsupported)
    );
}
#[test]
fn wrong_method_location_hash_or_duplicate_never_mutates() {
    let s = scope("chat");
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    let mut d = Document::new(&s, 1, &r, &g, Media::Pdf, PDF, limits()).unwrap();
    for (loc, m, h, e) in [
        (Location::Page(0), Method::PdfText, r.hash, Error::Invalid),
        (Location::Page(9), Method::PdfText, r.hash, Error::Invalid),
        (Location::Image, Method::Ocr, r.hash, Error::Invalid),
        (Location::Page(1), Method::Caption, r.hash, Error::Invalid),
        (Location::Page(1), Method::PdfText, [9; 32], Error::Stale),
    ] {
        assert_eq!(d.import(&g, loc, extractor(m), h, b"text").err(), Some(e));
    }
    d.import(
        &g,
        Location::Page(1),
        extractor(Method::PdfText),
        r.hash,
        b"text",
    )
    .unwrap();
    assert_eq!(
        d.import(
            &g,
            Location::Page(1),
            extractor(Method::Ocr),
            r.hash,
            b"new"
        )
        .err(),
        Some(Error::Duplicate)
    );
    assert_eq!(d.preview(&g, Location::Page(1), 10).unwrap(), "text");
}
#[test]
fn aggregate_and_per_page_caps_empty_and_invalid_text() {
    let s = scope("chat");
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    let mut d = Document::new(&s, 1, &r, &g, Media::Pdf, PDF, limits()).unwrap();
    assert_eq!(
        d.import(
            &g,
            Location::Page(1),
            extractor(Method::PdfText),
            r.hash,
            &[b'x'; 65]
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        d.import(
            &g,
            Location::Page(1),
            extractor(Method::PdfText),
            r.hash,
            b"\x0c"
        )
        .err(),
        Some(Error::Encoding)
    );
    assert!(
        d.import(
            &g,
            Location::Page(1),
            extractor(Method::PdfText),
            r.hash,
            b""
        )
        .unwrap()
        .empty
    );
    d.import(
        &g,
        Location::Page(2),
        extractor(Method::PdfText),
        r.hash,
        &[b'x'; 64],
    )
    .unwrap();
    assert_eq!(
        d.import(
            &g,
            Location::Page(3),
            extractor(Method::PdfText),
            r.hash,
            &[b'x'; 33]
        )
        .err(),
        Some(Error::Capacity)
    );
    assert_eq!(
        d.derivative(&g, Location::Page(3)).err(),
        Some(Error::Missing)
    );
}
#[test]
fn revoked_grants_block_derivative_reads_and_indexing() {
    let s = scope("chat");
    let r = source("a.pdf", PDF);
    let mut g = grant(&s, &r);
    let mut d = Document::new(&s, 1, &r, &g, Media::Pdf, PDF, limits()).unwrap();
    d.import(
        &g,
        Location::Page(1),
        extractor(Method::Ocr),
        r.hash,
        b"ocr",
    )
    .unwrap();
    assert_eq!(
        d.derivative(&g, Location::Page(1))
            .unwrap()
            .extractor
            .method,
        Method::Ocr
    );
    g.admission = AdmissionState::Revoked;
    assert_eq!(d.preview(&g, Location::Page(1), 10), Err(Error::Denied));
    let mut i = index(&s, 8, 32);
    assert_eq!(
        d.index_part(&g, Location::Page(1), &mut i, 0),
        Err(Error::Denied)
    );
}
#[test]
fn caption_and_ocr_are_not_pdf_text() {
    let s = scope("chat");
    let data = b"\x89PNG\r\n\x1a\nfixture";
    let r = source("a.png", data);
    let g = grant(&s, &r);
    let mut d = Document::new(&s, 1, &r, &g, Media::Image, data, limits()).unwrap();
    assert_eq!(
        d.import(
            &g,
            Location::Image,
            extractor(Method::PdfText),
            r.hash,
            b"fake"
        )
        .err(),
        Some(Error::Invalid)
    );
    assert_eq!(
        d.import(
            &g,
            Location::Image,
            extractor(Method::Caption),
            r.hash,
            b"description"
        )
        .unwrap()
        .extractor
        .method,
        Method::Caption
    );
}
#[cfg(feature = "document-lab")]
#[test]
fn pdf_adapter_rejects_untrusted_before_reading_executable_or_stage() {
    use ai_context_engine::pdf_extractor::{Error as PdfError, InputTrust, Plan};
    use std::path::Path;
    let s = scope("chat");
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    let d = Document::new(&s, 1, &r, &g, Media::Pdf, PDF, limits()).unwrap();
    assert_eq!(
        Plan::prepare(
            &d,
            &g,
            1,
            InputTrust::Untrusted,
            Path::new("missing"),
            [1; 32],
            Path::new("missing"),
            1000,
            64
        )
        .err(),
        Some(PdfError::Denied)
    );
}
