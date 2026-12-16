#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::{
    Decision, Policy, Rule, Scope, connectors::ConnectorManager, marketplace_catalog as m,
};
use sha2::{Digest, Sha256};
fn scope(n: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: Some(ConversationId::parse(n).unwrap()),
    }
}
fn hash(b: &[u8]) -> [u8; 32] {
    Sha256::digest(b).into()
}
fn entry(id: &str, v: &str) -> m::Entry {
    m::Entry {
        key: m::Key {
            id: id.into(),
            version: v.into(),
        },
        publisher: "Fixture publisher".into(),
        license: "Apache-2.0".into(),
        source: m::Origin::Imported,
        homepage: None,
        endpoint: Some("https://example.com/mcp".into()),
        channel: m::Channel::RemoteHttp,
        risk: m::Risk::Unknown,
        protocol: "mcp".into(),
        artifact_sha256: None,
        manifest_sha256: hash(v.as_bytes()),
        capabilities: vec![],
    }
}
fn proof(e: &m::Entry) -> m::Evidence {
    m::Evidence {
        key: e.key.clone(),
        entry_digest: m::entry_digest(e).unwrap(),
        trust: m::Trust::PublisherReviewed,
        evidence: [1; 32],
    }
}
fn load(
    c: &mut m::Catalog,
    s: &Scope,
    entries: Vec<m::Entry>,
    proofs: &[m::Evidence],
    now: u64,
) -> u64 {
    let b = m::encode(entries).unwrap();
    c.load(s, c.revision(), &b, hash(&b), proofs, now, now + 1000)
        .unwrap()
}
fn ask(p: &m::Change) -> Policy {
    Policy::new(vec![Rule {
        scope: p.request().scope.clone(),
        action: p.request().action,
        decision: Decision::Ask,
        fingerprint: Some(p.request().fingerprint),
    }])
}
#[test]
fn offline_filters_pagination_and_stale_cursor() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let a = entry("a", "1");
    let b = entry("b", "1");
    let z = entry("z", "1");
    let r = load(&mut c, &s, vec![z.clone(), b, a.clone()], &[proof(&a)], 1);
    let f = m::Filter::default();
    let p = c.page(&s, r, &f, None, 1, 2).unwrap();
    assert_eq!(p.total, 3);
    assert_eq!(p.cards[0].entry.key, a.key);
    assert_eq!(p.cards[0].trust, m::Trust::PublisherReviewed);
    let next = p.next.unwrap();
    let p = c.page(&s, r, &f, Some(&next), 2, 3).unwrap();
    assert_eq!(p.cards.len(), 2);
    assert!(p.next.is_none());
    assert_eq!(
        c.page(
            &s,
            r,
            &m::Filter {
                reviewed_only: true,
                ..f.clone()
            },
            Some(&next),
            2,
            4
        )
        .err(),
        Some(m::Error::Stale)
    );
    let p = c.page(&s, r, &f, None, 3, 1001).unwrap();
    assert_eq!(p.cards[0].freshness, m::Freshness::Expired);
    assert_eq!(
        c.prepare(&s, r, m::Operation::Install, &a.key, [2; 32], 1001)
            .err(),
        Some(m::Error::Expired)
    );
}
#[test]
fn tampered_and_unknown_fields_are_rejected_without_replacing_cache() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let e = entry("a", "1");
    let r = load(&mut c, &s, vec![e.clone()], &[proof(&e)], 1);
    let b = m::encode(vec![e]).unwrap();
    assert_eq!(
        c.load(&s, r, &b, [9; 32], &[], 2, 100),
        Err(m::Error::Stale)
    );
    let raw = br#"{"version":1,"entries":[],"token":"not accepted"}"#;
    assert_eq!(
        c.load(&s, r, raw, hash(raw), &[], 2, 100),
        Err(m::Error::Parse)
    );
    assert_eq!(c.revision(), r);
    assert_eq!(
        c.page(&s, r, &m::Filter::default(), None, 4, 3)
            .unwrap()
            .total,
        1
    );
}
#[test]
fn rejects_credentials_and_unreviewed_local_packages() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let mut e = entry("a", "1");
    e.endpoint = Some("https://user:pass@example.com/mcp".into());
    assert_eq!(m::encode(vec![e.clone()]), Err(m::Error::Invalid));
    e.endpoint = Some("https://example.com/mcp?token=secret".into());
    assert_eq!(m::encode(vec![e.clone()]), Err(m::Error::Invalid));
    e.channel = m::Channel::LocalStdio;
    e.endpoint = None;
    e.artifact_sha256 = Some([3; 32]);
    let r = load(&mut c, &s, vec![e.clone()], &[proof(&e)], 1);
    assert_eq!(
        c.prepare(&s, r, m::Operation::Install, &e.key, [2; 32], 2)
            .err(),
        Some(m::Error::Denied)
    );
}
#[test]
fn review_install_update_rollback_remove_and_revoke_manager_metadata() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let mut manager = ConnectorManager::new(s.clone(), [2; 32]).unwrap();
    let a = entry("a", "1");
    let b = entry("a", "2");
    let mut r = load(
        &mut c,
        &s,
        vec![a.clone(), b.clone()],
        &[proof(&a), proof(&b)],
        1,
    );
    for (op, key, now) in [
        (m::Operation::Install, &a.key, 2),
        (m::Operation::Update, &b.key, 4),
        (m::Operation::Rollback, &a.key, 6),
        (m::Operation::Remove, &a.key, 8),
    ] {
        let p = c.prepare(&s, r, op, key, hash(&[now as u8]), now).unwrap();
        let policy = ask(&p);
        let approval = p.approve(&policy, now, now + 100, true).unwrap();
        r = c
            .apply(&s, p, approval, &mut manager, &policy, now + 1, true)
            .unwrap();
        if op == m::Operation::Remove {
            assert_eq!(manager.installed().count(), 0);
        } else {
            assert_eq!(manager.installed().next().unwrap().version, key.version);
        }
    }
    assert!(c.installed(&s).unwrap().is_empty());
}
#[test]
fn stale_review_policy_and_scope_fail_closed() {
    let s = scope("chat");
    let other = scope("other");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let mut manager = ConnectorManager::new(s.clone(), [2; 32]).unwrap();
    let e = entry("a", "1");
    let r = load(&mut c, &s, vec![e.clone()], &[proof(&e)], 1);
    assert_eq!(
        c.prepare(&other, r, m::Operation::Install, &e.key, [2; 32], 2)
            .err(),
        Some(m::Error::Denied)
    );
    let p = c
        .prepare(&s, r, m::Operation::Install, &e.key, [2; 32], 2)
        .unwrap();
    let policy = ask(&p);
    assert_eq!(
        p.approve(&policy, 2, 100, false).err(),
        Some(m::Error::Denied)
    );
    let review = p.approve(&policy, 2, 100, true).unwrap();
    load(&mut c, &s, vec![e.clone()], &[proof(&e)], 3);
    assert_eq!(
        c.apply(&s, p, review, &mut manager, &policy, 4, true),
        Err(m::Error::Stale)
    );
    assert_eq!(manager.installed().count(), 0);
}
#[test]
fn cached_metadata_does_not_restore_review_evidence() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let e = entry("a", "1");
    let r = load(&mut c, &s, vec![e.clone()], &[proof(&e)], 1);
    let cache = c.cache_bytes(&s, r).unwrap();
    let mut reopened = m::Catalog::new(s.clone(), [3; 32]).unwrap();
    let r = reopened
        .load(&s, 0, &cache, hash(&cache), &[], 2, 100)
        .unwrap();
    assert_eq!(
        reopened
            .page(&s, r, &m::Filter::default(), None, 1, 3)
            .unwrap()
            .cards[0]
            .trust,
        m::Trust::Unverified
    );
    assert_eq!(
        reopened
            .prepare(&s, r, m::Operation::Install, &e.key, [2; 32], 3)
            .err(),
        Some(m::Error::Denied)
    );
}

