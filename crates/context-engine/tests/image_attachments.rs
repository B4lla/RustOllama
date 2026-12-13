#![cfg(feature = "image-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Label, SourceRef, content_hash};
use ai_context_engine::{Scope, image_attachments::*};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use image::{DynamicImage, ImageFormat};
use std::io::Cursor;

fn scope(chat: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: None,
        conversation: ConversationId::parse(chat).unwrap(),
    }
}
fn fixture(format: ImageFormat) -> Vec<u8> {
    let mut out = Cursor::new(Vec::new());
    DynamicImage::new_rgb8(8, 4)
        .write_to(&mut out, format)
        .unwrap();
    out.into_inner()
}
fn source(name: &str, bytes: &[u8]) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(bytes),
    }
}
fn grant<'a>(s: &'a Scope, r: &'a SourceRef) -> ImageGrant<'a> {
    ImageGrant {
        scope: s,
        revision: 1,
        source: r,
        admission: MediaAdmission::ApprovedLocalImage,
    }
}
fn limits() -> Limits {
    Limits {
        encoded_bytes: 1024 * 1024,
        pixels: 100,
        edge: 32,
        decoder_alloc: 1024 * 1024,
    }
}

#[test]
fn formats_decode_and_mime_match() {
    let s = scope("chat");
    for (name, fmt, mime) in [
        ("a.png", ImageFormat::Png, "image/png"),
        ("a.JPG", ImageFormat::Jpeg, "image/jpeg"),
        ("a.webp", ImageFormat::WebP, "image/webp"),
    ] {
        let bytes = fixture(fmt);
        let r = source(name, &bytes);
        let g = grant(&s, &r);
        let image = decode(&s, 1, &r, &g, &bytes, limits()).unwrap();
        let m = image.metadata(&g).unwrap();
        assert_eq!((m.width, m.height), (8, 4));
        assert_eq!(m.format.mime(), mime);
        assert_eq!(m.encoded_bytes, bytes.len());
    }
}
#[test]
fn denied_stale_or_changed_bytes_never_decode() {
    let s = scope("chat");
    let other = scope("other");
    let bytes = fixture(ImageFormat::Png);
    let r = source("a.png", &bytes);
    assert!(matches!(
        decode(&s, 1, &r, &grant(&other, &r), &bytes, limits()),
        Err(Error::Denied)
    ));
    let mut g = grant(&s, &r);
    g.admission = MediaAdmission::Sensitive;
    assert!(matches!(
        decode(&s, 1, &r, &g, &bytes, limits()),
        Err(Error::Denied)
    ));
    g.admission = MediaAdmission::ApprovedLocalImage;
    assert!(matches!(
        decode(&s, 2, &r, &g, &bytes, limits()),
        Err(Error::Stale)
    ));
    assert!(matches!(
        decode(&s, 1, &r, &g, b"changed", limits()),
        Err(Error::Stale)
    ));
}
#[test]
fn misleading_extension_and_truncated_container_rejected() {
    let s = scope("chat");
    let mut bytes = fixture(ImageFormat::Png);
    let r = source("fake.jpeg", &bytes);
    assert!(matches!(
        decode(&s, 1, &r, &grant(&s, &r), &bytes, limits()),
        Err(Error::FormatMismatch)
    ));
    bytes.pop();
    let r = source("broken.png", &bytes);
    assert!(matches!(
        decode(&s, 1, &r, &grant(&s, &r), &bytes, limits()),
        Err(Error::Malformed)
    ));
}
#[test]
fn pixel_and_encoded_budgets_are_independent() {
    let s = scope("chat");
    let bytes = fixture(ImageFormat::Png);
    let r = source("a.png", &bytes);
    let g = grant(&s, &r);
    let mut l = limits();
    l.pixels = 31;
    assert!(matches!(
        decode(&s, 1, &r, &g, &bytes, l),
        Err(Error::TooLarge)
    ));
    l = limits();
    l.encoded_bytes = bytes.len() - 1;
    assert!(matches!(
        decode(&s, 1, &r, &g, &bytes, l),
        Err(Error::TooLarge)
    ));
    l = limits();
    l.decoder_alloc = 255;
    assert!(matches!(
        decode(&s, 1, &r, &g, &bytes, l),
        Err(Error::TooLarge) | Err(Error::Decode)
    ));
}
#[test]
fn apng_marker_is_not_silently_flattened() {
    let s = scope("chat");
    let mut bytes = fixture(ImageFormat::Png);
    // Synthetic marker, CRC intentionally irrelevant: reject before codec.
    bytes.splice(
        33..33,
        [
            0, 0, 0, 8, b'a', b'c', b'T', b'L', 0, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0,
        ],
    );
    let r = source("animated.png", &bytes);
    assert!(matches!(
        decode(&s, 1, &r, &grant(&s, &r), &bytes, limits()),
        Err(Error::Animated)
    ));
}
#[test]
fn thumbnail_is_lazy_explicit_and_never_upscales() {
    let s = scope("chat");
    let bytes = fixture(ImageFormat::Png);
    let r = source("a.png", &bytes);
    let mut g = grant(&s, &r);
    let image = decode(&s, 1, &r, &g, &bytes, limits()).unwrap();
    assert!(matches!(
        image.thumbnail(
            &g,
            ThumbnailRequest {
                max_edge: 4,
                allow_downscale: false
            }
        ),
        Err(Error::Denied)
    ));
    let thumb = image
        .thumbnail(
            &g,
            ThumbnailRequest {
                max_edge: 4,
                allow_downscale: true,
            },
        )
        .unwrap();
    assert_eq!(thumb.dimensions(), (4, 2));
    assert_eq!(thumb.rgba().len(), 32);
    assert_eq!(
        image
            .thumbnail(
                &g,
                ThumbnailRequest {
                    max_edge: 32,
                    allow_downscale: false
                }
            )
            .unwrap()
            .dimensions(),
        (8, 4)
    );
    g.admission = MediaAdmission::Revoked;
    assert!(matches!(image.metadata(&g), Err(Error::Denied)));
}
#[test]
fn vision_requires_exact_verified_model_and_projector() {
    let s = scope("chat");
    let bytes = fixture(ImageFormat::Png);
    let r = source("a.png", &bytes);
    let g = grant(&s, &r);
    let image = decode(&s, 1, &r, &g, &bytes, limits()).unwrap();
    assert_eq!(
        route(&image, &g, Vision::Unknown, [1; 32], None, true).unwrap(),
        Route::OfferExplicitTextExtraction
    );
    assert_eq!(
        route(&image, &g, Vision::Unsupported, [1; 32], None, false).unwrap(),
        Route::Unavailable
    );
    let v = Vision::VerifiedLocal {
        model: [1; 32],
        projector: [2; 32],
    };
    assert_eq!(
        route(&image, &g, v, [1; 32], Some([2; 32]), false).unwrap(),
        Route::LocalVisionCandidate
    );
    assert_eq!(
        route(&image, &g, v, [1; 32], Some([3; 32]), true),
        Err(Error::Stale)
    );
}

