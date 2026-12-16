#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_model_store::upstream::{Error, Payload, Plan, Query, Review};
const SHA: &str = "0123456789012345678901234567890123456789";
const BLOB: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
fn hf() -> Query {
    Query::HfRevision {
        repo: "org/model".into(),
        revision: SHA.into(),
    }
}
fn body(gated: bool) -> Vec<u8> {
    serde_json::to_vec(&serde_json::json!({"id":"org/model","sha":SHA,"private":false,"gated":gated,"cardData":{"license":"apache-2.0"},"siblings":[{"rfilename":"model.gguf","size":100,"lfs":{"sha256":BLOB,"size":100}}]})).unwrap()
}
fn review(s: &ai_model_store::upstream::Snapshot, name: &str) -> Review {
    Review {
        snapshot: s.fingerprint(),
        artifact: name.into(),
        publisher: "Publisher".into(),
        license: "apache-2.0".into(),
        architecture: "llama".into(),
        quantization: "q4".into(),
        provenance: [2; 32],
        standalone_verified: true,
    }
}
#[test]
fn hf_exact_revision_artifact_review_and_no_download_authority() {
    let p = Plan::new([1; 32], hf(), 1, 100, None, true).unwrap();
    assert!(p.url().contains(SHA));
    let s = p
        .accept(200, Some("\"v1\""), &body(false), None, 2, true)
        .unwrap();
    let Payload::Hf { artifacts, .. } = s.payload() else {
        panic!("wrong payload")
    };
    assert_eq!(artifacts[0].digest, BLOB);
    let candidate = s
        .review([1; 32], review(&s, "model.gguf"), 3, true)
        .unwrap();
    assert_eq!(candidate.entry().bytes, 100);
    assert!(candidate.catalog_bytes([1; 32], 4).is_ok());
    assert!(candidate.catalog_bytes([9; 32], 4).is_err());
    assert!(candidate.catalog_bytes([1; 32], 100).is_err());
    let mut bad = review(&s, "model.gguf");
    bad.license = "mit".into();
    assert!(s.review([1; 32], bad, 4, true).is_err());
}
#[test]
fn conditional_metadata_bound_to_exact_prior() {
    let s = Plan::new([1; 32], hf(), 1, 100, None, true)
        .unwrap()
        .accept(200, Some("W/\"v1\""), &body(false), None, 2, true)
        .unwrap();
    let p = Plan::new([1; 32], hf(), 110, 200, Some(&s), true).unwrap();
    let next = p.accept(304, None, b"", Some(&s), 111, true).unwrap();
    assert_eq!(next.source_digest(), s.source_digest());
    assert!(!next.expired(111));
    assert_ne!(next.fingerprint(), s.fingerprint());
    let p = Plan::new([1; 32], hf(), 110, 200, Some(&s), true).unwrap();
    assert!(
        p.accept(304, Some("\"wrong\""), b"", Some(&s), 111, true)
            .is_err()
    );
    assert!(Plan::new([9; 32], hf(), 110, 200, Some(&s), true).is_err());
}
#[test]
fn gated_invalid_revision_and_unapproved_transport_fail() {
    let p = Plan::new([1; 32], hf(), 1, 100, None, true).unwrap();
    assert_eq!(
        p.accept(200, None, &body(true), None, 2, true).err(),
        Some(Error::Denied)
    );
    let p = Plan::new([1; 32], hf(), 1, 100, None, true).unwrap();
    assert!(p.accept(200, None, &body(false), None, 2, false).is_err());
    assert!(
        Plan::new(
            [1; 32],
            Query::HfRevision {
                repo: "org/model".into(),
                revision: "main".into()
            },
            1,
            100,
            None,
            true
        )
        .is_err()
    );
    assert!(
        Plan::new(
            [1; 32],
            Query::HfSearch("a&token=x".into()),
            1,
            100,
            None,
            true
        )
        .is_err()
    );
}
#[test]
fn hf_search_is_bounded_and_unknown_access_not_public() {
    let p = Plan::new([1; 32], Query::HfSearch("llama".into()), 1, 100, None, true).unwrap();
    let s = p
        .accept(
            200,
            None,
            br#"[{"id":"org/model","private":false,"gated":false},{"id":"org/unknown"}]"#,
            None,
            2,
            true,
        )
        .unwrap();
    let Payload::Search(rows) = s.payload() else {
        panic!("wrong payload")
    };
    assert!(!rows[0].gated);
    assert!(rows[1].gated);
    assert!(s.review([1; 32], review(&s, "x"), 3, true).is_err());
}
fn ollama(extra: bool) -> Vec<u8> {
    let mut layers = vec![
        serde_json::json!({"mediaType":"application/vnd.ollama.image.model","digest":format!("sha256:{BLOB}"),"size":100}),
    ];
    if extra {
        layers.push(serde_json::json!({"mediaType":"application/vnd.ollama.image.projector","digest":format!("sha256:{}","b".repeat(64)),"size":20}));
    }
    serde_json::to_vec(&serde_json::json!({"schemaVersion":2,"mediaType":"application/vnd.docker.distribution.manifest.v2+json","config":{"mediaType":"application/vnd.docker.container.image.v1+json","digest":format!("sha256:{}","c".repeat(64)),"size":10},"layers":layers})).unwrap()
}
fn oq() -> Query {
    Query::OllamaManifest {
        namespace: "library".into(),
        model: "fixture".into(),
        tag: "q4".into(),
    }
}
#[test]
fn ollama_manifest_digest_pins_revision_and_complex_layers_block() {
    let s = Plan::new([1; 32], oq(), 1, 100, None, true)
        .unwrap()
        .accept(200, None, &ollama(false), None, 2, true)
        .unwrap();
    let c = s.review([1; 32], review(&s, BLOB), 3, true).unwrap();
    assert_eq!(c.entry().source_revision.len(), 64);
    assert_eq!(c.entry().blob_sha256, BLOB);
    let s = Plan::new([1; 32], oq(), 1, 100, None, true)
        .unwrap()
        .accept(200, None, &ollama(true), None, 2, true)
        .unwrap();
    assert!(s.review([1; 32], review(&s, BLOB), 3, true).is_err());
}