#[test]
fn restore_expired_catalog_without_extending_ttl_or_trust() {
    let s = scope("chat");
    let mut c = m::Catalog::new(s.clone(), [1; 32]).unwrap();
    let e = entry("a", "1");
    let r = load(&mut c, &s, vec![e.clone()], &[proof(&e)], 1);
    let cache = c.cache_bytes(&s, r).unwrap();
    let mut reopened = m::Catalog::new(s.clone(), [3; 32]).unwrap();
    let r = reopened
        .restore_offline(&s, 0, &cache, hash(&cache), 1, 1001, 2000)
        .unwrap();
    let p = reopened
        .page(&s, r, &m::Filter::default(), None, 1, 2001)
        .unwrap();
    assert_eq!(p.cards[0].freshness, m::Freshness::Expired);
    assert_eq!(p.cards[0].trust, m::Trust::Unverified);
    assert_eq!(
        reopened
            .prepare(&s, r, m::Operation::Install, &e.key, [2; 32], 2001)
            .err(),
        Some(m::Error::Expired)
    );
}

#[test]
fn canonical_remote_commit_permit_requires_receipt_and_live_deadline() {
    use ai_tool_broker::installation_journal::{Plan,Committed,Head,Version};
    let s=scope("chat");
    let mut c=m::Catalog::new(s.clone(),[1;32]).unwrap();
    let mut manager=ConnectorManager::new(s.clone(),[2;32]).unwrap();
    let e=m::initial::canonical_draft("stripe").unwrap();
    let r=load(&mut c,&s,vec![e.clone()],&[proof(&e)],1);
    let change=c.prepare(&s,r,m::Operation::Install,&e.key,[3;32],2).unwrap();
    let policy=ask(&change);
    let plan=Plan::prepare(&s,&change,None,None,&m::remote_manifest::reference(&e).unwrap(),[4;32],"review",false).unwrap();
    let committed=Committed{step:plan.step().fingerprint,head:Head{installation:"stripe".into(),revision:1,
        activation:1,active:Some(Version{revision:1,installed:change.next().unwrap().clone()}),retired:false},
        evidence:[5;32],accounts_revoked:true};
    let review=change.approve(&policy,2,100,true).unwrap();
    let permit=c.authorize_remote_commit(&s,change,review,&manager,&policy,3,100).unwrap();
    assert!(manager.installed().next().is_none());
    let receipt=plan.confirm(&s,committed,true).unwrap();
    assert_eq!(c.project_remote_commit(&s,permit,&mut manager,receipt,100),Err(m::Error::Expired));
    assert!(manager.installed().next().is_none());
}