#[test]
fn png_candidate_is_explicit_bounded_and_revocation_checked() {
    let s = scope("chat");
    let bytes = fixture(ImageFormat::Jpeg);
    let r = source("source.jpeg", &bytes);
    let mut g = grant(&s, &r);
    let image = decode(&s, 1, &r, &g, &bytes, limits()).unwrap();
    assert!(matches!(
        image.png_candidate(
            &g,
            ThumbnailRequest {
                max_edge: 4,
                allow_downscale: false
            },
            4096
        ),
        Err(Error::Denied)
    ));
    assert!(matches!(
        image.png_candidate(
            &g,
            ThumbnailRequest {
                max_edge: 512,
                allow_downscale: true
            },
            1
        ),
        Err(Error::TooLarge)
    ));
    assert!(matches!(
        image.png_candidate(
            &g,
            ThumbnailRequest {
                max_edge: 513,
                allow_downscale: true
            },
            4096
        ),
        Err(Error::InvalidLimits)
    ));
    let png = image
        .png_candidate(
            &g,
            ThumbnailRequest {
                max_edge: 4,
                allow_downscale: true,
            },
            4096,
        )
        .unwrap();
    assert_eq!(png.dimensions(), (4, 2));
    assert_eq!(png.source(), &r);
    let out = png.preview(&g).unwrap();
    assert_eq!(png.hash(), content_hash(out));
    assert_ne!(png.hash(), r.hash);
    assert_eq!(image::guess_format(out).unwrap(), ImageFormat::Png);
    g.admission = MediaAdmission::Revoked;
    assert!(matches!(png.preview(&g), Err(Error::Denied)));
    g.admission = MediaAdmission::ApprovedLocalImage;
    g.revision = 2;
    assert!(matches!(png.preview(&g), Err(Error::Stale)));
}
