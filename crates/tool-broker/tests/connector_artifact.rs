#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{
    Decision, Policy, Rule, Scope, connector_artifact as a, marketplace_catalog as m,
};
use sha2::{Digest, Sha256};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse("chat").unwrap()),
    }
}
fn hash(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
fn entry(bytes: &[u8]) -> m::Entry {
    m::Entry {
        key: m::Key {
            id: "fixture".into(),
            version: "1".into(),
        },
        publisher: "Fixture".into(),
        license: "Apache-2.0".into(),
        source: m::Origin::Imported,
        homepage: None,
        endpoint: None,
        channel: m::Channel::LocalStdio,
        risk: m::Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: Some(hash(bytes)),
        manifest_sha256: [1; 32],
        capabilities: vec![],
    }
}
fn proof(e: &m::Entry) -> a::Provenance {
    a::Provenance {
        entry: m::entry_digest(e).unwrap(),
        artifact: e.artifact_sha256.unwrap(),
        signature_evidence: [2; 32],
        publisher_verified: true,
    }
}
fn fixture() -> (tempfile::TempDir, std::path::PathBuf, std::path::PathBuf) {
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("store");
    std::fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = d.path().join("fixture.pkg");
    std::fs::write(&file, b"fixture").unwrap();
    (d, root, file)
}
fn policy(p: &a::Plan, d: Decision) -> Policy {
    Policy::new(vec![Rule {
        scope: p.request().scope.clone(),
        action: p.request().action,
        decision: d,
        fingerprint: Some(p.request().fingerprint),
    }])
}
#[test]
fn explicit_review_stages_verified_blob_without_executing() {
    let (_d, root, file) = fixture();
    let s = scope();
    let e = entry(b"fixture");
    let p = a::Plan::prepare(&s, &e, proof(&e), &file, &root, [3; 32], 64, true).unwrap();
    assert!(
        p.approve(&policy(&p, Decision::Allow), 1, 100, true)
            .is_err()
    );
    let pol = policy(&p, Decision::Ask);
    let review = p.approve(&pol, 1, 100, true).unwrap();
    let receipt = p.execute(review, &pol, 2, || true, || false).unwrap();
    assert_eq!(receipt.bytes(), 7);
    receipt.verify(&s, &e, || false).unwrap();
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    let path = std::fs::read_dir(&root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(path, b"tamper!").unwrap();
    assert_eq!(receipt.verify(&s, &e, || false), Err(a::Error::Stale));
}
#[test]
fn mismatch_cancel_and_revocation_do_not_publish() {
    let (_d, root, file) = fixture();
    let s = scope();
    let e = entry(b"other");
    let p = a::Plan::prepare(&s, &e, proof(&e), &file, &root, [3; 32], 64, true).unwrap();
    let pol = policy(&p, Decision::Ask);
    let review = p.approve(&pol, 1, 100, true).unwrap();
    assert_eq!(
        p.execute(review, &pol, 2, || true, || false).err(),
        Some(a::Error::Stale)
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    let e = entry(b"fixture");
    let p = a::Plan::prepare(&s, &e, proof(&e), &file, &root, [4; 32], 64, true).unwrap();
    let pol = policy(&p, Decision::Ask);
    let review = p.approve(&pol, 1, 100, true).unwrap();
    assert_eq!(
        p.execute(review, &pol, 2, || true, || true).err(),
        Some(a::Error::Cancelled)
    );
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
}
#[test]
fn same_digest_dedup_never_overwrites_existing_corrupt_blob() {
    let (_d, root, file) = fixture();
    let s = scope();
    let e = entry(b"fixture");
    for nonce in [[3; 32], [4; 32]] {
        let p = a::Plan::prepare(&s, &e, proof(&e), &file, &root, nonce, 64, true).unwrap();
        let pol = policy(&p, Decision::Ask);
        let review = p.approve(&pol, 1, 100, true).unwrap();
        p.execute(review, &pol, 2, || true, || false).unwrap();
    }
    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
    let path = std::fs::read_dir(&root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(&path, b"tamper!").unwrap();
    let p = a::Plan::prepare(&s, &e, proof(&e), &file, &root, [5; 32], 64, true).unwrap();
    let pol = policy(&p, Decision::Ask);
    let review = p.approve(&pol, 1, 100, true).unwrap();
    assert_eq!(
        p.execute(review, &pol, 2, || true, || false).err(),
        Some(a::Error::Stale)
    );
    assert_eq!(std::fs::read(path).unwrap(), b"tamper!");
}