#[test]
fn restored_canonical_installations_do_not_recover_publisher_trust() {
    use ai_tool_broker::installation_journal::{Head,Version};
    let s=scope("chat");
    let mut c=m::Catalog::new(s.clone(),[1;32]).unwrap();
    let mut manager=ConnectorManager::new(s.clone(),[2;32]).unwrap();
    let e=m::initial::canonical_draft("stripe").unwrap();
    let installed=m::Installed{key:e.key.clone(),digest:m::entry_digest(&e).unwrap(),manifest:e.manifest_sha256};
    let record=||m::RemoteInstallation{head:Head{installation:"stripe".into(),revision:1,activation:1,
        active:Some(Version{revision:1,installed:installed.clone()}),retired:false},entry:e.clone(),history:vec![]};
    let mut bad=record();bad.entry.manifest_sha256=[9;32];
    assert!(c.restore_remote_installations(&s,0,&mut manager,vec![record(),bad],2,true).is_err());
    assert!(manager.installed().next().is_none());
    assert_eq!(c.revision(),0);
    let r=c.restore_remote_installations(&s,0,&mut manager,vec![record()],2,true).unwrap();
    assert_eq!(c.installed(&s).unwrap(),vec![installed.clone()]);
    assert_eq!(c.page(&s,r,&m::Filter::default(),None,4,2).unwrap().cards[0].trust,m::Trust::Unverified);
    assert!(c.restore_remote_installations(&s,r,&mut manager,vec![record()],3,true).is_err());
}
