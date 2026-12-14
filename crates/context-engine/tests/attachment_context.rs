#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Label, SourceRef, content_hash};
use ai_context_engine::{
    Category, Confidentiality, Scope, attachment_context as c, document_attachments as d,
};
use ai_domain::{ConversationId, EvidenceId, Observation, OwnerId, WorkspaceId};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn source(name: &str, data: &[u8]) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(data),
    }
}
fn grant<'a>(s: &'a Scope, r: &'a SourceRef) -> d::Grant<'a> {
    d::Grant {
        scope: s,
        revision: 1,
        source: r,
        admission: d::AdmissionState::ApprovedLocal,
    }
}
fn limits() -> d::Limits {
    d::Limits {
        original_bytes: 128,
        page_bytes: 64,
        aggregate_bytes: 128,
        pages: 8,
    }
}
fn evidence() -> EvidenceId {
    EvidenceId::parse("evidence-1").unwrap()
}
const PDF: &[u8] = b"%PDF-1.7 fixture";
#[test]
fn ocr_context_is_local_data_with_unknown_tokens_and_exact_derivative_hash() {
    let s = scope();
    let r = source("a.pdf", PDF);
    let mut g = grant(&s, &r);
    let mut doc = d::Document::new(&s, 1, &r, &g, d::Media::Pdf, PDF, limits()).unwrap();
    doc.import(
        &g,
        d::Location::Page(1),
        d::Extractor {
            executable_hash: [1; 32],
            configuration_hash: [2; 32],
            method: d::Method::Ocr,
        },
        r.hash,
        "hello α".as_bytes(),
    )
    .unwrap();
    let x = c::document(&doc, &g, d::Location::Page(1), 0..5, 5, evidence()).unwrap();
    assert_eq!(x.origin(), c::Origin::PageOcr(1));
    assert_eq!(x.text(), "hello");
    assert_eq!(x.original(), &r);
    assert_eq!(x.item().category, Category::Attachment);
    assert_eq!(x.item().confidentiality, Confidentiality::LocalOnly);
    assert_eq!(x.item().content, content_hash(b"hello"));
    assert_eq!(x.item().tokens, Observation::Unknown);
    assert_eq!(
        c::document(&doc, &g, d::Location::Page(1), 0..5, 4, evidence()).err(),
        Some(c::Error::Capacity)
    );
    assert_eq!(
        c::document(&doc, &g, d::Location::Page(1), 6..7, 4, evidence()).err(),
        Some(c::Error::Invalid)
    );
    g.admission = d::AdmissionState::Revoked;
    assert_eq!(
        c::document(&doc, &g, d::Location::Page(1), 0..5, 5, evidence()).err(),
        Some(c::Error::Document(d::Error::Denied))
    );
}
#[test]
fn context_identity_distinguishes_pages_and_methods() {
    let s = scope();
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    let mut doc = d::Document::new(&s, 1, &r, &g, d::Media::Pdf, PDF, limits()).unwrap();
    for (n, m) in [(1, d::Method::PdfText), (2, d::Method::Ocr)] {
        doc.import(
            &g,
            d::Location::Page(n),
            d::Extractor {
                executable_hash: [1; 32],
                configuration_hash: [2; 32],
                method: m,
            },
            r.hash,
            b"hello",
        )
        .unwrap();
    }
    let a = c::document(&doc, &g, d::Location::Page(1), 0..5, 5, evidence()).unwrap();
    let b = c::document(&doc, &g, d::Location::Page(2), 0..5, 5, evidence()).unwrap();
    assert_ne!(a.item().id, b.item().id);
    assert_ne!(a.provenance(), b.provenance());
    assert_eq!(a.item().content, b.item().content);
}
#[cfg(feature = "ocr-lab")]
#[test]
fn untrusted_raster_and_ocr_rejected_before_path_access() {
    use ai_context_engine::{
        image_attachments as im, ocr_extractor as o, pdf_extractor::InputTrust,
    };
    use std::path::Path;
    let s = scope();
    let r = source("a.pdf", PDF);
    let g = grant(&s, &r);
    let doc = d::Document::new(&s, 1, &r, &g, d::Media::Pdf, PDF, limits()).unwrap();
    let img = im::Limits {
        encoded_bytes: 128,
        pixels: 100,
        edge: 10,
        decoder_alloc: 1024,
    };
    let process = o::ProcessLimits {
        timeout_ms: 1000,
        output_bytes: 64,
    };
    let prog = || o::Program {
        path: Path::new("missing"),
        hash: [1; 32],
    };
    let opts = o::OcrOptions {
        language: o::Language::Spanish,
        traineddata_hash: [2; 32],
        segmentation: o::Segmentation::SingleBlock,
        process,
    };
    assert_eq!(
        o::RasterPlan::prepare(
            &doc,
            &g,
            1,
            InputTrust::Untrusted,
            prog(),
            Path::new("missing"),
            10,
            img,
            process
        )
        .err(),
        Some(o::Error::Denied)
    );
    assert_eq!(
        o::OcrPlan::image(
            &doc,
            &g,
            InputTrust::Untrusted,
            prog(),
            Path::new("missing"),
            img,
            opts
        )
        .err(),
        Some(o::Error::Denied)
    );
}
#[cfg(feature = "fts-lab")]
#[tokio::test]
async fn document_bridge_revalidates_fts_selection_and_revocation() {
    use ai_context_engine::persistent_retrieval as p;
    use ai_context_engine::retrieval::{Admission, Limits, QueryBudget};
    use sqlx::{Connection, SqliteConnection};
    let s = scope();
    let r = source("a.pdf", PDF);
    let mut g = grant(&s, &r);
    let mut doc = d::Document::new(&s, 1, &r, &g, d::Media::Pdf, PDF, limits()).unwrap();
    doc.import(
        &g,
        d::Location::Page(1),
        d::Extractor {
            executable_hash: [1; 32],
            configuration_hash: [2; 32],
            method: d::Method::Ocr,
        },
        r.hash,
        b"hello",
    )
    .unwrap();
    let mut i = p::IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        Limits {
            source_bytes: 128,
            index_bytes: 512,
            chunk_bytes: 64,
            chunk_lines: 2,
            sources: 8,
            chunks: 16,
        },
    )
    .await
    .unwrap();
    let (reference, rev) = i
        .index_document_part(&doc, &g, d::Location::Page(1), 0, None, || false)
        .await
        .unwrap();
    assert_eq!(rev, 1);
    assert_eq!(reference.original, r);
    let pg = p::Grant {
        scope: &s,
        reference: &reference,
        admission: Admission::ApprovedLocalText,
    };
    let sel = i
        .search(
            &s,
            1,
            &[pg],
            None,
            "hello",
            QueryBudget {
                bytes: 64,
                chunks: 4,
            },
            || false,
        )
        .await
        .unwrap();
    let item = i
        .document_context(&doc, &g, d::Location::Page(1), &sel, 0, 64, evidence())
        .await
        .unwrap();
    assert_eq!(item.text(), "hello");
    assert_eq!(item.provenance(), reference.provenance);
    g.admission = d::AdmissionState::Revoked;
    assert!(
        i.document_context(&doc, &g, d::Location::Page(1), &sel, 0, 64, evidence())
            .await
            .is_err()
    );
    assert_eq!(i.withdraw_original(&s, 1, &r).await, Ok((2, 1)));
}

