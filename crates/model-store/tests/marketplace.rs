#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_model_store::{
    Limits, Store,
    compatibility::{Fit, Profile},
    marketplace as m,
};
use sha2::{Digest, Sha256};
fn hash(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
fn entry(id: &str, bytes: u64) -> m::Entry {
    m::Entry {
        key: m::Key {
            model: id.into(),
            version: "1".into(),
            variant: "q4".into(),
        },
        publisher: "Fixture".into(),
        license: "test-license".into(),
        architecture: "llama".into(),
        quantization: "q4".into(),
        file_type: None,
        parameters: None,
        bytes,
        context: Some(8192),
        vision: m::Capability::Unknown,
        tools: m::Capability::ClaimedYes,
        blob_sha256: "a".repeat(64),
        source_revision: "rev".into(),
        homepage: None,
    }
}
fn load(c: &mut m::Catalog, es: Vec<m::Entry>, now: u64) -> u64 {
    let raw = m::encode(es).unwrap();
    c.load([1; 32], c.revision(), &raw, hash(&raw), now, now + 100)
        .unwrap()
}
#[test]
fn filters_favorites_and_generation() {
    let mut c = m::Catalog::new([1; 32], [2; 32]).unwrap();
    let e = entry("a", 16);
    let z = entry("z", 32);
    let r = load(&mut c, vec![e.clone(), z], 1);
    let f = m::Filter::default();
    let p = c.page([1; 32], r, &f, None, 1, 2).unwrap();
    let cursor = p.next.unwrap();
    let r = c
        .mark(
            [1; 32],
            r,
            &e.key,
            p.cards[0].digest,
            true,
            vec!["small".into()],
            3,
        )
        .unwrap();
    assert_eq!(
        c.page([1; 32], r, &f, Some(&cursor), 1, 4).err(),
        Some(m::Error::Stale)
    );
    let p = c
        .page(
            [1; 32],
            r,
            &m::Filter {
                favorites_only: true,
                max_bytes: Some(16),
                tag: Some("small".into()),
                ..f.clone()
            },
            None,
            2,
            4,
        )
        .unwrap();
    assert_eq!(p.total, 1);
    assert_eq!(p.cards[0].availability, m::Availability::NotObserved);
    assert_eq!(
        c.page(
            [1; 32],
            r,
            &m::Filter {
                claimed_vision: true,
                ..f.clone()
            },
            None,
            2,
            4
        )
        .unwrap()
        .total,
        0
    );
    assert!(c.page([1; 32], r, &f, None, 2, 101).unwrap().cards[0].expired);
}
#[test]
fn tampered_catalog_and_changed_variant_drop_mark() {
    let mut c = m::Catalog::new([1; 32], [2; 32]).unwrap();
    let mut e = entry("a", 16);
    let r = load(&mut c, vec![e.clone()], 1);
    let p = c
        .page([1; 32], r, &m::Filter::default(), None, 1, 2)
        .unwrap();
    let r = c
        .mark([1; 32], r, &e.key, p.cards[0].digest, true, vec![], 3)
        .unwrap();
    e.bytes = 17;
    let raw = m::encode(vec![e.clone()]).unwrap();
    assert_eq!(
        c.load([1; 32], r, &raw, [9; 32], 4, 100),
        Err(m::Error::Stale)
    );
    let r = load(&mut c, vec![e], 4);
    assert_eq!(
        c.page(
            [1; 32],
            r,
            &m::Filter {
                favorites_only: true,
                ..Default::default()
            },
            None,
            1,
            5
        )
        .unwrap()
        .total,
        0
    );
    assert_eq!(
        c.page([9; 32], r, &Default::default(), None, 1, 5).err(),
        Some(m::Error::Denied)
    );
}
#[test]
fn rejects_urls_with_secrets_and_unknown_fields() {
    let mut e = entry("a", 16);
    e.homepage = Some("https://example.com/a?token=x".into());
    assert_eq!(m::encode(vec![e]), Err(m::Error::Invalid));
    let raw = br#"{"version":1,"entries":[],"credentials":"not accepted"}"#;
    let mut c = m::Catalog::new([1; 32], [2; 32]).unwrap();
    assert_eq!(
        c.load([1; 32], 0, raw, hash(raw), 1, 100),
        Err(m::Error::Parse)
    );
}
fn fixture() -> Vec<u8> {
    fn strb(out: &mut Vec<u8>, s: &str) {
        out.extend_from_slice(&(s.len() as u64).to_le_bytes());
        out.extend_from_slice(s.as_bytes());
    }
    let mut b = b"GGUF".to_vec();
    b.extend_from_slice(&3u32.to_le_bytes());
    b.extend_from_slice(&1u64.to_le_bytes());
    b.extend_from_slice(&3u64.to_le_bytes());
    for (k, v) in [
        ("general.architecture", "llama"),
        ("general.license", "test-license"),
    ] {
        strb(&mut b, k);
        b.extend_from_slice(&8u32.to_le_bytes());
        strb(&mut b, v);
    }
    strb(&mut b, "llama.context_length");
    b.extend_from_slice(&4u32.to_le_bytes());
    b.extend_from_slice(&8192u32.to_le_bytes());
    b.push(0);
    b
}
#[test]
fn local_store_metadata_and_explicit_verification_are_distinct() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = dir.path().join("source.gguf");
    let b = fixture();
    std::fs::write(&file, &b).unwrap();
    let store = Store::open(dir.path()).unwrap();
    let imported = store
        .import(
            &file,
            None,
            None,
            Limits {
                max_import_bytes: 4096,
                max_committed_blob_bytes: 4096,
                metadata_bytes: 4096,
            },
            |_| true,
        )
        .unwrap();
    let mut e = entry("local", b.len() as u64);
    e.blob_sha256 = imported.manifest.blob_sha256.clone();
    let mut c = m::Catalog::new([1; 32], [2; 32]).unwrap();
    let rev = load(&mut c, vec![e.clone()], 1);
    let rev = c.refresh_local([1; 32], rev, &store, 2, || false).unwrap();
    let p = c
        .page(
            [1; 32],
            rev,
            &m::Filter {
                local_only: true,
                ..Default::default()
            },
            None,
            1,
            3,
        )
        .unwrap();
    assert_eq!(p.total, 1);
    assert!(matches!(
        &p.cards[0].availability,
        m::Availability::LocalManifest { .. }
    ));
    let v = c
        .verify_local([1; 32], rev, &e.key, &imported.manifest_sha256, &store, 4)
        .unwrap();
    assert_eq!(
        c.fit(
            [1; 32],
            rev,
            &v,
            Profile {
                manifest_sha256: [9; 32],
                runtime_sha256: [2; 32],
                context_tokens: 8192
            },
            None,
            None
        ),
        Ok(Fit::Unknown)
    );
    std::fs::write(dir.path().join("blobs").join(&e.blob_sha256), b"corrupt").unwrap();
    assert_eq!(
        c.verify_local([1; 32], rev, &e.key, &imported.manifest_sha256, &store, 5)
            .err(),
        Some(m::Error::Store)
    );
}

