#![cfg(feature = "signed-package-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{
    Decision, Policy, Request, Rule, Scope, installation_journal as j, marketplace_catalog as c,
    signed_package as s,
};
use ed25519_dalek::{Signer, SigningKey};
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
fn ask(r: &Request) -> Policy {
    Policy::new(vec![Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision: Decision::Ask,
        fingerprint: Some(r.fingerprint),
    }])
}
fn manifest() -> s::Manifest {
    s::Manifest {
        version: 1,
        connector: "fixture".into(),
        release: "1".into(),
        publisher: "Publisher".into(),
        license: "Apache-2.0".into(),
        artifact_sha256: hash(b"fixture"),
        bytes: 7,
        platform: s::Platform::LinuxX86_64,
        permissions: [3; 32],
        protocol: "mcp".into(),
        capabilities: vec![],
        format: s::Format::RawStdio,
        not_before_ms: 1,
        expires_ms: 1000,
    }
}
fn entry(m: &s::Manifest) -> c::Entry {
    c::Entry {
        key: c::Key {
            id: m.connector.clone(),
            version: m.release.clone(),
        },
        publisher: m.publisher.clone(),
        license: m.license.clone(),
        source: c::Origin::Curated,
        homepage: None,
        endpoint: None,
        channel: c::Channel::LocalStdio,
        risk: c::Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: Some(m.artifact_sha256),
        manifest_sha256: hash(&m.encode().unwrap()),
        capabilities: vec![],
    }
}
fn key(sign: &SigningKey) -> s::Key {
    s::Key {
        public: sign.verifying_key().to_bytes(),
        publisher: "Publisher".into(),
        connector: "fixture".into(),
        not_before_ms: 1,
        expires_ms: 1000,
    }
}
fn update(
    book: &mut s::TrustBook,
    scope: &Scope,
    keys: Vec<s::Key>,
    revoked: Vec<[u8; 32]>,
    now: u64,
) {
    let change = book
        .preview(scope, book.revision(), keys, revoked, now, 1000, true)
        .unwrap();
    let p = ask(change.request());
    let a = p.approve(change.request(), now, 1000).unwrap();
    book.apply(change, &p, a, now, true).unwrap();
}
fn fixture() -> (Scope, s::TrustBook, SigningKey, s::Manifest, c::Entry) {
    let scope = scope();
    let signing = SigningKey::from_bytes(&[7; 32]);
    let mut trust = s::TrustBook::new(scope.clone(), [2; 32]).unwrap();
    update(&mut trust, &scope, vec![key(&signing)], vec![], 2);
    let m = manifest();
    let e = entry(&m);
    (scope, trust, signing, m, e)
}
fn verify(
    trust: &mut s::TrustBook,
    scope: &Scope,
    k: &SigningKey,
    m: &s::Manifest,
    e: &c::Entry,
    now: u64,
) -> s::Verified {
    let sig = k.sign(&m.signing_bytes().unwrap()).to_bytes();
    trust
        .verify(
            scope,
            e,
            &m.encode().unwrap(),
            key(k).id(),
            &sig,
            m.platform,
            now,
        )
        .unwrap()
}
#[test]
fn real_signature_exact_manifest_and_platform() {
    let (scope, mut trust, sign, m, e) = fixture();
    let p = verify(&mut trust, &scope, &sign, &m, &e, 3);
    assert_eq!(
        p.catalog_evidence(&trust, &scope, &e, 4).unwrap().trust,
        c::Trust::SignatureVerified
    );
    let mut sig = sign.sign(&m.signing_bytes().unwrap()).to_bytes();
    sig[0] ^= 1;
    assert_eq!(
        trust
            .verify(
                &scope,
                &e,
                &m.encode().unwrap(),
                key(&sign).id(),
                &sig,
                m.platform,
                4
            )
            .err(),
        Some(s::Error::Signature)
    );
    let sig = sign.sign(&m.signing_bytes().unwrap()).to_bytes();
    assert_eq!(
        trust
            .verify(
                &scope,
                &e,
                &m.encode().unwrap(),
                key(&sign).id(),
                &sig,
                s::Platform::WindowsX86_64,
                4
            )
            .err(),
        Some(s::Error::Unsupported)
    );
    let mut changed = e.clone();
    changed.capabilities.push("write".into());
    assert!(
        trust
            .verify(
                &scope,
                &changed,
                &m.encode().unwrap(),
                key(&sign).id(),
                &sig,
                m.platform,
                4
            )
            .is_err()
    );
    let mut changed = e.clone();
    changed.publisher = "Imposter".into();
    assert!(
        trust
            .verify(
                &scope,
                &changed,
                &m.encode().unwrap(),
                key(&sign).id(),
                &sig,
                m.platform,
                4
            )
            .is_err()
    );
    let mut changed = m.clone();
    changed.permissions = [9; 32];
    let e2 = entry(&changed);
    assert_eq!(
        trust
            .verify(
                &scope,
                &e2,
                &changed.encode().unwrap(),
                key(&sign).id(),
                &sig,
                m.platform,
                4
            )
            .err(),
        Some(s::Error::Signature)
    );
}
#[test]
fn canonical_payload_rejects_duplicate_unknown_and_noncanonical() {
    let raw = manifest().encode().unwrap();
    let mut extra = raw.clone();
    extra.push(b' ');
    assert!(s::Manifest::parse(&extra).is_err());
    let mut text = String::from_utf8(raw).unwrap();
    text.pop();
    text.push_str(",\"command\":\"shell\"}");
    assert!(s::Manifest::parse(text.as_bytes()).is_err());
    let raw = manifest().encode().unwrap();
    let mut text = String::from_utf8(raw).unwrap();
    text.pop();
    text.push_str(",\"version\":1}");
    assert!(s::Manifest::parse(text.as_bytes()).is_err());
}
#[test]
fn key_removal_retires_and_invalidates_verified_proof() {
    let (scope, mut trust, sign, m, e) = fixture();
    let p = verify(&mut trust, &scope, &sign, &m, &e, 3);
    update(&mut trust, &scope, vec![], vec![], 4);
    assert!(p.check(&trust, &scope, &e, 5).is_err());
    assert!(
        trust
            .preview(
                &scope,
                trust.revision(),
                vec![key(&sign)],
                vec![],
                5,
                1000,
                true
            )
            .is_err()
    );
    let sig = sign.sign(&m.signing_bytes().unwrap()).to_bytes();
    assert!(
        trust
            .verify(
                &scope,
                &e,
                &m.encode().unwrap(),
                key(&sign).id(),
                &sig,
                m.platform,
                5
            )
            .is_err()
    );
}
#[test]
fn trust_change_requires_ask_and_exact_incarnation_revision() {
    let (scope, mut trust, sign, _, _) = fixture();
    let a = trust
        .preview(&scope, 1, vec![], vec![], 4, 1000, true)
        .unwrap();
    let b = trust
        .preview(&scope, 1, vec![], vec![], 4, 1000, true)
        .unwrap();
    let p = ask(a.request());
    let approval = p.approve(a.request(), 4, 100).unwrap();
    trust.apply(a, &p, approval, 4, true).unwrap();
    let p = ask(b.request());
    let approval = p.approve(b.request(), 4, 100).unwrap();
    assert_eq!(trust.apply(b, &p, approval, 5, true), Err(s::Error::Stale));
    let mut weak = key(&sign);
    weak.public = [0; 32];
    assert!(
        trust
            .preview(&scope, 2, vec![weak], vec![], 5, 1000, true)
            .is_err()
    );
}
#[test]
fn signed_staging_rehash_and_journal_bind_permissions() {
    let (scope, mut trust, sign, m, e) = fixture();
    let proof = verify(&mut trust, &scope, &sign, &m, &e, 3);
    let raw = c::encode(vec![e.clone()]).unwrap();
    let mut cat = c::Catalog::new(scope.clone(), [8; 32]).unwrap();
    let ev = proof.catalog_evidence(&trust, &scope, &e, 4).unwrap();
    let rev = cat
        .load(&scope, 0, &raw, hash(&raw), &[ev], 4, 900)
        .unwrap();
    let change = cat
        .prepare(&scope, rev, c::Operation::Install, &e.key, [9; 32], 5)
        .unwrap();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("store");
    std::fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = d.path().join("pkg");
    std::fs::write(&file, b"fixture").unwrap();
    let plan = proof
        .prepare_stage(&trust, &scope, &e, &file, &root, [5; 32], 5, true)
        .unwrap();
    let p = ask(plan.request());
    let review = plan.approve(&p, 5, 100, true).unwrap();
    let installed = plan
        .execute(&trust, &scope, &e, review, &p, 6, || Some(7), || false)
        .unwrap();
    assert!(
        j::Plan::prepare_signed(
            &scope,
            &change,
            None,
            None,
            "manifest",
            [9; 32],
            "review",
            &installed,
            &trust,
            8,
            || false
        )
        .is_err()
    );
    let j = j::Plan::prepare_signed(
        &scope,
        &change,
        None,
        None,
        "manifest",
        m.permissions,
        "review",
        &installed,
        &trust,
        8,
        || false,
    )
    .unwrap();
    assert_eq!(j.step().permissions, m.permissions);
    let blob = std::fs::read_dir(&root)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    std::fs::write(blob, b"tamper!").unwrap();
    assert!(installed.verify(&trust, &scope, &e, 9, || false).is_err());
}
#[test]
fn signature_does_not_transfer_to_another_scope_or_incarnation() {
    let (scope, mut trust, sign, m, e) = fixture();
    let p = verify(&mut trust, &scope, &sign, &m, &e, 3);
    let mut other = scope.clone();
    other.conversation = Some(ConversationId::parse("different").unwrap());
    assert!(p.check(&trust, &other, &e, 4).is_err());
    let mut next = s::TrustBook::new(scope.clone(), [8; 32]).unwrap();
    update(&mut next, &scope, vec![key(&sign)], vec![], 4);
    assert!(p.check(&next, &scope, &e, 5).is_err());
    assert!(p.check(&trust, &scope, &e, 1000).is_err());
}