fn ledger(s: &Scope) -> ai_context_engine::Ledger {
    use ai_context_engine::{Binding, Budget, Ledger};
    Ledger::new(
        s.clone(),
        Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        Budget {
            window: 1024,
            output_reserve: 128,
            margin: 32,
        },
        vec![],
    )
    .unwrap()
}
fn terminal_capture<'a>(r: &'a SourceRef, text: &'a str) -> c::TerminalCapture<'a> {
    c::TerminalCapture {
        source: r,
        run: [4; 32],
        command: [5; 32],
        stream: c::Stream::Stdout,
        completion: c::Completion::Exited(0),
        truncated: false,
        text,
    }
}
#[test]
fn terminal_capture_exact_stream_and_provenance() {
    let s = scope();
    let r = source("terminal/run.log", b"hello");
    let mut cap = terminal_capture(&r, "hello");
    let a = c::terminal(&s, 1, &cap, true, 0..5, 5, evidence()).unwrap();
    cap.stream = c::Stream::Stderr;
    let b = c::terminal(&s, 1, &cap, true, 0..5, 5, evidence()).unwrap();
    assert_ne!(a.item().id, b.item().id);
    assert_eq!(b.origin(), c::Origin::TerminalOutput(c::Stream::Stderr));
    assert_eq!(b.item().confidentiality, Confidentiality::LocalOnly);
    cap.truncated = true;
    let z = c::terminal(&s, 1, &cap, true, 0..5, 5, evidence()).unwrap();
    assert_ne!(b.provenance(), z.provenance());
    assert_eq!(
        c::terminal(&s, 1, &cap, false, 0..5, 5, evidence()).err(),
        Some(c::Error::Denied)
    );
    cap.text = "other";
    assert_eq!(
        c::terminal(&s, 1, &cap, true, 0..5, 5, evidence()).err(),
        Some(c::Error::Stale)
    );
}
#[test]
fn atomic_context_batch_and_exact_withdrawal() {
    use ai_context_engine::{Activity, attachment_lifecycle as life};
    let s = scope();
    let r = source("terminal/run.log", b"hello world");
    let cap = terminal_capture(&r, "hello world");
    let mut reg = life::Registry::new(s.clone(), 8).unwrap();
    reg.register(&s, 0, r.clone(), true).unwrap();
    let lease = reg.lease(&s, &r).unwrap();
    let mut l = ledger(&s);
    let before = l.current().fingerprint();
    let part = |range| c::terminal(&s, 1, &cap, true, range, 16, evidence()).unwrap();
    assert_eq!(
        c::attach(
            &mut l,
            before,
            1,
            &reg,
            &lease,
            vec![part(0..5), part(0..5)],
            Activity::Idle,
            |_| true
        )
        .err(),
        Some(c::LedgerError::Context(ai_context_engine::Error::Duplicate))
    );
    assert_eq!(l.current().fingerprint(), before);
    assert_eq!(
        c::attach(
            &mut l,
            before,
            1,
            &reg,
            &lease,
            vec![part(0..5)],
            Activity::Idle,
            |_| false
        )
        .err(),
        Some(c::LedgerError::Denied)
    );
    assert_eq!(l.current().fingerprint(), before);
    let attached = c::attach(
        &mut l,
        before,
        1,
        &reg,
        &lease,
        vec![part(0..5), part(6..11)],
        Activity::Idle,
        |_| true,
    )
    .unwrap();
    assert_eq!(l.current().active().len(), 2);
    let fingerprint = l.current().fingerprint();
    let ticket = reg.revoke(&s, reg.epoch(), &r).unwrap();
    assert!(
        c::attach(
            &mut l,
            fingerprint,
            1,
            &reg,
            &lease,
            vec![part(0..5)],
            Activity::Idle,
            |_| true
        )
        .is_err()
    );
    assert!(
        c::detach(
            &mut l,
            fingerprint,
            &reg,
            &ticket,
            &attached,
            Activity::Idle
        )
        .unwrap()
    );
    assert!(l.current().active().is_empty());
    assert!(attached.ids().all(|id| l.item(id).is_none()));
    let after = l.current().fingerprint();
    assert!(!c::detach(&mut l, after, &reg, &ticket, &attached, Activity::Idle).unwrap());
}
#[test]
fn stale_context_and_wrong_withdrawal_do_not_mutate() {
    use ai_context_engine::{Activity, attachment_lifecycle as life};
    let s = scope();
    let r = source("terminal/a.log", b"one");
    let other = source("terminal/b.log", b"two");
    let cap = terminal_capture(&r, "one");
    let mut reg = life::Registry::new(s.clone(), 8).unwrap();
    reg.register(&s, 0, r.clone(), true).unwrap();
    reg.register(&s, reg.epoch(), other.clone(), true).unwrap();
    let lease = reg.lease(&s, &r).unwrap();
    let mut l = ledger(&s);
    let before = l.current().fingerprint();
    let part = || c::terminal(&s, 1, &cap, true, 0..3, 3, evidence()).unwrap();
    assert_eq!(
        c::attach(
            &mut l,
            before,
            2,
            &reg,
            &lease,
            vec![part()],
            Activity::Idle,
            |_| true
        )
        .err(),
        Some(c::LedgerError::Stale)
    );
    let attached = c::attach(
        &mut l,
        before,
        1,
        &reg,
        &lease,
        vec![part()],
        Activity::Idle,
        |_| true,
    )
    .unwrap();
    let now = l.current().fingerprint();
    let ticket = reg.revoke(&s, reg.epoch(), &other).unwrap();
    assert_eq!(
        c::detach(&mut l, now, &reg, &ticket, &attached, Activity::Idle),
        Err(c::LedgerError::Denied)
    );
    assert_eq!(
        c::detach(&mut l, before, &reg, &ticket, &attached, Activity::Idle),
        Err(c::LedgerError::Stale)
    );
    assert_eq!(l.current().fingerprint(), now);
}