#[test]
fn offline_restore_preserves_expiry_and_exact_marks() {
    let mut c = m::Catalog::new([1; 32], [2; 32]).unwrap();
    let e = entry("a", 16);
    let r = load(&mut c, vec![e.clone()], 1);
    let p = c.page([1; 32], r, &Default::default(), None, 1, 2).unwrap();
    let r = c
        .mark(
            [1; 32],
            r,
            &e.key,
            p.cards[0].digest,
            true,
            vec!["small".into()],
            3,
        )
        .unwrap();
    let raw = c.cache_bytes([1; 32], r).unwrap();
    let marks = c.marks_bytes([1; 32], r).unwrap();
    let mut reopened = m::Catalog::new([1; 32], [3; 32]).unwrap();
    let r = reopened
        .restore_offline([1; 32], 0, &raw, hash(&raw), 1, 101, 200)
        .unwrap();
    let (r, ignored) = reopened
        .restore_marks([1; 32], r, &marks, hash(&marks), 201)
        .unwrap();
    assert_eq!(ignored, 0);
    let page = reopened
        .page(
            [1; 32],
            r,
            &m::Filter {
                favorites_only: true,
                ..Default::default()
            },
            None,
            1,
            202,
        )
        .unwrap();
    assert!(page.cards[0].expired);
    assert!(page.cards[0].favorite);
    assert_eq!(page.cards[0].availability, m::Availability::NotObserved);
}

#[test]
fn inspect_cache_uses_the_same_validation_without_acquisition() {
    let raw = m::encode(vec![entry("b", 20), entry("a", 10)]).unwrap();
    let rows = m::inspect_cache(&raw, hash(&raw)).unwrap();
    assert_eq!(
        rows.iter()
            .map(|r| r.key.model.as_str())
            .collect::<Vec<_>>(),
        vec!["a", "b"]
    );
    assert_eq!(m::inspect_cache(&raw, [0; 32]).err(), Some(m::Error::Stale));
}
