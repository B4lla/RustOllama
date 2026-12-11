#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Label, SourceRef, content_hash};
use ai_context_engine::{
    Category, Confidentiality, Scope, attachment_draft as a, diff_context as d,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, WorkspaceId};
fn scope(n: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(n).unwrap(),
    }
}
fn label(n: &str) -> Label {
    Label::parse(n).unwrap()
}
fn candidate(id: &str, media: a::Media, status: a::Status, bytes: Option<u64>) -> a::Candidate {
    a::Candidate {
        id: label(id),
        source: SourceRef {
            label: label(id),
            hash: [1; 32],
        },
        origin: a::Origin::Drop,
        media,
        bytes,
        status,
    }
}
fn model(vision: bool) -> a::Model {
    a::Model {
        binding: [2; 32],
        verified_local_vision: vision,
    }
}
#[test]
fn draft_requires_approved_source_and_verified_vision() {
    let s = scope("chat");
    let mut x = a::Draft::new(s.clone(), 1, model(false), 128).unwrap();
    let img = candidate("a.png", a::Media::Image, a::Status::ApprovedLocal, Some(64));
    let secret = candidate("secret", a::Media::Text, a::Status::Sensitive, Some(64));
    let t = x
        .refresh(&s, x.token(), 1, model(false), vec![img, secret])
        .unwrap();
    assert_eq!(
        x.choose(&s, t, &label("a.png"), a::Intent::LocalVision),
        Err(a::Error::Denied)
    );
    assert_eq!(
        x.choose(&s, t, &label("secret"), a::Intent::Reference),
        Err(a::Error::Denied)
    );
    let t = x
        .choose(&s, t, &label("a.png"), a::Intent::LocalOcr)
        .unwrap();
    let reviewed = x.review(&s, t).unwrap();
    assert_eq!(reviewed.known_bytes(), 64);
    assert_eq!(x.consume(&s, reviewed, |_| false), Err(a::Error::Denied));
}
#[test]
fn review_invalidated_by_catalog_and_model_change() {
    let s = scope("chat");
    let mut x = a::Draft::new(s.clone(), 1, model(true), 128).unwrap();
    let img = candidate("a.png", a::Media::Image, a::Status::ApprovedLocal, Some(64));
    let t = x
        .refresh(&s, x.token(), 1, model(true), vec![img.clone()])
        .unwrap();
    let t = x.choose(&s, t, &img.id, a::Intent::LocalVision).unwrap();
    let reviewed = x.review(&s, t).unwrap();
    let t = x.refresh(&s, t, 2, model(false), vec![img]).unwrap();
    assert_eq!(x.consume(&s, reviewed, |_| true), Err(a::Error::Stale));
    assert_eq!(x.review(&s, t).err(), Some(a::Error::NotReviewed));
}
#[test]
fn folder_is_reference_only_and_budget_is_atomic() {
    let s = scope("chat");
    let mut x = a::Draft::new(s.clone(), 1, model(true), 64).unwrap();
    let folder = candidate("src", a::Media::Folder, a::Status::ApprovedLocal, None);
    let a1 = candidate("a", a::Media::Text, a::Status::ApprovedLocal, Some(48));
    let b = candidate("b", a::Media::Text, a::Status::ApprovedLocal, Some(48));
    let t = x
        .refresh(&s, x.token(), 1, model(true), vec![folder, a1, b])
        .unwrap();
    assert_eq!(
        x.choose(&s, t, &label("src"), a::Intent::LocalIndex),
        Err(a::Error::Denied)
    );
    let t = x
        .choose(&s, t, &label("src"), a::Intent::Reference)
        .unwrap();
    let t = x.choose(&s, t, &label("a"), a::Intent::LocalIndex).unwrap();
    assert_eq!(
        x.choose(&s, t, &label("b"), a::Intent::LocalIndex),
        Err(a::Error::Capacity)
    );
    assert_eq!(x.token(), t);
    assert_eq!(x.review(&s, t).unwrap().choices().len(), 2);
}
#[test]
fn diff_exact_hunks_scope_revision_and_budget() {
    let s = scope("chat");
    let raw = "@@ -1 +1 @@\n-old\n+new\n@@ -3 +3 @@\n-a\n+b\n";
    let split = raw.find("@@ -3").unwrap();
    let identity = d::Identity {
        repository: [1; 32],
        base_snapshot: [2; 32],
        target_snapshot: [3; 32],
        comparison: d::Comparison::Working,
        old_path: Some(label("a.rs")),
        new_path: Some(label("a.rs")),
        capture: content_hash(raw.as_bytes()),
    };
    let mut g = d::Grant {
        scope: &s,
        revision: 1,
        identity: &identity,
        approved_local: true,
    };
    let hunks = vec![
        d::Hunk {
            bytes: 0..split,
            old_start: 1,
            old_count: 1,
            new_start: 1,
            new_count: 1,
        },
        d::Hunk {
            bytes: split..raw.len(),
            old_start: 3,
            old_count: 1,
            new_start: 3,
            new_count: 1,
        },
    ];
    let cap = d::Capture::new(&s, 1, &identity, &g, raw, hunks).unwrap();
    let ev = || EvidenceId::parse("diff-evidence").unwrap();
    let selected = cap.select(&g, raw, &[1], 64, 1, ev()).unwrap();
    assert_eq!(selected[0].text(), &raw[split..]);
    assert_eq!(selected[0].item().category, Category::File);
    assert_eq!(
        selected[0].item().confidentiality,
        Confidentiality::LocalOnly
    );
    assert_eq!(
        cap.select(&g, raw, &[0, 1], 1, 2, ev()).err(),
        Some(d::Error::Capacity)
    );
    assert_eq!(
        cap.select(&g, raw, &[0, 0], 64, 2, ev()).err(),
        Some(d::Error::Invalid)
    );
    assert_eq!(
        cap.select(&g, "changed", &[0], 64, 1, ev()).err(),
        Some(d::Error::Stale)
    );
    g.approved_local = false;
    assert_eq!(
        cap.select(&g, raw, &[0], 64, 1, ev()).err(),
        Some(d::Error::Denied)
    );
}
#[cfg(feature = "image-lab")]
#[test]
fn vision_binding_payload_and_caption_receipt() {
    use ai_context_engine::{
        document_attachments as doc, image_attachments as im, multimodal_context as v,
    };
    use std::io::Cursor;
    let s = scope("chat");
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(4, 2)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    let bytes = bytes.into_inner();
    let src = SourceRef {
        label: label("a.png"),
        hash: content_hash(&bytes),
    };
    let mut g = im::ImageGrant {
        scope: &s,
        revision: 1,
        source: &src,
        admission: im::MediaAdmission::ApprovedLocalImage,
    };
    let img = im::decode(
        &s,
        1,
        &src,
        &g,
        &bytes,
        im::Limits {
            encoded_bytes: 1024,
            pixels: 64,
            edge: 16,
            decoder_alloc: 1024,
        },
    )
    .unwrap();
    let b = v::Binding {
        model: [1; 32],
        projector: [2; 32],
        runtime: [3; 32],
        configuration: [4; 32],
    };
    let lim = v::Limits {
        max_edge: 2,
        max_rgba_bytes: 8,
        allow_downscale: true,
    };
    assert_eq!(
        v::Request::prepare(
            &img,
            &g,
            v::Capability::Unknown,
            b,
            v::Purpose::Caption,
            lim
        )
        .err(),
        Some(v::Error::Denied)
    );
    assert_eq!(
        v::Request::prepare(
            &img,
            &g,
            v::Capability::VerifiedLocal(b),
            b,
            v::Purpose::Caption,
            v::Limits {
                allow_downscale: false,
                ..lim
            }
        )
        .err(),
        Some(v::Error::Denied)
    );
    let request = v::Request::prepare(
        &img,
        &g,
        v::Capability::VerifiedLocal(b),
        b,
        v::Purpose::Caption,
        lim,
    )
    .unwrap();
    assert_eq!(request.dimensions(), (2, 1));
    assert!(request.downscaled());
    assert_eq!(request.pixels(&g, b).unwrap().len(), 8);
    assert_eq!(
        request.pixels(
            &g,
            v::Binding {
                model: [9; 32],
                ..b
            }
        ),
        Err(v::Error::Stale)
    );
    let dg = doc::Grant {
        scope: &s,
        revision: 1,
        source: &src,
        admission: doc::AdmissionState::ApprovedLocal,
    };
    let mut d = doc::Document::new(
        &s,
        1,
        &src,
        &dg,
        doc::Media::Image,
        &bytes,
        doc::Limits {
            original_bytes: 1024,
            page_bytes: 64,
            aggregate_bytes: 64,
            pages: 1,
        },
    )
    .unwrap();
    let receipt = v::CaptionReceipt {
        request: request.fingerprint(),
        binding: b,
        output_hash: content_hash(b"description"),
        text: b"description",
    };
    let derivative = request
        .import_caption(&g, b, &mut d, &dg, receipt, || true)
        .unwrap();
    assert_eq!(derivative.extractor.method, doc::Method::Caption);
    g.admission = im::MediaAdmission::Revoked;
    assert_eq!(request.pixels(&g, b), Err(v::Error::Denied));
}