#[test]
fn signed_projection_requires_correlated_journal_and_never_activates_tools() {
    use ai_tool_broker::connectors::ConnectorManager;
    let (scope, mut trust, sign, m, e) = fixture();
    let proof = verify(&mut trust, &scope, &sign, &m, &e, 3);
    let raw = c::encode(vec![e.clone()]).unwrap();
    let mut cat = c::Catalog::new(scope.clone(), [8; 32]).unwrap();
    let ev = proof.catalog_evidence(&trust, &scope, &e, 4).unwrap();
    let rev = cat
        .load(&scope, 0, &raw, hash(&raw), &[ev], 4, 900)
        .unwrap();
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("store");
    std::fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = d.path().join("pkg");
    std::fs::write(&file, b"fixture").unwrap();
    let plan = proof
        .prepare_stage(&trust, &scope, &e, &file, &root, [5; 32], 5, true)
        .unwrap();
    let p = ask(plan.request());
    let review = plan.approve(&p, 5, 100, true).unwrap();
    let installed = plan
        .execute(&trust, &scope, &e, review, &p, 6, || Some(7), || false)
        .unwrap();
    let change = cat
        .prepare(&scope, rev, c::Operation::Install, &e.key, [9; 32], 8)
        .unwrap();
    let other = cat
        .prepare(&scope, rev, c::Operation::Install, &e.key, [10; 32], 8)
        .unwrap();
    let mut manager = ConnectorManager::new(scope.clone(), [7; 32]).unwrap();
    let plan = j::Plan::prepare_signed(
        &scope,
        &change,
        None,
        None,
        "manifest",
        m.permissions,
        "review",
        &installed,
        &trust,
        8,
        || false,
    )
    .unwrap();
    let step = plan.step().fingerprint;
    let head = j::Head {
        installation: e.key.id.clone(),
        revision: 1,
        activation: 1,
        active: Some(j::Version {
            revision: 1,
            installed: change.next().unwrap().clone(),
        }),
        retired: false,
    };
    let committed = j::Committed {
        step,
        head: head.clone(),
        evidence: [11; 32],
        accounts_revoked: true,
    };
    let receipt = plan.confirm(&scope, committed, true).unwrap();
    assert!(!receipt.validates(&scope, &other));
    let p = ask(other.request());
    let review = other.approve(&p, 8, 100, true).unwrap();
    assert!(
        cat.apply_signed(
            &scope,
            other,
            review,
            &mut manager,
            &p,
            9,
            true,
            receipt,
            &installed,
            &trust,
            || false
        )
        .is_err()
    );
    assert_eq!(manager.installed().count(), 0);
    // A boolean-attested legacy journal receipt is not a signature receipt.
    let old = j::Plan::prepare(
        &scope,
        &change,
        None,
        None,
        "manifest",
        m.permissions,
        "review",
        true,
    )
    .unwrap();
    let committed = j::Committed {
        step: old.step().fingerprint,
        head: head.clone(),
        evidence: [11; 32],
        accounts_revoked: true,
    };
    let receipt = old.confirm(&scope, committed, true).unwrap();
    assert!(!receipt.validates_signed(&scope, &change, installed.evidence(), m.permissions));
    let plan = j::Plan::prepare_signed(
        &scope,
        &change,
        None,
        None,
        "manifest",
        m.permissions,
        "review",
        &installed,
        &trust,
        9,
        || false,
    )
    .unwrap();
    let committed = j::Committed {
        step: plan.step().fingerprint,
        head,
        evidence: [12; 32],
        accounts_revoked: true,
    };
    let receipt = plan.confirm(&scope, committed, true).unwrap();
    let p = ask(change.request());
    let review = change.approve(&p, 9, 100, true).unwrap();
    cat.apply_signed(
        &scope,
        change,
        review,
        &mut manager,
        &p,
        10,
        true,
        receipt,
        &installed,
        &trust,
        || false,
    )
    .unwrap();
    assert_eq!(manager.installed().count(), 1);
    assert_eq!(cat.installed(&scope).unwrap().len(), 1);
    // Metadata only: no account or exposure.
    let account = ai_tool_broker::connectors::AccountKey {
        connector: e.key.id,
        account: "a".into(),
    };
    assert_eq!(
        manager.health(&account, 11).unwrap(),
        ai_tool_broker::connectors::Health::Installed
    );
}
#[test]
fn expired_staging_review_does_not_publish() {
    let (scope, mut trust, sign, m, e) = fixture();
    let proof = verify(&mut trust, &scope, &sign, &m, &e, 3);
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("store");
    std::fs::create_dir(&root).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let file = d.path().join("pkg");
    std::fs::write(&file, b"fixture").unwrap();
    let plan = proof
        .prepare_stage(&trust, &scope, &e, &file, &root, [5; 32], 5, true)
        .unwrap();
    let p = ask(plan.request());
    let review = plan.approve(&p, 5, 10, true).unwrap();
    assert!(
        plan.execute(&trust, &scope, &e, review, &p, 6, || Some(10), || false)
            .is_err()
    );
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
}