#[test]
fn offline_projection_requires_fresh_observation_to_promote() {
    use sha2::{Digest, Sha256};
    let s = Plan::new([1; 32], hf(), 1, 100, None, true)
        .unwrap()
        .accept(200, Some("\"v1\""), &body(false), None, 2, true)
        .unwrap();
    let raw = s.cache_bytes([1; 32]).unwrap();
    let digest = Sha256::digest(&raw).into();
    let offline = ai_model_store::upstream::Snapshot::restore([1; 32], &raw, digest, 110).unwrap();
    assert!(offline.expired(110));
    assert!(!offline.online_observed());
    assert!(
        offline
            .review([1; 32], review(&offline, "model.gguf"), 3, true)
            .is_err()
    );
    let fresh = Plan::new([1; 32], hf(), 110, 200, Some(&offline), true)
        .unwrap()
        .accept(304, None, b"", Some(&offline), 111, true)
        .unwrap();
    assert!(fresh.online_observed());
    assert!(
        fresh
            .review([1; 32], review(&fresh, "model.gguf"), 112, true)
            .is_ok()
    );
    assert!(ai_model_store::upstream::Snapshot::restore([2; 32], &raw, digest, 110).is_err());
    assert!(ai_model_store::upstream::Snapshot::restore([1; 32], &raw, [0; 32], 110).is_err());
}
#[test]
fn merge_keeps_existing_entries_and_rejects_conflicting_version() {
    use ai_model_store::marketplace::{Catalog, Filter};
    let s = Plan::new([1; 32], hf(), 1, 100, None, true)
        .unwrap()
        .accept(200, None, &body(false), None, 2, true)
        .unwrap();
    let candidate = s
        .review([1; 32], review(&s, "model.gguf"), 3, true)
        .unwrap();
    let mut cat = Catalog::new([1; 32], [2; 32]).unwrap();
    let rev = cat
        .merge_upstream([1; 32], 0, &[candidate], 4, true)
        .unwrap();
    let o = Plan::new([1; 32], oq(), 4, 200, None, true)
        .unwrap()
        .accept(200, None, &ollama(false), None, 5, true)
        .unwrap();
    let candidate = o.review([1; 32], review(&o, BLOB), 6, true).unwrap();
    let rev = cat
        .merge_upstream([1; 32], rev, &[candidate], 7, true)
        .unwrap();
    assert_eq!(
        cat.page([1; 32], rev, &Filter::default(), None, 10, 8)
            .unwrap()
            .total,
        2
    );
    let mut changed = review(&s, "model.gguf");
    changed.quantization = "q8".into();
    let candidate = s.review([1; 32], changed, 9, true).unwrap();
    assert!(
        cat.merge_upstream([1; 32], rev, &[candidate], 10, true)
            .is_err()
    );
    let page = cat
        .page([1; 32], rev, &Filter::default(), None, 10, 100)
        .unwrap();
    assert!(page.cards.iter().all(|c| c.expired));
}

#[test]
fn reviewed_catalog_acquisition_reuses_existing_f03_spec() {
    use ai_model_store::{acquisition::Source, marketplace::Catalog};
    let owner = [1; 32];
    let snapshot = Plan::new(owner, hf(), 1, 100, None, true)
        .unwrap()
        .accept(200, Some("\"metadata\""), &body(false), None, 2, true)
        .unwrap();
    let candidate = snapshot
        .review(owner, review(&snapshot, "model.gguf"), 3, true)
        .unwrap();
    let mut cat = Catalog::new(owner, [3; 32]).unwrap();
    let bytes = candidate.catalog_bytes(owner, 4).unwrap();
    use sha2::{Digest, Sha256};
    let rev = cat
        .load(owner, 0, &bytes, Sha256::digest(&bytes).into(), 4, 100)
        .unwrap();
    let r = candidate.preview_download(owner, 5, true).unwrap();
    let fingerprint = r.fingerprint();
    assert!(
        cat.reviewed_acquisition(owner, rev, r, fingerprint, "W/\"weak\"", 5, true)
            .is_err()
    );
    let r = candidate.preview_download(owner, 5, true).unwrap();
    let fingerprint = r.fingerprint();
    let acquisition = cat
        .reviewed_acquisition(owner, rev, r, fingerprint, "\"artifact\"", 5, true)
        .unwrap();
    let (spec, url, _) = acquisition.live(&cat, owner, 6).unwrap();
    assert_eq!(spec.source, Source::HuggingFace);
    assert_eq!(spec.sha256, BLOB);
    assert_eq!(spec.bytes, 100);
    assert!(spec.id().is_ok());
    assert!(url.starts_with("https://huggingface.co/"));
    assert!(acquisition.live(&cat, [9; 32], 6).is_err());
    assert!(acquisition.live(&cat, owner, 100).is_err());
}