fn capsule_fixture() -> (
    tempfile::TempDir,
    Scope,
    s::TrustBook,
    c::Entry,
    s::InstalledArtifact,
    j::Head,
    ai_tool_broker::extension_isolation::Capsule,
) {
    use ai_tool_broker::extension_isolation::Deployment;
    let (scope, mut trust, sign, m, e) = fixture();
    let proof = verify(&mut trust, &scope, &sign, &m, &e, 3);
    let d = tempfile::tempdir().unwrap();
    let root = d.path().join("store");
    let dest = d.path().join("capsules");
    for p in [&root, &dest] {
        std::fs::create_dir(p).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let file = d.path().join("pkg");
    std::fs::write(&file, b"fixture").unwrap();
    let plan = proof
        .prepare_stage(&trust, &scope, &e, &file, &root, [5; 32], 5, true)
        .unwrap();
    let p = ask(plan.request());
    let review = plan.approve(&p, 5, 100, true).unwrap();
    let a = plan
        .execute(&trust, &scope, &e, review, &p, 6, || Some(7), || false)
        .unwrap();
    let head = j::Head {
        installation: e.key.id.clone(),
        revision: 1,
        activation: 1,
        active: Some(j::Version {
            revision: 1,
            installed: c::Installed {
                key: e.key.clone(),
                digest: c::entry_digest(&e).unwrap(),
                manifest: e.manifest_sha256,
            },
        }),
        retired: false,
    };
    let plan = Deployment::prepare(
        &scope,
        &head,
        &e,
        &a,
        &trust,
        m.permissions,
        &dest,
        [6; 32],
        8,
        true,
    )
    .unwrap();
    let p = ask(plan.request());
    let approval = p.approve(plan.request(), 8, 100).unwrap();
    let cap = plan
        .materialize(
            &scope,
            &head,
            &e,
            &a,
            &trust,
            &p,
            approval,
            9,
            || Some(10),
            || false,
        )
        .unwrap();
    (d, scope, trust, e, a, head, cap)
}
fn isolation() -> ai_tool_broker::extension_isolation::Isolation {
    use ai_tool_broker::extension_isolation::{Isolation, Limits, Sandbox};
    Isolation {
        backend: Sandbox::LinuxUnprivilegedLxc,
        host: [1; 32],
        policy: [2; 32],
        evidence: [3; 32],
        expires_ms: 900,
        dedicated_identity: true,
        no_network: true,
        no_host_mounts: true,
        read_only_payload: true,
        private_scratch: true,
        no_inherited_secrets: true,
        kill_tree: true,
        enforced_limits: Limits {
            memory_bytes: 1024 * 1024,
            cpu_millis: 100,
            output_bytes: 1024,
            lifetime_ms: 100,
            scratch_bytes: 1024,
        },
    }
}
#[test]
fn isolated_capsule_is_inert_and_tamper_blocks_launch() {
    use ai_tool_broker::extension_isolation::Launch;
    let (d, scope, trust, e, a, head, cap) = capsule_fixture();
    let dir = std::fs::read_dir(d.path().join("capsules"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let file = dir.join("payload");
    assert_eq!(std::fs::read(&file).unwrap(), b"fixture");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&file).unwrap().permissions().mode() & 0o111,
            0
        );
    }
    let i = isolation();
    assert!(
        Launch::preview(
            &cap,
            &scope,
            &head,
            &e,
            &a,
            &trust,
            i,
            i.enforced_limits,
            [4; 32],
            11,
            true
        )
        .is_ok()
    );
    std::fs::write(file, b"tamper!").unwrap();
    assert!(
        Launch::preview(
            &cap,
            &scope,
            &head,
            &e,
            &a,
            &trust,
            i,
            i.enforced_limits,
            [4; 32],
            12,
            true
        )
        .is_err()
    );
}
#[test]
fn launch_rejects_egress_secrets_and_activation_drift() {
    use ai_tool_broker::extension_isolation::{Launch, Sandbox};
    let (_d, scope, trust, e, a, mut head, cap) = capsule_fixture();
    let i = isolation();
    let mut bad = i;
    bad.no_network = false;
    assert!(
        Launch::preview(
            &cap,
            &scope,
            &head,
            &e,
            &a,
            &trust,
            bad,
            bad.enforced_limits,
            [4; 32],
            11,
            true
        )
        .is_err()
    );
    let mut bad = i;
    bad.no_inherited_secrets = false;
    assert!(
        Launch::preview(
            &cap,
            &scope,
            &head,
            &e,
            &a,
            &trust,
            bad,
            bad.enforced_limits,
            [4; 32],
            11,
            true
        )
        .is_err()
    );
    let mut bad = i;
    bad.backend = Sandbox::WindowsAppContainer;
    assert!(
        Launch::preview(
            &cap,
            &scope,
            &head,
            &e,
            &a,
            &trust,
            bad,
            bad.enforced_limits,
            [4; 32],
            11,
            true
        )
        .is_err()
    );
    let plan = Launch::preview(
        &cap,
        &scope,
        &head,
        &e,
        &a,
        &trust,
        i,
        i.enforced_limits,
        [4; 32],
        11,
        true,
    )
    .unwrap();
    let p = ask(plan.request());
    let approval = p.approve(plan.request(), 11, 100).unwrap();
    head.activation += 1;
    assert!(
        plan.authorize(&cap, &scope, &head, &e, &a, &trust, i, &p, approval, 12)
            .is_err()
    );
}
#[test]
fn launch_fence_requires_verified_tree_absence_after_revocation() {
    use ai_tool_broker::extension_isolation::{Fence, Launch, State};
    let (_d, scope, trust, e, a, head, cap) = capsule_fixture();
    let i = isolation();
    let plan = Launch::preview(
        &cap,
        &scope,
        &head,
        &e,
        &a,
        &trust,
        i,
        i.enforced_limits,
        [4; 32],
        11,
        true,
    )
    .unwrap();
    let p = ask(plan.request());
    let approval = p.approve(plan.request(), 11, 100).unwrap();
    let permit = plan
        .authorize(&cap, &scope, &head, &e, &a, &trust, i, &p, approval, 12)
        .unwrap();
    let mut f = Fence::default();
    let d = f
        .begin(permit, &cap, &scope, &head, &e, &a, &trust, i, 13, true)
        .unwrap();
    assert_eq!(d.capsule(), cap.id());
    f.started(d.id(), [8; 32], 14, true).unwrap();
    assert!(f.usable(d.id(), [8; 32], 15, true));
    assert!(!f.usable(d.id(), [8; 32], 16, false));
    assert_eq!(f.state(), State::Stopping);
    assert!(f.settled(d.id(), 17, false).is_err());
    assert_eq!(f.state(), State::Uncertain);
    f.settled(d.id(), 18, true).unwrap();
    assert_eq!(f.state(), State::Idle);
}
