#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, JobId, OwnerId, RunId, Support, Version, WorkspaceId};
use ai_provider_gateway::{self as p, credential_broker as c};
use sha2::Digest;
fn ev(id: &str) -> EvidenceId {
    EvidenceId::parse(id).unwrap()
}
fn scope(chat: &str) -> p::Scope {
    p::Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(chat).unwrap(),
    }
}
fn account(name: &str) -> p::AccountKey {
    p::AccountKey {
        owner: scope("chat").owner,
        provider: p::ProviderId::parse("fixture").unwrap(),
        account: p::AccountId::parse(name).unwrap(),
    }
}
fn access() -> c::Access {
    c::Access {
        node: c::Node {
            id: [1; 32],
            epoch: 1,
            certificate_spki: [2; 32],
        },
        job: c::Job {
            id: JobId::parse("job").unwrap(),
            run: RunId::parse("run").unwrap(),
            scope: scope("chat"),
            revision: [3; 32],
            fence: 1,
            deadline_ms: 500,
        },
        credential: c::CredentialRef {
            id: [4; 32],
            generation: 1,
            account: account("git"),
            service: c::Service::Git,
        },
        operation: c::Operation::Git(c::GitOperation {
            action: c::GitAction::Fetch,
            repository: [5; 32],
            remote: [6; 32],
            parameters: [7; 32],
            push_precondition: None,
        }),
        policy_revision: [8; 32],
        limits: c::Limits {
            max_result_bytes: 1024,
            effect_ms: 100,
        },
    }
}
fn live(a: &c::Access) -> c::Live {
    c::Live {
        access: a.clone(),
        evidence: ev("live"),
        observed_ms: 0,
        valid_until_ms: 200,
        authenticated_peer: true,
        node_online: true,
        job_active: true,
        credential_current: true,
        principal_ready: true,
        target_reviewed: true,
        provider: None,
    }
}
fn broker() -> c::Broker {
    c::Broker::new([10; 32], 0).unwrap()
}
fn issue(b: &mut c::Broker, a: &c::Access, l: &c::Live, id: &str, nonce: u8) -> c::Grant {
    let r = b.review(1, a.clone(), l, ev(id), 20).unwrap();
    b.issue(2, r, l, [nonce; 32], true, false).unwrap()
}
fn result(g: c::Grant) -> c::ResultMetadata {
    c::ResultMetadata {
        grant: g,
        outcome: c::Outcome::Completed,
        evidence: ev("result"),
        result_sha256: [20; 32],
        result_bytes: 5,
        tokens: None,
        zero_additional_cost: true,
        redaction_verified: true,
        effects_resolved: true,
    }
}
#[test]
fn exact_grant_single_use_and_audience() {
    let mut b = broker();
    let a = access();
    let l = live(&a);
    let g = issue(&mut b, &a, &l, "review", 11);
    let mut other = a.node;
    other.epoch = 2;
    assert!(matches!(b.redeem(3, g, other, &l), Err(c::Error::Scope)));
    assert_eq!(b.phase(&g), Some(c::Phase::Issued));
    let d = b.redeem(3, g, a.node, &l).unwrap();
    assert_eq!(d.access(), &a);
    assert!(matches!(b.redeem(3, g, a.node, &l), Err(c::Error::State)));
    b.finish(4, d, result(g), &l).unwrap();
    assert_eq!(b.phase(&g), Some(c::Phase::Completed));
    assert_eq!(b.records().len(), 3);
}
#[test]
fn cross_job_target_scope_or_credential_change_revokes_grant() {
    for case in 0..5 {
        let mut b = broker();
        let a = access();
        let l = live(&a);
        let g = issue(&mut b, &a, &l, "review", 11);
        let mut wrong = l.clone();
        match case {
            0 => wrong.access.job.scope = scope("other"),
            1 => wrong.access.job.fence = 2,
            2 => wrong.access.credential.generation = 2,
            3 => wrong.access.policy_revision = [99; 32],
            _ => {
                if let c::Operation::Git(ref mut git) = wrong.access.operation {
                    git.remote = [99; 32];
                }
            }
        }
        assert!(matches!(
            b.redeem(3, g, a.node, &wrong),
            Err(c::Error::Stale)
        ));
        assert_eq!(b.phase(&g), Some(c::Phase::Revoked));
    }
}
#[test]
fn push_requires_exact_precondition_and_extra_confirmation() {
    let mut b = broker();
    let mut a = access();
    if let c::Operation::Git(ref mut g) = a.operation {
        g.action = c::GitAction::Push;
    }
    assert_eq!(
        b.review(1, a.clone(), &live(&a), ev("review"), 20),
        Err(c::Error::Invalid)
    );
    if let c::Operation::Git(ref mut g) = a.operation {
        g.push_precondition = Some([33; 32]);
    }
    let l = live(&a);
    let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
    assert_eq!(
        b.issue(2, r.clone(), &l, [11; 32], true, false),
        Err(c::Error::Denied)
    );
    assert_eq!(
        b.issue(2, r.clone(), &l, [11; 32], false, true),
        Err(c::Error::Denied)
    );
    assert!(b.issue(2, r, &l, [11; 32], true, true).is_ok());
}
#[test]
fn expiry_nonce_and_review_replay_and_new_broker_instance() {
    let mut b = broker();
    let a = access();
    let l = live(&a);
    let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
    let mut other = broker();
    assert_eq!(
        other.issue(2, r.clone(), &l, [11; 32], true, false),
        Err(c::Error::Stale)
    );
    let g = b.issue(2, r.clone(), &l, [11; 32], true, false).unwrap();
    assert_eq!(
        b.issue(2, r, &l, [12; 32], true, false),
        Err(c::Error::Evidence)
    );
    b.advance(21).unwrap();
    assert_eq!(b.phase(&g), Some(c::Phase::Expired));
    assert!(matches!(b.redeem(21, g, a.node, &l), Err(c::Error::State)));
    let r = b.review(22, a, &l, ev("new"), 20).unwrap();
    assert_eq!(
        b.issue(22, r, &l, [11; 32], true, false),
        Err(c::Error::Evidence)
    );
}
#[test]
fn revocation_and_uncertain_effect_hold_account_across_rotated_locator() {
    let mut b = broker();
    let a = access();
    let l = live(&a);
    let g = issue(&mut b, &a, &l, "review", 11);
    let _d = b.redeem(3, g, a.node, &l).unwrap();
    assert_eq!(b.revoke_node(4, a.node.id).unwrap(), vec![g]);
    assert_eq!(b.stop_required(), vec![g]);
    let mut next = a.clone();
    next.node.id = [31; 32];
    next.credential.id = [32; 32];
    next.credential.generation = 2;
    next.job.id = JobId::parse("other-job").unwrap();
    let nl = live(&next);
    let r = b.review(5, next.clone(), &nl, ev("next"), 20).unwrap();
    assert_eq!(
        b.issue(5, r.clone(), &nl, [12; 32], true, false),
        Err(c::Error::Busy)
    );
    assert_eq!(
        b.reconcile(5, &g, ev("reconciled"), false, true, true),
        Err(c::Error::Evidence)
    );
    b.reconcile(5, &g, ev("reconciled"), true, true, true)
        .unwrap();
    assert_eq!(b.phase(&g), Some(c::Phase::Reconciled));
    assert!(b.issue(5, r, &nl, [12; 32], true, false).is_ok());
    assert_eq!(b.review(5, a, &l, ev("revoked"), 20), Err(c::Error::Denied));
}
#[test]
fn unavailable_principal_denies_and_never_resurrects_issued_grants() {
    let mut b = broker();
    let a = access();
    let l = live(&a);
    let g = issue(&mut b, &a, &l, "review", 11);
    b.set_available(3, false, false).unwrap();
    assert_eq!(b.phase(&g), Some(c::Phase::Revoked));
    assert_eq!(
        b.review(3, a.clone(), &l, ev("offline"), 20),
        Err(c::Error::Offline)
    );
    assert_eq!(b.set_available(3, true, false), Err(c::Error::Denied));
    b.set_available(3, true, true).unwrap();
    assert!(matches!(b.redeem(4, g, a.node, &l), Err(c::Error::State)));
}
#[test]
fn deadline_or_revocation_during_effect_is_unknown_not_retry() {
    let mut b = broker();
    let a = access();
    let mut l = live(&a);
    l.valid_until_ms = 40;
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    b.advance(40).unwrap();
    assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
    assert_eq!(b.finish(40, d, result(g), &l), Err(c::Error::State));
    let mut b = broker();
    let l = live(&a);
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    let mut l = live(&a);
    l.credential_current = false;
    assert_eq!(b.revalidate(4, &d, &l), Err(c::Error::Denied));
    assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
}
#[test]
fn missing_redaction_cleanup_or_oversized_result_holds_effect() {
    for case in 0..3 {
        let mut b = broker();
        let a = access();
        let l = live(&a);
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        let mut r = result(g);
        if case == 0 {
            r.redaction_verified = false;
        } else if case == 1 {
            r.effects_resolved = false;
        } else {
            r.result_bytes = 1025;
        }
        assert_eq!(b.finish(4, d, r, &l), Err(c::Error::Evidence));
        assert_eq!(b.stop_required(), vec![g]);
    }
}
fn native(billing: p::Billing) -> (c::Access, c::Live) {
    let mut a = access();
    a.credential.account = account("provider");
    a.credential.account.provider = p::ProviderId::parse("codex").unwrap();
    a.credential.service = c::Service::NativeProvider;
    let model = p::ModelId::parse("model").unwrap();
    let profile = p::AccountSnapshot {
        key: a.credential.account.clone(),
        scope: a.job.scope.clone(),
        state: p::AccountState::Active,
        billing,
        valid_until_ms: 200,
    };
    let negotiated = p::Negotiated {
        account: profile.key.clone(),
        model: model.clone(),
        revision: p::NegotiationId::parse("rev").unwrap(),
        contract: Version::V1,
        valid_until_ms: 200,
        capabilities: p::Capabilities {
            agent: Support::Supported,
            ..p::Capabilities::default()
        },
        efforts: vec![],
    };
    let binding = p::Binding::admit(
        p::Selection {
            scope: profile.scope.clone(),
            account: profile.key.clone(),
            model,
            mode: p::Mode::NativeAgent,
            effort: None,
        },
        &profile,
        &negotiated,
        0,
    )
    .unwrap();
    let thread = p::ThreadBinding::new(
        p::ThreadId::parse("thread").unwrap(),
        binding,
        p::ThreadOrigin::New,
    )
    .unwrap();
    a.operation = c::Operation::Native(Box::new(c::NativeOperation {
        thread,
        request_sha256: sha2::Sha256::digest(b"fixture prompt").into(),
        max_tokens: 100,
    }));
    let mut l = live(&a);
    l.provider = Some(c::ProviderLive {
        profile,
        negotiated,
        native_use_authorized: true,
        zero_additional_cost_confirmed: true,
    });
    (a, l)
}
#[test]
fn a2_blocks_api_unknown_and_unapproved_native_use() {
    for billing in [p::Billing::Api, p::Billing::Unknown, p::Billing::Local] {
        let (a, l) = native(billing);
        assert_eq!(
            broker().review(1, a, &l, ev("review"), 20),
            Err(c::Error::Budget)
        );
    }
    let (a, mut l) = native(p::Billing::Subscription);
    l.provider.as_mut().unwrap().native_use_authorized = false;
    assert_eq!(
        broker().review(1, a, &l, ev("review"), 20),
        Err(c::Error::Budget)
    );
}
#[test]
fn provider_binding_and_usage_are_exact_no_paid_fallback() {
    let (a, l) = native(p::Billing::Subscription);
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    let mut r = result(g);
    r.tokens = Some(101);
    assert_eq!(b.finish(4, d, r, &l), Err(c::Error::Evidence));
    assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
    assert_eq!(
        b.reconcile(5, &g, ev("reconcile"), true, true, false),
        Err(c::Error::Evidence)
    );
    b.reconcile(5, &g, ev("reconcile"), true, true, true)
        .unwrap();
    let (a, l) = native(p::Billing::Subscription);
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let mut changed = l.clone();
    changed.provider.as_mut().unwrap().profile.state = p::AccountState::Revoked;
    assert!(matches!(
        b.redeem(3, g, a.node, &changed),
        Err(c::Error::Stale)
    ));
}
#[test]
fn credential_and_job_revocation_latch_before_first_issue() {
    let mut b = broker();
    let a = access();
    let l = live(&a);
    b.revoke_credential(1, a.credential.id).unwrap();
    assert_eq!(
        b.review(1, a.clone(), &l, ev("review"), 20),
        Err(c::Error::Denied)
    );
    let mut b = broker();
    b.revoke_job(1, &a.job.id).unwrap();
    assert_eq!(b.review(1, a, &l, ev("review"), 20), Err(c::Error::Denied));
}
#[test]
fn unpaired_or_unreviewed_host_observation_does_not_authorize() {
    let a = access();
    let mut l = live(&a);
    l.authenticated_peer = false;
    assert_eq!(
        broker().review(1, a.clone(), &l, ev("review"), 20),
        Err(c::Error::Denied)
    );
    l.authenticated_peer = true;
    l.target_reviewed = false;
    assert_eq!(
        broker().review(1, a, &l, ev("review"), 20),
        Err(c::Error::Denied)
    );
}

#[test]
fn revoked_account_cannot_be_reopened_via_new_locator() {
    let a = access();
    let l = live(&a);
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let _d = b.redeem(3, g, a.node, &l).unwrap();
    assert_eq!(b.revoke_account(4, &a.credential.account).unwrap(), vec![g]);
    b.reconcile(5, &g, ev("reconciled"), true, true, true)
        .unwrap();
    let mut next = a.clone();
    next.credential.id = [55; 32];
    next.credential.generation = 2;
    assert_eq!(
        b.review(6, next.clone(), &live(&next), ev("new"), 20),
        Err(c::Error::Denied)
    );
}
#[test]
fn locator_account_and_generation_do_not_alias_after_completion() {
    let a = access();
    let l = live(&a);
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    b.finish(4, d, result(g), &l).unwrap();
    let mut changed = a.clone();
    changed.credential.account = account("other");
    assert_eq!(
        b.review(5, changed.clone(), &live(&changed), ev("new"), 20),
        Err(c::Error::Stale)
    );
    changed = a.clone();
    changed.credential.generation = 2;
    let cl = live(&changed);
    let r = b.review(5, changed, &cl, ev("rotate"), 20).unwrap();
    let g = b.issue(5, r, &cl, [12; 32], true, false).unwrap();
    b.interrupt(6, &g).unwrap();
    assert_eq!(b.review(7, a, &l, ev("old"), 20), Err(c::Error::Stale));
}
#[test]
fn stale_observation_cannot_extend_live_lease_and_finish_revalidates() {
    let a = access();
    let mut l = live(&a);
    l.valid_until_ms = 30;
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    let mut changed = l.clone();
    changed.valid_until_ms = 60;
    assert_eq!(b.revalidate(4, &d, &changed), Err(c::Error::Stale));
    assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    let mut changed = l.clone();
    changed.observed_ms = 4;
    changed.evidence = ev("fresh");
    changed.valid_until_ms = 50;
    b.revalidate(4, &d, &changed).unwrap();
    changed.credential_current = false;
    assert_eq!(b.finish(5, d, result(g), &changed), Err(c::Error::Denied));
    assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
}
#[test]
fn native_unknown_cost_blocks_other_accounts_globally() {
    let (a, l) = native(p::Billing::Subscription);
    let mut b = broker();
    let g = issue(&mut b, &a, &l, "review", 11);
    let d = b.redeem(3, g, a.node, &l).unwrap();
    let mut r = result(g);
    r.tokens = Some(20);
    r.zero_additional_cost = false;
    assert_eq!(b.finish(4, d, r, &l), Err(c::Error::Evidence));
    let (mut next, mut nl) = native(p::Billing::Subscription);
    next.job.id = JobId::parse("different-job").unwrap();
    next.credential.id = [60; 32];
    next.credential.account = account("other");
    let provider = nl.provider.as_mut().unwrap();
    provider.profile.key = next.credential.account.clone();
    provider.negotiated.account = next.credential.account.clone();
    if let c::Operation::Native(n) = &mut next.operation {
        let mut selection = n.thread.binding().selection().clone();
        selection.account = next.credential.account.clone();
        let binding =
            p::Binding::admit(selection, &provider.profile, &provider.negotiated, 5).unwrap();
        n.thread = p::ThreadBinding::new(
            p::ThreadId::parse("other-thread").unwrap(),
            binding,
            p::ThreadOrigin::New,
        )
        .unwrap();
    }
    nl.access = next.clone();
    let r = b.review(5, next, &nl, ev("other-review"), 20).unwrap();
    assert_eq!(
        b.issue(5, r, &nl, [12; 32], true, false),
        Err(c::Error::Busy)
    );
}

mod vault_tests {
    use super::*;
    use ai_provider_gateway::credential_vault as v;
    use std::{cell::Cell, collections::BTreeMap, rc::Rc};

    #[derive(Default)]
    struct Store {
        values: BTreeMap<String, Vec<u8>>,
        fail_delete: Rc<Cell<bool>>,
        fail_write: bool,
    }
    impl v::OsStore for Store {
        fn read(&mut self, target: &str) -> Result<Vec<u8>, v::BackendError> {
            self.values
                .get(target)
                .cloned()
                .ok_or(v::BackendError::NotFound)
        }
        fn write(&mut self, target: &str, value: &[u8]) -> Result<(), v::BackendError> {
            self.values.insert(target.to_owned(), value.to_vec());
            if self.fail_write {
                Err(v::BackendError::Failed)
            } else {
                Ok(())
            }
        }
        fn delete(&mut self, target: &str) -> Result<(), v::BackendError> {
            if self.fail_delete.get() {
                return Err(v::BackendError::Unavailable);
            }
            self.values
                .remove(target)
                .map(|_| ())
                .ok_or(v::BackendError::NotFound)
        }
    }
    fn slot(a: &c::Access) -> v::Slot {
        v::Slot {
            locator: a.credential.id,
            generation: a.credential.generation,
            account: a.credential.account.clone(),
            purpose: v::Purpose::Git,
            expires_ms: 100,
        }
    }
    fn secret() -> v::Secret {
        v::Secret::from_bytes(b"fixture-only-secret".to_vec()).unwrap()
    }

    #[test]
    fn exact_dispatch_one_read_and_no_secret_debug() {
        let a = access();
        let l = live(&a);
        let mut b = broker();
        let mut vault = v::Vault::new(Store::default(), 0);
        let s = slot(&a);
        assert_eq!(format!("{:?}", secret()), "Secret([REDACTED])");
        vault.create(0, s.clone(), secret(), true).unwrap();
        assert_eq!(vault.state(&s), Some(v::State::Active));
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        vault
            .with_dispatched_secret(4, &mut b, &d, &l, |bytes| {
                assert_eq!(bytes, b"fixture-only-secret");
                Ok(())
            })
            .unwrap();
        assert_eq!(
            vault.with_dispatched_secret(5, &mut b, &d, &l, |_| panic!("replay")),
            Err(v::Error::Denied)
        );
        b.finish(6, d, result(g), &l).unwrap();
    }

    #[test]
    fn expiry_and_cross_account_deny_without_secret() {
        let a = access();
        let mut b = broker();
        let l = live(&a);
        let mut vault = v::Vault::new(Store::default(), 0);
        let mut s = slot(&a);
        s.account = account("different");
        vault.create(0, s, secret(), true).unwrap();
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        assert_eq!(
            vault.with_dispatched_secret(4, &mut b, &d, &l, |_| panic!("cross account")),
            Err(v::Error::Denied)
        );
        assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        let mut vault = v::Vault::new(Store::default(), 0);
        let mut s = slot(&a);
        s.expires_ms = 4;
        vault.create(0, s, secret(), true).unwrap();
        let mut b = broker();
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        assert_eq!(
            vault.with_dispatched_secret(4, &mut b, &d, &l, |_| panic!("expired")),
            Err(v::Error::Denied)
        );
    }

    #[test]
    fn revoke_waits_for_reconciliation_then_delete_and_rotate() {
        let a = access();
        let l = live(&a);
        let mut b = broker();
        let mut vault = v::Vault::new(Store::default(), 0);
        let s = slot(&a);
        vault.create(0, s.clone(), secret(), true).unwrap();
        let g = issue(&mut b, &a, &l, "review", 11);
        let _d = b.redeem(3, g, a.node, &l).unwrap();
        assert_eq!(vault.remove(4, &mut b, &s, true), Err(v::Error::Busy));
        assert_eq!(vault.remove(5, &mut b, &s, true), Err(v::Error::Busy));
        assert_eq!(vault.state(&s), Some(v::State::Revoked));
        b.reconcile(6, &g, ev("reconciled"), true, true, true)
            .unwrap();
        vault.remove(7, &mut b, &s, true).unwrap();
        let mut next = s.clone();
        next.locator = [41; 32];
        assert_eq!(
            vault.create(8, next.clone(), secret(), true),
            Err(v::Error::Invalid)
        );
        next.generation += 1;
        vault.create(8, next, secret(), true).unwrap();
        assert_eq!(vault.state(&s), Some(v::State::Deleted));
    }

    #[test]
    fn ambiguous_backend_write_blocks_reuse_and_delete_failure_is_closed() {
        let a = access();
        let mut b = broker();
        let s = slot(&a);
        let fail = Rc::new(Cell::new(true));
        let mut vault = v::Vault::new(
            Store {
                fail_write: true,
                fail_delete: fail.clone(),
                ..Store::default()
            },
            0,
        );
        assert_eq!(
            vault.create(0, s.clone(), secret(), true),
            Err(v::Error::Uncertain)
        );
        assert!(!vault.is_current(&a.credential, 1));
        assert_eq!(vault.remove(1, &mut b, &s, true), Err(v::Error::Uncertain));
        fail.set(false);
        vault.remove(2, &mut b, &s, true).unwrap();
        assert_eq!(vault.state(&s), Some(v::State::Deleted));
    }

    #[test]
    fn explicit_confirmation_and_connector_cannot_be_used_as_git() {
        let a = access();
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut vault = v::Vault::new(Store::default(), 0);
        assert_eq!(
            vault.create(0, s.clone(), secret(), false),
            Err(v::Error::Denied)
        );
        vault.create(0, s, secret(), true).unwrap();
        assert!(!vault.is_current(&a.credential, 0));
        assert_eq!(
            v::LogStatus::Suppressed.public_message(),
            "credential-bearing output suppressed"
        );
    }
}

mod durable_vault_tests {
    use super::*;
    use ai_provider_gateway::credential_vault::{self as v, OsStore as _, journal as j};
    use sqlx::sqlite::SqlitePoolOptions;
    use std::{cell::RefCell, collections::BTreeMap, rc::Rc};

    #[derive(Clone, Default)]
    struct Store(Rc<RefCell<BTreeMap<String, Vec<u8>>>>);
    impl v::OsStore for Store {
        fn read(&mut self, target: &str) -> Result<Vec<u8>, v::BackendError> {
            self.0
                .borrow()
                .get(target)
                .cloned()
                .ok_or(v::BackendError::NotFound)
        }
        fn write(&mut self, target: &str, value: &[u8]) -> Result<(), v::BackendError> {
            self.0
                .borrow_mut()
                .insert(target.to_owned(), value.to_vec());
            Ok(())
        }
        fn delete(&mut self, target: &str) -> Result<(), v::BackendError> {
            self.0
                .borrow_mut()
                .remove(target)
                .map(|_| ())
                .ok_or(v::BackendError::NotFound)
        }
    }
    async fn pool() -> sqlx::SqlitePool {
        let p = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../../../docs/evidence/f12a-f19e-credential-broker/credential-journal-candidate.sql"
        ))
        .execute(&p)
        .await
        .unwrap();
        p
    }
    fn journal(p: &sqlx::SqlitePool) -> j::SqliteJournal {
        j::SqliteJournal::new(p.clone(), scope("chat").owner)
    }
    fn slot(a: &c::Access) -> v::Slot {
        v::Slot {
            locator: a.credential.id,
            generation: 1,
            account: a.credential.account.clone(),
            purpose: v::Purpose::Git,
            expires_ms: 100,
        }
    }
    fn secret() -> v::Secret {
        v::Secret::from_bytes(b"fixture-only-secret".to_vec()).unwrap()
    }

    #[derive(Clone, Copy)]
    enum Fault {
        None,
        LostWrite,
        WrongWrite,
        UnreadableWrite,
        LostDelete,
        FalseAbsent,
        UnreadableDelete,
    }

    struct FaultStore {
        inner: Store,
        fault: Rc<std::cell::Cell<Fault>>,
        unreadable: bool,
    }

    impl v::OsStore for FaultStore {
        fn read(&mut self, target: &str) -> Result<Vec<u8>, v::BackendError> {
            if self.unreadable {
                return Err(v::BackendError::Unavailable);
            }
            self.inner.read(target)
        }
        fn write(&mut self, target: &str, value: &[u8]) -> Result<(), v::BackendError> {
            match self.fault.get() {
                Fault::LostWrite => Ok(()),
                Fault::WrongWrite => {
                    let mut wrong = value.to_vec();
                    if let Some(first) = wrong.first_mut() {
                        *first ^= 1;
                    }
                    self.inner.write(target, &wrong)
                }
                Fault::UnreadableWrite => {
                    self.inner.write(target, value)?;
                    self.unreadable = true;
                    Ok(())
                }
                _ => self.inner.write(target, value),
            }
        }
        fn delete(&mut self, target: &str) -> Result<(), v::BackendError> {
            match self.fault.get() {
                Fault::LostDelete => Ok(()),
                Fault::FalseAbsent => Err(v::BackendError::NotFound),
                Fault::UnreadableDelete => {
                    self.inner.delete(target)?;
                    self.unreadable = true;
                    Ok(())
                }
                _ => self.inner.delete(target),
            }
        }
    }

    #[tokio::test]
    async fn acknowledged_but_unverified_create_keeps_intent_across_restart() {
        for failure in [Fault::LostWrite, Fault::WrongWrite, Fault::UnreadableWrite] {
            let p = pool().await;
            let store = Store::default();
            let fault = Rc::new(std::cell::Cell::new(failure));
            let a = access();
            let s = slot(&a);
            let backend = FaultStore {
                inner: store.clone(),
                fault: fault.clone(),
                unreadable: false,
            };
            let mut vault = j::DurableVault::initialize(backend, journal(&p), 0)
                .await
                .unwrap();
            assert_eq!(
                vault.create(1, s.clone(), secret(), true).await,
                Err(j::Error::Vault(v::Error::Uncertain))
            );
            assert_eq!(vault.state(&s), Some(v::State::Uncertain));
            assert_eq!(vault.pending(), Some(j::IntentKind::Create));
            assert!(!vault.is_current(&a.credential, 2));
            assert_eq!(vault.revision(), 1);
            drop(vault);
            let mut recovered = j::DurableVault::open(store.clone(), journal(&p), 1, 2)
                .await
                .unwrap();
            assert_eq!(recovered.pending(), Some(j::IntentKind::Create));
            assert!(!recovered.is_current(&a.credential, 2));
            recovered
                .quarantine_recovered(2, ev("verified-create-recovery"), true, true, true, true)
                .await
                .unwrap();
            assert_eq!(recovered.state(&s), Some(v::State::Revoked));
            assert!(!recovered.is_current(&a.credential, 2));
            recovered.remove(3, &mut broker(), &s, true).await.unwrap();
            assert!(store.0.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn acknowledged_but_unverified_delete_keeps_revocation_and_intent() {
        for failure in [
            Fault::LostDelete,
            Fault::FalseAbsent,
            Fault::UnreadableDelete,
        ] {
            let p = pool().await;
            let store = Store::default();
            let fault = Rc::new(std::cell::Cell::new(Fault::None));
            let a = access();
            let s = slot(&a);
            let backend = FaultStore {
                inner: store.clone(),
                fault: fault.clone(),
                unreadable: false,
            };
            let mut vault = j::DurableVault::initialize(backend, journal(&p), 0)
                .await
                .unwrap();
            vault.create(1, s.clone(), secret(), true).await.unwrap();
            fault.set(failure);
            assert_eq!(
                vault.remove(2, &mut broker(), &s, true).await,
                Err(j::Error::Vault(v::Error::Uncertain))
            );
            assert_eq!(vault.state(&s), Some(v::State::Uncertain));
            assert_eq!(vault.pending(), Some(j::IntentKind::Delete));
            assert_eq!(vault.revision(), 3);
            assert!(!vault.is_current(&a.credential, 2));
            drop(vault);
            let mut recovered = j::DurableVault::open(store.clone(), journal(&p), 3, 3)
                .await
                .unwrap();
            assert_eq!(recovered.state(&s), Some(v::State::Revoked));
            assert_eq!(recovered.pending(), Some(j::IntentKind::Delete));
            recovered
                .quarantine_recovered(3, ev("verified-delete-recovery"), true, true, true, true)
                .await
                .unwrap();
            recovered.remove(4, &mut broker(), &s, true).await.unwrap();
            assert_eq!(recovered.state(&s), Some(v::State::Deleted));
            assert!(store.0.borrow().is_empty());
        }
    }

    #[tokio::test]
    async fn restore_active_slot_and_cas_rejects_stale_writer() {
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let s = slot(&a);
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        assert!(
            j::DurableVault::initialize(store.clone(), journal(&p), 0)
                .await
                .is_err()
        );
        vault.create(1, s.clone(), secret(), true).await.unwrap();
        assert_eq!(vault.revision(), 2);
        let mut stale = j::DurableVault::open(store.clone(), journal(&p), 2, 1)
            .await
            .unwrap();
        assert!(stale.is_current(&a.credential, 1));
        assert!(
            j::DurableVault::open(store.clone(), journal(&p), 1, 1)
                .await
                .is_err()
        );
        let mut b = broker();
        vault.remove(2, &mut b, &s, true).await.unwrap();
        let mut next = s.clone();
        next.generation = 2;
        next.locator = [44; 32];
        next.account = account("other");
        assert_eq!(
            stale.create(3, next, secret(), true).await,
            Err(j::Error::Stale)
        );
        assert!(store.0.borrow().is_empty());
        let loaded = j::DurableVault::open(store, journal(&p), 4, 3)
            .await
            .unwrap();
        assert_eq!(loaded.state(&s), Some(v::State::Deleted));
    }

    #[tokio::test]
    async fn crash_after_use_holds_every_account_until_quarantine() {
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, s.clone(), secret(), true).await.unwrap();
        let mut b = broker();
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        vault
            .use_secret(4, &mut b, &d, &l, |bytes| {
                assert_eq!(bytes, b"fixture-only-secret");
                Ok(())
            })
            .await
            .unwrap();
        assert_eq!(vault.finish_use(&b, &g).await, Err(j::Error::Recovery));
        let snapshot: String = sqlx::query_scalar("SELECT snapshot FROM credential_registry")
            .fetch_one(&p)
            .await
            .unwrap();
        assert!(!snapshot.contains("fixture-only-secret"));
        let revision = vault.revision();
        drop(vault);
        drop(b);
        let mut recovered = j::DurableVault::open(store.clone(), journal(&p), revision, 5)
            .await
            .unwrap();
        assert_eq!(recovered.pending(), Some(j::IntentKind::Use));
        assert!(!recovered.is_current(&a.credential, 5));
        assert_eq!(
            recovered
                .quarantine_recovered(5, ev("recovery"), true, false, true, true)
                .await,
            Err(j::Error::Recovery)
        );
        recovered
            .quarantine_recovered(5, ev("recovery"), true, true, true, true)
            .await
            .unwrap();
        assert_eq!(recovered.state(&s), Some(v::State::Revoked));
        assert!(!recovered.is_current(&a.credential, 5));
        let mut fresh = broker();
        recovered.remove(6, &mut fresh, &s, true).await.unwrap();
        assert!(store.0.borrow().is_empty());
    }

    #[tokio::test]
    async fn terminal_use_clears_intent_and_stale_or_wrong_owner_are_denied() {
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        let mut wrong = s.clone();
        wrong.account.owner = OwnerId::parse("different").unwrap();
        assert_eq!(
            vault.create(1, wrong, secret(), true).await,
            Err(j::Error::Invalid)
        );
        vault.create(1, s, secret(), true).await.unwrap();
        let mut b = broker();
        let g = issue(&mut b, &a, &l, "review", 11);
        let d = b.redeem(3, g, a.node, &l).unwrap();
        vault
            .use_secret(4, &mut b, &d, &l, |_| Ok(()))
            .await
            .unwrap();
        b.finish(5, d, result(g), &l).unwrap();
        vault.finish_use(&b, &g).await.unwrap();
        assert!(vault.is_current(&a.credential, 5));
        assert!(
            j::DurableVault::open(store.clone(), journal(&p), 4, 3)
                .await
                .is_err()
        );
        let loaded = j::DurableVault::open(store, journal(&p), 4, 5)
            .await
            .unwrap();
        assert!(loaded.is_current(&a.credential, 5));
    }

    #[tokio::test]
    async fn durable_broker_projects_private_diagnostics_without_raw_output() {
        use ai_provider_gateway::credential_broker::journal as authority;
        use ai_provider_gateway::credential_vault::redaction::{Policy, Status};
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        let mut vault = j::DurableVault::initialize(store, journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, s, secret(), true).await.unwrap();
        let mut b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = b.redeem(3, g, a.node, &l).await.unwrap();
        let result = b
            .use_vault_diagnostic(
                &mut vault,
                4,
                &d,
                &l,
                Policy::LocalKnownSecret,
                |secret, capture| {
                    capture.push_stdout(b"status ");
                    capture.push_stdout(secret);
                    Ok(())
                },
            )
            .await
            .unwrap();
        assert_eq!(result.status(), Status::LocalRedacted);
        assert_eq!(
            result.local_diagnostic().map(|d| d.stdout()),
            Some("status [REDACTED]")
        );
        assert!(b.dispatch_held());
        b.finish(5, d, super::result(g), &l).await.unwrap();
        b.release_vault(&mut vault, &g).await.unwrap();
        assert!(!b.dispatch_held());
    }

    fn connector_access() -> (c::Access, c::connector_adapter::Request) {
        use c::connector_adapter::{ReadAction, Request};
        let mut a = access();
        a.credential.service = c::Service::Connector;
        a.credential.account.provider = p::ProviderId::parse("vercel").unwrap();
        let req = Request::new(ReadAction::VercelProject, [61; 32], [62; 32]).unwrap();
        a.operation = c::Operation::Connector(req.operation());
        (a, req)
    }
    fn connector_host(
        a: &c::Access,
        req: &c::connector_adapter::Request,
    ) -> c::connector_adapter::HostObservation {
        c::connector_adapter::HostObservation {
            account: a.credential.account.clone(),
            operation: req.operation(),
            policy_revision: a.policy_revision,
            observed_ms: 1,
            valid_until_ms: 100,
            official_adapter_verified: true,
            account_and_tenant_verified: true,
            resource_verified: true,
            read_scope_verified: true,
            exact_egress_verified: true,
            redirects_disabled: true,
            zero_additional_cost_verified: true,
            no_raw_output_verified: true,
        }
    }
    struct ConnectorFixture {
        calls: usize,
        outcome: c::Outcome,
    }
    impl c::connector_adapter::LocalConnectorAdapter for ConnectorFixture {
        fn execute(&mut self, p: &c::connector_adapter::Prepared, secret: &[u8]) -> c::Outcome {
            self.calls += 1;
            assert_eq!(p.account().provider.as_str(), "vercel");
            assert_eq!(p.request().resource(), [62; 32]);
            assert_eq!(secret, b"fixture-only-secret");
            self.outcome
        }
    }
    #[tokio::test]
    async fn connector_custody_exact_read_and_receipt() {
        use c::{journal as authority, remote_result::Completion};
        let p = pool().await;
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut vault = j::DurableVault::initialize(Store::default(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, s, secret(), true).await.unwrap();
        let mut b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = b.redeem(3, g, a.node, &l).await.unwrap();
        assert!(
            b.use_vault_secret(&mut vault, 4, &d, &l, |_| panic!(
                "generic connector access"
            ))
            .await
            .is_err()
        );
        let host = connector_host(&a, &req);
        let mut adapter = ConnectorFixture {
            calls: 0,
            outcome: c::Outcome::Completed,
        };
        assert_eq!(
            b.execute_connector(&mut vault, 4, &d, &l, &req, &host, &mut adapter)
                .await,
            Ok(c::Outcome::Completed)
        );
        assert!(
            b.execute_connector(&mut vault, 4, &d, &l, &req, &host, &mut adapter)
                .await
                .is_err()
        );
        assert_eq!(adapter.calls, 1);
        let receipt = b
            .complete_remote(
                5,
                d,
                ev("done"),
                Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true,
                },
                &l,
            )
            .await
            .unwrap();
        b.release_vault(&mut vault, &g).await.unwrap();
        assert_eq!(
            b.publish_remote(6, receipt, a.node, &l).unwrap(),
            br#"{"version":1,"action":"connector_read","status":"completed"}"#
        );
    }
    #[tokio::test]
    async fn connector_rejects_wrong_provider_target_cost_and_purpose() {
        use c::journal as authority;
        for case in 0..4 {
            let p = pool().await;
            let (mut a, req) = connector_access();
            if case == 0 {
                a.credential.account.provider = p::ProviderId::parse("neon").unwrap();
            }
            let l = live(&a);
            let mut s = slot(&a);
            if case != 3 {
                s.purpose = v::Purpose::Connector;
            }
            let mut vault = j::DurableVault::initialize(Store::default(), journal(&p), 0)
                .await
                .unwrap();
            vault.create(1, s, secret(), true).await.unwrap();
            let mut b = authority::DurableBroker::initialize(
                authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
                [10; 32],
                0,
            )
            .await
            .unwrap();
            let r = b.review(1, a.clone(), &l, ev("review"), 20);
            if case == 0 {
                assert!(r.is_err());
                continue;
            }
            let g = b
                .issue(2, r.unwrap(), &l, [11; 32], true, false)
                .await
                .unwrap();
            let d = b.redeem(3, g, a.node, &l).await.unwrap();
            let mut host = connector_host(&a, &req);
            if case == 1 {
                host.zero_additional_cost_verified = false;
            }
            if case == 2 {
                host.operation =
                    c::connector_adapter::Request::new(req.action(), [63; 32], [62; 32])
                        .unwrap()
                        .operation();
            }
            let mut adapter = ConnectorFixture {
                calls: 0,
                outcome: c::Outcome::Completed,
            };
            assert!(
                b.execute_connector(&mut vault, 4, &d, &l, &req, &host, &mut adapter)
                    .await
                    .is_err()
            );
            assert_eq!(adapter.calls, 0);
            assert!(b.dispatch_held());
        }
    }
    #[tokio::test]
    async fn connector_recovery_requires_cost_and_preserves_service() {
        use c::journal as authority;
        let p = pool().await;
        let (a, _) = connector_access();
        let l = live(&a);
        let mut b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = b.redeem(3, g, a.node, &l).await.unwrap();
        let rev = b.revision();
        drop(b);
        let mut b = authority::DurableBroker::open(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            rev,
            [12; 32],
            4,
        )
        .await
        .unwrap();
        assert!(b.recovery_required());
        assert!(
            b.reconcile_recovered(4, ev("recovered"), true, true, true, false)
                .await
                .is_err()
        );
        b.reconcile_recovered(4, ev("recovered"), true, true, true, true)
            .await
            .unwrap();
        assert!(b.review(5, a, &l, ev("again"), 20).is_err());
    }
    #[tokio::test]
    async fn connector_completion_without_adapter_is_denied() {
        use c::{journal as authority, remote_result::Completion};
        let p = pool().await;
        let (a, _) = connector_access();
        let l = live(&a);
        let mut b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = b.redeem(3, g, a.node, &l).await.unwrap();
        assert!(
            b.complete_remote(
                4,
                d,
                ev("done"),
                Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true
                },
                &l
            )
            .await
            .is_err()
        );
        assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
    }
    #[tokio::test]
    async fn legacy_authority_checkpoint_upgrades_without_losing_revocations() {
        use c::journal as authority;
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = b.redeem(3, g, a.node, &l).await.unwrap();
        let rev = b.revision();
        drop(b);
        let raw: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        let mut legacy: serde_json::Value = serde_json::from_str(&raw).unwrap();
        legacy["version"] = serde_json::json!(1);
        legacy.as_object_mut().unwrap().remove("available");
        for row in legacy["locators"].as_array_mut().unwrap() {
            row[2] = serde_json::json!(false);
        }
        legacy["hold"]["native"] = serde_json::json!(false);
        sqlx::query("UPDATE credential_authority SET revision=revision+1,snapshot=?")
            .bind(legacy.to_string())
            .execute(&p)
            .await
            .unwrap();
        let mut b = authority::DurableBroker::open(
            authority::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            rev + 1,
            [12; 32],
            4,
        )
        .await
        .unwrap();
        assert!(b.recovery_required());
        b.reconcile_recovered(4, ev("recovered"), true, true, true, false)
            .await
            .unwrap();
        assert!(b.review(5, a, &l, ev("again"), 20).is_err());
        let raw: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["version"],
            3
        );
    }

    fn replacement(old: &v::Slot) -> v::Slot {
        let mut next = old.clone();
        next.locator = [44; 32];
        next.generation += 1;
        next.expires_ms += 100;
        next
    }
    async fn authority(p: &sqlx::SqlitePool) -> c::journal::DurableBroker {
        c::journal::DurableBroker::initialize(
            c::journal::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn explicit_renewal_revokes_old_grants_and_creates_next_generation() {
        use v::lifecycle::{Health, Rotation};
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let old = slot(&a);
        let next = replacement(&old);
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, old.clone(), secret(), true).await.unwrap();
        assert_eq!(vault.inspect(80, 20).unwrap()[0].health, Health::Expiring);
        let mut b = authority(&p).await;
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        b.rotate_vault(
            &mut vault,
            3,
            &old,
            next.clone(),
            secret(),
            Rotation::Renew,
            true,
        )
        .await
        .unwrap();
        assert_eq!(b.phase(&g), Some(c::Phase::Revoked));
        assert_eq!(vault.state(&old), Some(v::State::Deleted));
        assert_eq!(vault.state(&next), Some(v::State::Active));
        assert_eq!(store.0.borrow().len(), 1);
        assert!(b.review(4, a.clone(), &l, ev("old"), 20).is_err());
        let mut a = a;
        a.credential.id = next.locator;
        a.credential.generation = next.generation;
        assert!(vault.is_current(&a.credential, 4));
        assert!(b.review(4, a.clone(), &live(&a), ev("new"), 20).is_ok());
    }
    #[tokio::test]
    async fn rotation_preflight_preserves_old_on_invalid_replacement() {
        use v::lifecycle::Rotation;
        for case in 0..6 {
            let p = pool().await;
            let store = Store::default();
            let a = access();
            let old = slot(&a);
            let mut next = replacement(&old);
            let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
                .await
                .unwrap();
            vault.create(1, old.clone(), secret(), true).await.unwrap();
            let mut b = authority(&p).await;
            match case {
                0 => next.generation += 1,
                1 => next.account = account("other"),
                2 => next.locator = old.locator,
                3 => next.expires_ms = old.expires_ms,
                4 => {
                    b.revoke_credential(2, next.locator).await.unwrap();
                }
                _ => {}
            }
            assert!(
                b.rotate_vault(
                    &mut vault,
                    3,
                    &old,
                    next,
                    secret(),
                    Rotation::Renew,
                    case != 5
                )
                .await
                .is_err()
            );
            assert_eq!(vault.state(&old), Some(v::State::Active));
            assert_eq!(store.0.borrow().len(), 1);
        }
    }
    #[tokio::test]
    async fn expiry_revokes_dispatched_grant_before_cleanup_and_never_renews() {
        use v::lifecycle::Health;
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let mut old = slot(&a);
        old.expires_ms = 4;
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, old.clone(), secret(), true).await.unwrap();
        let mut b = authority(&p).await;
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = b.redeem(3, g, a.node, &l).await.unwrap();
        assert!(b.expire_vault(&mut vault, 3, &old).await.is_err());
        assert_eq!(vault.inspect(4, 0).unwrap()[0].health, Health::Expired);
        assert_eq!(b.expire_vault(&mut vault, 4, &old).await.unwrap(), vec![g]);
        assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        assert!(!vault.is_current(&a.credential, 4));
        assert_eq!(store.0.borrow().len(), 1);
        b.reconcile_live(5, &g, ev("stopped"), true, true, true)
            .await
            .unwrap();
        b.release(&g).await.unwrap();
        b.expire_vault(&mut vault, 5, &old).await.unwrap();
        assert_eq!(vault.state(&old), Some(v::State::Revoked));
        assert_eq!(store.0.borrow().len(), 1);
    }
    #[tokio::test]
    async fn deleted_gap_requires_explicit_fresh_rotation_and_never_resurrects() {
        use v::lifecycle::Rotation;
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let old = slot(&a);
        let next = replacement(&old);
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, old.clone(), secret(), true).await.unwrap();
        let mut b = authority(&p).await;
        b.remove_vault(&mut vault, 2, &old, true).await.unwrap();
        let ar = b.revision();
        let vr = vault.revision();
        drop(b);
        drop(vault);
        let mut b = c::journal::DurableBroker::open(
            c::journal::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            ar,
            [12; 32],
            3,
        )
        .await
        .unwrap();
        let mut vault = j::DurableVault::open(store.clone(), journal(&p), vr, 3)
            .await
            .unwrap();
        assert!(store.0.borrow().is_empty());
        assert!(!vault.is_current(&a.credential, 3));
        assert!(
            b.rotate_vault(
                &mut vault,
                3,
                &old,
                next.clone(),
                secret(),
                Rotation::Renew,
                false
            )
            .await
            .is_err()
        );
        b.rotate_vault(
            &mut vault,
            4,
            &old,
            next.clone(),
            secret(),
            Rotation::Renew,
            true,
        )
        .await
        .unwrap();
        assert_eq!(vault.state(&old), Some(v::State::Deleted));
        assert_eq!(vault.state(&next), Some(v::State::Active));
    }
    struct FailReplacement {
        store: Store,
        fail: Rc<std::cell::Cell<bool>>,
    }
    impl v::OsStore for FailReplacement {
        fn read(&mut self, target: &str) -> Result<Vec<u8>, v::BackendError> {
            self.store.read(target)
        }
        fn write(&mut self, target: &str, value: &[u8]) -> Result<(), v::BackendError> {
            self.store.write(target, value)?;
            if self.fail.get() {
                Err(v::BackendError::Failed)
            } else {
                Ok(())
            }
        }
        fn delete(&mut self, target: &str) -> Result<(), v::BackendError> {
            self.store.delete(target)
        }
    }
    #[tokio::test]
    async fn ambiguous_replacement_write_is_quarantined_after_restart() {
        use v::lifecycle::Rotation;
        let p = pool().await;
        let store = Store::default();
        let fail = Rc::new(std::cell::Cell::new(false));
        let backend = || FailReplacement {
            store: store.clone(),
            fail: fail.clone(),
        };
        let a = access();
        let old = slot(&a);
        let next = replacement(&old);
        let mut vault = j::DurableVault::initialize(backend(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, old.clone(), secret(), true).await.unwrap();
        let mut b = authority(&p).await;
        fail.set(true);
        assert!(
            b.rotate_vault(
                &mut vault,
                2,
                &old,
                next.clone(),
                secret(),
                Rotation::Renew,
                true
            )
            .await
            .is_err()
        );
        assert_eq!(vault.pending(), Some(j::IntentKind::Create));
        assert!(!vault.is_current(&a.credential, 2));
        let vr = vault.revision();
        drop(vault);
        let mut vault = j::DurableVault::open(backend(), journal(&p), vr, 3)
            .await
            .unwrap();
        assert_eq!(vault.state(&old), Some(v::State::Deleted));
        assert_eq!(vault.pending(), Some(j::IntentKind::Create));
        vault
            .quarantine_recovered(3, ev("recovered"), true, true, true, true)
            .await
            .unwrap();
        assert_eq!(vault.state(&next), Some(v::State::Revoked));
        assert!(
            b.rotate_vault(
                &mut vault,
                4,
                &old,
                next.clone(),
                secret(),
                Rotation::Renew,
                true
            )
            .await
            .is_err()
        );
        b.remove_vault(&mut vault, 4, &next, true).await.unwrap();
        assert!(store.0.borrow().is_empty());
    }

    #[derive(Clone, Default)]
    struct AnchorFixture(std::sync::Arc<std::sync::Mutex<Vec<(c::anchor::Key, c::anchor::Stamp)>>>);
    impl c::anchor::Store for AnchorFixture {
        fn read(&self, key: &c::anchor::Key) -> Result<Option<c::anchor::Stamp>, c::anchor::Error> {
            Ok(self
                .0
                .lock()
                .unwrap()
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, s)| *s))
        }
        fn compare_exchange(
            &self,
            key: &c::anchor::Key,
            expected: Option<c::anchor::Stamp>,
            next: c::anchor::Stamp,
        ) -> Result<(), c::anchor::Error> {
            let mut rows = self.0.lock().unwrap();
            let current = rows.iter().position(|(k, _)| k == key);
            if current.map(|i| rows[i].1) != expected {
                return Err(c::anchor::Error::Conflict);
            }
            if let Some(i) = current {
                if rows[i].1.revision.checked_add(1) != Some(next.revision) {
                    return Err(c::anchor::Error::Conflict);
                }
                rows[i].1 = next;
            } else {
                if next.revision != 0 {
                    return Err(c::anchor::Error::Conflict);
                }
                rows.push((key.clone(), next));
            }
            Ok(())
        }
    }
    fn binding(store: &AnchorFixture, kind: c::anchor::Kind) -> c::anchor::Binding {
        c::anchor::Binding::new(
            c::anchor::Key::new([90; 32], scope("chat").owner, kind).unwrap(),
            Box::new(store.clone()),
        )
    }
    fn startup_config(
        p: &sqlx::SqlitePool,
        anchor: &AnchorFixture,
        path: &std::path::Path,
    ) -> c::startup::Configuration {
        c::startup::Configuration::new(
            p.clone(),
            scope("chat").owner,
            [90; 32],
            std::sync::Arc::new(anchor.clone()),
            c::startup::Lease::acquire(path).unwrap(),
        )
        .unwrap()
    }


    #[tokio::test]
    async fn startup_retains_canonical_host_guard_across_service_clones() {
        use c::startup::{Lease, Started};
        use std::sync::Arc;
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("instance.lock");
        std::fs::File::create(&path).unwrap();
        let host = Arc::new(Lease::acquire(&path).unwrap());
        let observer = Arc::downgrade(&host);
        let cfg = c::startup::Configuration::new(
            p.clone(),
            scope("chat").owner,
            [90; 32],
            Arc::new(anchor),
            Lease::retain_host_guard(host.clone()),
        )
        .unwrap();
        drop(host);
        assert!(observer.upgrade().is_some());
        assert!(Lease::acquire(&path).is_err());
        let Started::Suspended(service) = cfg
            .provision(&HostClock(1), true, || Ok(Store::default()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        let shared = service.shared();
        let retained = shared.clone();
        drop(shared);
        assert!(Lease::acquire(&path).is_err());
        drop(retained);
        assert!(observer.upgrade().is_none());
        assert!(Lease::acquire(&path).is_ok());
    }

    #[tokio::test]
    async fn startup_explicit_provision_reopen_and_lease_lifetime() {
        use c::startup::{Lease, Started};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        assert!(Lease::acquire(&path).is_err());
        let Started::Suspended(mut service) = cfg
            .provision(&HostClock(1), true, || Ok(store.clone()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        assert!(!service.available());
        assert!(Lease::acquire(&path).is_err());
        service.set_available(2, true, true).await.unwrap();
        let s = slot(&access());
        service.create(3, s.clone(), secret(), true).await.unwrap();
        let previous = service.revisions();
        let shared = service.shared();
        let retained = shared.clone();
        drop(shared);
        assert!(Lease::acquire(&path).is_err());
        drop(retained);
        let cfg = startup_config(&p, &anchor, &path);
        let Started::Suspended(mut service) = cfg
            .reopen(&HostClock(4), || Ok(store.clone()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        assert!(!service.available());
        assert!(service.revisions().0 > previous.0);
        let inv = service.account_inventory(4, &s.account, 0).await.unwrap();
        assert_eq!(inv.slots.len(), 1);
        assert!(!inv.available);
        drop(service);
        assert!(Lease::acquire(&path).is_ok());
    }

    #[tokio::test]
    async fn startup_rejects_missing_or_partial_external_state_without_opening_backend() {
        use c::startup::Error;
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        assert!(matches!(
            cfg.reopen(&HostClock(1), || -> Result<Store, v::BackendError> {
                panic!("backend opened")
            })
            .await,
            Err(Error::Anchor)
        ));
        let cfg = startup_config(&p, &anchor, &path);
        assert!(matches!(
            cfg.provision(
                &HostClock(1),
                false,
                || -> Result<Store, v::BackendError> { panic!("backend opened") }
            )
            .await,
            Err(Error::Invalid)
        ));
        let _vault = j::DurableVault::initialize(Store::default(), vault_journal(&p, &anchor), 1)
            .await
            .unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        assert!(matches!(
            cfg.provision(&HostClock(2), true, || -> Result<Store, v::BackendError> {
                panic!("backend opened")
            })
            .await,
            Err(Error::Anchor)
        ));
        let cfg = startup_config(&p, &anchor, &path);
        assert!(matches!(
            cfg.reopen(&HostClock(2), || -> Result<Store, v::BackendError> {
                panic!("backend opened")
            })
            .await,
            Err(Error::Anchor)
        ));
    }

    #[tokio::test]
    async fn startup_returns_recovery_not_live_service_for_interrupted_dispatch() {
        use c::startup::{Lease, Started};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        let Started::Suspended(mut service) = cfg
            .provision(&HostClock(0), true, || Ok(store.clone()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        service.set_available(1, true, true).await.unwrap();
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        service.create(1, s, secret(), true).await.unwrap();
        let review = service
            .review(2, a.clone(), &l, ev("review"), 20)
            .await
            .unwrap();
        let grant = service
            .issue(2, review, &l, [11; 32], true, false)
            .await
            .unwrap();
        let _dispatch = service.redeem(3, grant, a.node, &l).await.unwrap();
        drop(service);
        let cfg = startup_config(&p, &anchor, &path);
        let Started::Recovery(session) = cfg
            .reopen(&HostClock(4), || Ok(store.clone()))
            .await
            .unwrap()
        else {
            panic!("recovery required");
        };
        assert!(Lease::acquire(&path).is_err());
        let plan = session.plan().await.unwrap();
        assert!(plan.effect.is_some());
        let service = session.reconcile(5, approval(plan)).await.unwrap();
        assert!(!service.available());
        assert!(Lease::acquire(&path).is_err());
        drop(service);
        assert!(Lease::acquire(&path).is_ok());
    }

    #[tokio::test]
    async fn startup_tampered_vault_blocks_authority_epoch_advance() {
        use c::startup::Started;
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        let Started::Suspended(service) = cfg
            .provision(&HostClock(0), true, || Ok(Store::default()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        let rev = service.revisions().0;
        drop(service);
        sqlx::query("UPDATE credential_registry SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        assert!(
            cfg.reopen(&HostClock(1), || Ok(Store::default()))
                .await
                .is_err()
        );
        let actual: i64 = sqlx::query_scalar("SELECT revision FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(actual, rev as i64);
    }

    #[tokio::test]
    async fn startup_authenticates_both_journals_before_opening_os_store() {
        use c::startup::Started;
        for table in ["credential_authority", "credential_registry"] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("credential.lease");
            std::fs::File::create(&path).unwrap();
            let Started::Suspended(service) = startup_config(&p, &anchor, &path)
                .provision(&HostClock(1), true, || Ok(Store::default()))
                .await
                .unwrap()
            else {
                panic!("unexpected recovery");
            };
            let before = service.revisions();
            drop(service);
            // Static allowlist above, no caller-supplied SQL identifiers.
            sqlx::query(&format!(
                "UPDATE {table} SET revision=revision+1,snapshot=snapshot||' '"
            ))
            .execute(&p)
            .await
            .unwrap();
            let cfg = startup_config(&p, &anchor, &path);
            assert!(
                cfg.reopen(&HostClock(2), || -> Result<Store, v::BackendError> {
                    panic!("OS probe before authentication")
                })
                .await
                .is_err()
            );
            let actual: i64 = sqlx::query_scalar("SELECT revision FROM credential_authority")
                .fetch_one(&p)
                .await
                .unwrap();
            assert_eq!(
                actual,
                before.0 as i64
                    + if table == "credential_authority" {
                        1
                    } else {
                        0
                    }
            );
        }
    }

    #[tokio::test]
    async fn startup_persists_suspension_with_initial_and_reopened_epoch() {
        use c::startup::Started;
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let Started::Suspended(mut service) = startup_config(&p, &anchor, &path)
            .provision(&HostClock(1), true, || Ok(Store::default()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        assert_eq!(service.revisions(), (0, 0));
        assert!(!service.available());
        let raw: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["available"],
            false
        );
        service.set_available(2, true, true).await.unwrap();
        let before = service.revisions();
        drop(service);
        let Started::Suspended(service) = startup_config(&p, &anchor, &path)
            .reopen(&HostClock(3), || Ok(Store::default()))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        assert_eq!(service.revisions(), (before.0 + 1, before.1));
        assert!(!service.available());
        let raw: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["available"],
            false
        );
    }

    struct RegressingClock(std::cell::Cell<u64>);
    impl c::host::Clock for RegressingClock {
        fn now_ms(&self) -> Result<u64, c::host::Error> {
            let n = self.0.get();
            self.0.set(n.saturating_sub(1));
            Ok(n)
        }
    }
    #[tokio::test]
    async fn startup_clock_regression_during_os_probe_does_not_write_journals() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let cfg = startup_config(&p, &anchor, &path);
        assert!(matches!(
            cfg.provision(&RegressingClock(std::cell::Cell::new(10)), true, || Ok(
                Store::default()
            ))
            .await,
            Err(c::startup::Error::Host(c::host::Error::Clock))
        ));
        let ar: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        let vr: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_registry")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!((ar, vr), (0, 0));
    }

    #[tokio::test]
    async fn anchored_journals_reopen_and_reject_modified_snapshot() {
        use c::{anchor::Kind, journal as authority};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let aj = || {
            authority::SqliteAuthorityJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(&anchor, Kind::Authority),
            )
            .unwrap()
        };
        let vj = || {
            j::SqliteJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(&anchor, Kind::Vault),
            )
            .unwrap()
        };
        let mut b = authority::DurableBroker::initialize(aj(), [10; 32], 0)
            .await
            .unwrap();
        let mut vault = j::DurableVault::initialize(store.clone(), vj(), 0)
            .await
            .unwrap();
        assert!(b.anchored() && vault.anchored());
        let a = access();
        vault.create(1, slot(&a), secret(), true).await.unwrap();
        b.revoke_node(2, a.node.id).await.unwrap();
        let ar = b.revision();
        let vr = vault.revision();
        drop(b);
        drop(vault);
        let b = authority::DurableBroker::open(aj(), ar, [12; 32], 3)
            .await
            .unwrap();
        let vault = j::DurableVault::open(store.clone(), vj(), vr, 3)
            .await
            .unwrap();
        assert!(vault.is_current(&a.credential, 3));
        let ar = b.revision();
        drop(b);
        drop(vault);
        // Deliberately change bytes and revision through the candidate SQL.
        sqlx::query("UPDATE credential_authority SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        assert!(matches!(
            authority::DurableBroker::open(aj(), ar + 1, [13; 32], 4).await,
            Err(authority::JournalError::Anchor)
        ));
        sqlx::query("UPDATE credential_registry SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        assert!(matches!(
            j::DurableVault::open(store, vj(), vr + 1, 4).await,
            Err(j::Error::Anchor)
        ));
    }

    #[derive(Clone, Default)]
    struct UnverifiedAnchor {
        inner: AnchorFixture,
        mode: std::sync::Arc<std::sync::atomic::AtomicU8>,
    }
    impl c::anchor::Store for UnverifiedAnchor {
        fn read(&self, key: &c::anchor::Key) -> Result<Option<c::anchor::Stamp>, c::anchor::Error> {
            use std::sync::atomic::Ordering;
            if self.mode.load(Ordering::SeqCst) == 3 {
                return Err(c::anchor::Error::Unavailable);
            }
            c::anchor::Store::read(&self.inner, key)
        }

        fn compare_exchange(
            &self,
            key: &c::anchor::Key,
            expected: Option<c::anchor::Stamp>,
            mut next: c::anchor::Stamp,
        ) -> Result<(), c::anchor::Error> {
            use std::sync::atomic::Ordering;
            match self.mode.load(Ordering::SeqCst) {
                1 => Ok(()), // acknowledged but lost
                2 => {
                    next.digest[0] ^= 1;
                    c::anchor::Store::compare_exchange(&self.inner, key, expected, next)
                }
                4 => {
                    c::anchor::Store::compare_exchange(&self.inner, key, expected, next)?;
                    self.mode.store(3, Ordering::SeqCst);
                    Ok(())
                }
                _ => c::anchor::Store::compare_exchange(&self.inner, key, expected, next),
            }
        }
    }

    #[tokio::test]
    async fn anchor_ack_without_verified_stamp_never_commits_registry_or_effect() {
        use std::sync::atomic::Ordering;
        for mode in [1, 2, 4] {
            let p = pool().await;
            let anchor = UnverifiedAnchor::default();
            let store = Store::default();
            let vj = || {
                j::SqliteJournal::anchored(
                    p.clone(),
                    scope("chat").owner,
                    c::anchor::Binding::new(
                        c::anchor::Key::new([90; 32], scope("chat").owner, c::anchor::Kind::Vault)
                            .unwrap(),
                        Box::new(anchor.clone()),
                    ),
                )
                .unwrap()
            };
            let mut vault = j::DurableVault::initialize(store.clone(), vj(), 0)
                .await
                .unwrap();
            anchor.mode.store(mode, Ordering::SeqCst);
            let a = access();
            assert!(vault.create(1, slot(&a), secret(), true).await.is_err());
            assert!(store.0.borrow().is_empty());
            assert!(!vault.is_current(&a.credential, 1));
            let rev: i64 = sqlx::query_scalar("SELECT revision FROM credential_registry")
                .fetch_one(&p)
                .await
                .unwrap();
            assert_eq!(rev, 0);
        }
    }

    #[tokio::test]
    async fn anchor_provision_ack_without_stamp_never_creates_authority() {
        use std::sync::atomic::Ordering;
        for mode in [1, 2, 4] {
            let p = pool().await;
            let anchor = UnverifiedAnchor::default();
            anchor.mode.store(mode, Ordering::SeqCst);
            let journal = c::journal::SqliteAuthorityJournal::anchored(
                p.clone(),
                scope("chat").owner,
                c::anchor::Binding::new(
                    c::anchor::Key::new([90; 32], scope("chat").owner, c::anchor::Kind::Authority)
                        .unwrap(),
                    Box::new(anchor),
                ),
            )
            .unwrap();
            assert!(
                c::journal::DurableBroker::initialize(journal, [10; 32], 0)
                    .await
                    .is_err()
            );
            let rows: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM credential_authority")
                .fetch_one(&p)
                .await
                .unwrap();
            assert_eq!(rows, 0);
        }
    }

    /// Real Windows credential store, synthetic metadata and in-memory anchor.
    /// Run only in a disposable Windows logon with no other vault writer.
    /// Never uses a personal account or a real provider token.
    #[cfg(all(windows, feature = "windows-credential-store"))]
    #[tokio::test]
    #[ignore = "requires disposable Windows logon and exclusive writer"]
    async fn windows_vault_startup_reopen_and_verified_delete() {
        use c::startup::{Lease, Started};
        use v::windows_store::WindowsStore;

        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let mut s = slot(&access());
        getrandom::fill(&mut s.locator).unwrap();
        assert_ne!(s.locator, [0; 32]);
        let target = format!(
            "RustOllama.v1.{}",
            s.locator
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
        );
        let Started::Suspended(mut service) = startup_config(&p, &anchor, &path)
            .provision_windows(&HostClock(1), true)
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        service.set_available(2, true, true).await.unwrap();
        service.create(3, s.clone(), secret(), true).await.unwrap();
        drop(service);

        // Independent OS observation under the same cooperative lease.
        {
            let _lease = Lease::acquire(&path).unwrap();
            let mut backend = WindowsStore::open().unwrap();
            let mut bytes = backend.read(&target).unwrap();
            let matched = bytes == b"fixture-only-secret";
            bytes.fill(0);
            std::hint::black_box(&mut bytes);
            assert!(matched);
        }

        let Started::Suspended(mut service) = startup_config(&p, &anchor, &path)
            .reopen_windows(&HostClock(4))
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        assert!(!service.available());
        service.set_available(5, true, true).await.unwrap();
        assert_eq!(
            service
                .select_credential(5, &s.account, v::Purpose::Git)
                .await
                .unwrap()
                .id,
            s.locator
        );
        service.revoke_account(6, &s.account).await.unwrap();
        let plan = service.plan_account_cleanup(6, &s.account).await.unwrap();
        assert_eq!(service.cleanup_account(6, plan, true).await.unwrap(), 1);
        drop(service);
        let _lease = Lease::acquire(&path).unwrap();
        let mut backend = WindowsStore::open().unwrap();
        assert!(matches!(
            backend.read(&target),
            Err(v::BackendError::NotFound)
        ));
    }

    /// Actual OS custody through the supervised connector and scheduled
    /// expiry. The consumer is synthetic: no provider account or HTTP call.
    #[cfg(all(windows, feature = "windows-credential-store"))]
    #[tokio::test]
    #[ignore = "requires disposable Windows logon and exclusive writer"]
    async fn windows_authorized_consumer_rotation_and_scheduled_expiry() {
        use c::host::{ConnectorRun, Schedule, maintain};
        use c::startup::{Lease, Started};
        use v::{lifecycle::Rotation, windows_store::WindowsStore};

        let p = pool().await;
        let anchor = AnchorFixture::default();
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("credential.lease");
        std::fs::File::create(&path).unwrap();
        let (mut a, req) = connector_access();
        getrandom::fill(&mut a.credential.id).unwrap();
        a.job.deadline_ms = 20_000;
        a.limits.effect_ms = 10_000;
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        s.expires_ms = 10_000;
        let mut l = live(&a);
        l.valid_until_ms = 20_000;
        let Started::Suspended(mut service) = startup_config(&p, &anchor, &path)
            .provision_windows(&HostClock(1), true)
            .await
            .unwrap()
        else {
            panic!("unexpected recovery");
        };
        service.set_available(2, true, true).await.unwrap();
        service.create(3, s.clone(), secret(), true).await.unwrap();
        let shared = service.shared();
        let grant = {
            let mut h = shared.lock().await;
            let review = h.review(4, a.clone(), &l, ev("review"), 20).await.unwrap();
            h.issue(4, review, &l, [11; 32], true, false).await.unwrap()
        };
        let mut observation = connector_host(&a, &req);
        observation.valid_until_ms = 20_000;
        let mut run = ConnectorRun::start(
            shared.clone(),
            &HostClock(5),
            grant,
            a.node,
            &l,
            &req,
            &observation,
            managed(0, None),
        )
        .await
        .unwrap();
        run.collect().await.unwrap();
        let receipt = run.finish(&HostClock(6), &l, ev("done")).await.unwrap();
        let mut next = s.clone();
        getrandom::fill(&mut next.locator).unwrap();
        next.generation += 1;
        next.expires_ms = 15_000;
        {
            let mut h = shared.lock().await;
            assert_eq!(
                h.publish(7, receipt, a.node, &l).await.unwrap(),
                br#"{"version":1,"action":"connector_read","status":"completed"}"#
            );
            h.rotate(8, &s, next.clone(), secret(), Rotation::Renew, true)
                .await
                .unwrap();
            assert_eq!(
                h.select_credential(9, &s.account, v::Purpose::Connector)
                    .await
                    .unwrap()
                    .id,
                next.locator
            );
            assert!(h.review(9, a.clone(), &l, ev("old"), 20).await.is_err());
        }
        // Exercise the maintenance loop, not a direct manual tick. The
        // host advances its logical clock to the credential expiry.
        let (tx, rx) = tokio::sync::watch::channel(false);
        let mut stopper = StopFixture::default();
        let (result, ()) = tokio::join!(
            maintain(
                shared.clone(),
                &HostClock(15_000),
                &mut stopper,
                Schedule::new(100, 0).unwrap(),
                rx,
            ),
            async {
                tokio::time::timeout(std::time::Duration::from_secs(3), async {
                    loop {
                        {
                            let mut h = shared.lock().await;
                            let inv = h.account_inventory(15_000, &s.account, 0).await.unwrap();
                            if inv.slots.iter().any(|status| {
                                status.slot.locator == next.locator
                                    && matches!(
                                        status.health,
                                        v::lifecycle::Health::Expired
                                            | v::lifecycle::Health::Revoked
                                    )
                            }) {
                                break;
                            }
                        }
                        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
                    }
                })
                .await
                .unwrap();
                tx.send(true).unwrap();
            }
        );
        result.unwrap();
        {
            let mut h = shared.lock().await;
            assert!(!h.available());
            assert!(
                h.select_credential(15_001, &s.account, v::Purpose::Connector)
                    .await
                    .is_err()
            );
            h.revoke_account(15_001, &s.account).await.unwrap();
            let plan = h.plan_account_cleanup(15_001, &s.account).await.unwrap();
            assert_eq!(h.cleanup_account(15_001, plan, true).await.unwrap(), 1);
        }
        drop(shared);
        let _lease = Lease::acquire(&path).unwrap();
        let mut backend = WindowsStore::open().unwrap();
        for locator in [s.locator, next.locator] {
            let target = format!(
                "RustOllama.v1.{}",
                locator
                    .iter()
                    .map(|b| format!("{b:02x}"))
                    .collect::<String>()
            );
            assert!(matches!(
                backend.read(&target),
                Err(v::BackendError::NotFound)
            ));
        }
    }

    #[tokio::test]
    async fn anchor_ahead_after_sql_failure_blocks_reopen_and_effects() {
        use c::anchor::Kind;
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let vj = || {
            j::SqliteJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(&anchor, Kind::Vault),
            )
            .unwrap()
        };
        let mut vault = j::DurableVault::initialize(store.clone(), vj(), 0)
            .await
            .unwrap();
        sqlx::raw_sql("CREATE TRIGGER reject_update BEFORE UPDATE ON credential_registry BEGIN SELECT RAISE(ABORT,'fixture'); END;").execute(&p).await.unwrap();
        let a = access();
        assert!(vault.create(1, slot(&a), secret(), true).await.is_err());
        assert!(store.0.borrow().is_empty());
        assert!(!vault.is_current(&a.credential, 1));
        drop(vault);
        assert!(matches!(
            j::DurableVault::open(store, vj(), 0, 2).await,
            Err(j::Error::Anchor)
        ));
    }

    #[tokio::test]
    async fn anchor_kind_owner_and_existing_provision_fail_closed() {
        use c::{
            anchor::{Binding, Key, Kind},
            journal as authority,
        };
        let p = pool().await;
        let anchor = AnchorFixture::default();
        assert!(
            j::SqliteJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(&anchor, Kind::Authority)
            )
            .is_err()
        );
        let wrong = Binding::new(
            Key::new([90; 32], OwnerId::parse("different").unwrap(), Kind::Vault).unwrap(),
            Box::new(anchor.clone()),
        );
        assert!(j::SqliteJournal::anchored(p.clone(), scope("chat").owner, wrong).is_err());
        let _b = self::authority(&p).await;
        let aj = authority::SqliteAuthorityJournal::anchored(
            p.clone(),
            scope("chat").owner,
            binding(&anchor, Kind::Authority),
        )
        .unwrap();
        assert!(
            authority::DurableBroker::initialize(aj, [12; 32], 0)
                .await
                .is_err()
        );
        assert!(anchor.0.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn suspended_authority_stays_off_after_restart() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = authority(&p).await;
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        b.set_available(3, false, false).await.unwrap();
        assert_eq!(b.phase(&g), Some(c::Phase::Revoked));
        assert!(!b.available());
        let rev = b.revision();
        drop(b);
        let mut b = c::journal::DurableBroker::open(
            c::journal::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            rev,
            [12; 32],
            4,
        )
        .await
        .unwrap();
        assert!(!b.available());
        assert!(b.review(4, a.clone(), &l, ev("off"), 20).is_err());
        assert!(b.set_available(4, true, false).await.is_err());
        b.set_available(4, true, true).await.unwrap();
        assert!(b.review(4, a, &l, ev("on"), 20).is_ok());
    }
    #[tokio::test]
    async fn maintenance_batches_expirations_and_preserves_future_credentials() {
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let mut first = slot(&a);
        first.expires_ms = 5;
        let mut second = first.clone();
        second.locator = [44; 32];
        second.account = account("other");
        second.expires_ms = 6;
        let mut future = first.clone();
        future.locator = [45; 32];
        future.account = account("third");
        future.expires_ms = 20;
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        for s in [&first, &second, &future] {
            vault.create(1, s.clone(), secret(), true).await.unwrap();
        }
        let mut b = authority(&p).await;
        let before = b.revision();
        let vr = vault.revision();
        let report = b.maintenance_tick(&mut vault, 6, 2).await.unwrap();
        assert_eq!(report.expired_count, 2);
        assert!(!report.deferred);
        assert_eq!(report.next_deadline_ms, Some(20));
        assert_eq!(b.revision(), before + 1);
        assert_eq!(vault.revision(), vr + 1);
        assert_eq!(vault.state(&first), Some(v::State::Revoked));
        assert_eq!(vault.state(&second), Some(v::State::Revoked));
        assert_eq!(vault.state(&future), Some(v::State::Active));
        assert_eq!(store.0.borrow().len(), 3);
        assert_eq!(
            b.maintenance_tick(&mut vault, 7, 2)
                .await
                .unwrap()
                .expired_count,
            0
        );
        assert!(b.maintenance_tick(&mut vault, 5, 2).await.is_err());
    }
    #[tokio::test]
    async fn maintenance_defers_metadata_and_reports_stop_until_reconciled() {
        let p = pool().await;
        let store = Store::default();
        let a = access();
        let l = live(&a);
        let mut s = slot(&a);
        s.expires_ms = 4;
        let mut vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        vault.create(1, s.clone(), secret(), true).await.unwrap();
        let mut b = authority(&p).await;
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = b.redeem(3, g, a.node, &l).await.unwrap();
        let report = b.maintenance_tick(&mut vault, 4, 0).await.unwrap();
        assert!(report.deferred);
        assert_eq!(report.stop_required, vec![g]);
        assert_eq!(vault.state(&s), Some(v::State::Active));
        assert_eq!(
            b.maintenance_tick(&mut vault, 5, 0)
                .await
                .unwrap()
                .stop_required,
            vec![g]
        );
        assert!(b.set_available(5, true, true).await.is_err());
        b.reconcile_live(6, &g, ev("stopped"), true, true, true)
            .await
            .unwrap();
        b.release(&g).await.unwrap();
        let report = b.maintenance_tick(&mut vault, 6, 0).await.unwrap();
        assert!(!report.deferred);
        assert!(report.stop_required.is_empty());
        assert_eq!(vault.state(&s), Some(v::State::Revoked));
    }

    async fn anchored_service(
        p: &sqlx::SqlitePool,
        anchor: &AnchorFixture,
        store: Store,
    ) -> c::host::Service<Store> {
        use c::{anchor::Kind, journal as authority};
        let b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(anchor, Kind::Authority),
            )
            .unwrap(),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let v = j::DurableVault::initialize(
            store,
            j::SqliteJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(anchor, Kind::Vault),
            )
            .unwrap(),
            0,
        )
        .await
        .unwrap();
        c::host::Service::new(b, v).unwrap()
    }
    #[tokio::test]
    async fn host_denies_unanchored_or_mismatched_installations() {
        use c::{
            anchor::{Binding, Key, Kind},
            host, journal as authority,
        };
        let p = pool().await;
        let store = Store::default();
        let b = self::authority(&p).await;
        let vault = j::DurableVault::initialize(store.clone(), journal(&p), 0)
            .await
            .unwrap();
        assert!(matches!(
            host::Service::new(b, vault),
            Err(host::Error::Unanchored)
        ));
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let b = authority::DurableBroker::initialize(
            authority::SqliteAuthorityJournal::anchored(
                p.clone(),
                scope("chat").owner,
                binding(&anchor, Kind::Authority),
            )
            .unwrap(),
            [10; 32],
            0,
        )
        .await
        .unwrap();
        let different = Binding::new(
            Key::new([91; 32], scope("chat").owner, Kind::Vault).unwrap(),
            Box::new(anchor.clone()),
        );
        let vault = j::DurableVault::initialize(
            store,
            j::SqliteJournal::anchored(p.clone(), scope("chat").owner, different).unwrap(),
            0,
        )
        .await
        .unwrap();
        assert!(host::Service::new(b, vault).is_err());
    }
    #[tokio::test]
    async fn host_requires_current_slot_and_rejects_revoked_new_slot() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        assert!(h.review(1, a.clone(), &l, ev("missing"), 20).await.is_err());
        h.create(1, s.clone(), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        h.revoke_account(3, &a.credential.account).await.unwrap();
        assert!(h.redeem(3, g, a.node, &l).await.is_err());
        let next = replacement(&s);
        assert!(h.create(3, next, secret(), true).await.is_err());
        assert_eq!(store.0.borrow().len(), 1);
    }
    #[tokio::test]
    async fn account_inventory_selects_exact_purpose_and_projects_revocation() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        let a = access();
        let git = slot(&a);
        let mut connector = git.clone();
        connector.locator = [82; 32];
        connector.purpose = v::Purpose::Connector;
        let mut other = git.clone();
        other.locator = [83; 32];
        other.account = account("other");
        h.create(1, git.clone(), secret(), true).await.unwrap();
        h.create(1, connector.clone(), secret(), true)
            .await
            .unwrap();
        h.create(1, other.clone(), secret(), true).await.unwrap();
        let inv = h.account_inventory(2, &git.account, 0).await.unwrap();
        assert_eq!(inv.slots.len(), 2);
        assert!(!inv.revoked);
        assert_eq!(
            h.select_credential(2, &git.account, v::Purpose::Git)
                .await
                .unwrap(),
            a.credential
        );
        let selected = h
            .select_credential(2, &git.account, v::Purpose::Connector)
            .await
            .unwrap();
        assert_eq!(selected.id, connector.locator);
        assert_eq!(selected.service, c::Service::Connector);
        assert!(
            h.select_credential(2, &git.account, v::Purpose::NativeProvider)
                .await
                .is_err()
        );
        assert!(
            h.select_credential(100, &git.account, v::Purpose::Git)
                .await
                .is_err()
        );
        // Inspection does not mutate or advance the durable clocks.
        h.revoke_account(3, &git.account).await.unwrap();
        let inv = h.account_inventory(3, &git.account, 0).await.unwrap();
        assert!(inv.revoked);
        assert!(
            inv.slots
                .iter()
                .all(|s| s.health == v::lifecycle::Health::Revoked)
        );
        assert!(
            h.select_credential(3, &git.account, v::Purpose::Git)
                .await
                .is_err()
        );
        assert_eq!(
            h.select_credential(3, &other.account, v::Purpose::Git)
                .await
                .unwrap()
                .id,
            other.locator
        );
        assert_eq!(store.0.borrow().len(), 3);
    }

    #[tokio::test]
    async fn account_cleanup_requires_revocation_review_and_exact_revision() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        let git = slot(&access());
        let mut connector = git.clone();
        connector.locator = [82; 32];
        connector.purpose = v::Purpose::Connector;
        let mut other = git.clone();
        other.locator = [83; 32];
        other.account = account("other");
        h.create(1, git.clone(), secret(), true).await.unwrap();
        h.create(1, connector, secret(), true).await.unwrap();
        assert!(h.plan_account_cleanup(1, &git.account).await.is_err());
        h.revoke_account(2, &git.account).await.unwrap();
        let plan = h.plan_account_cleanup(2, &git.account).await.unwrap();
        assert_eq!(plan.slots().len(), 2);
        assert!(h.cleanup_account(2, plan, false).await.is_err());
        let stale = h.plan_account_cleanup(2, &git.account).await.unwrap();
        h.create(3, other.clone(), secret(), true).await.unwrap();
        assert!(matches!(
            h.cleanup_account(3, stale, true).await,
            Err(c::host::Error::Authority(c::journal::JournalError::Stale))
        ));
        assert_eq!(store.0.borrow().len(), 3);
        let plan = h.plan_account_cleanup(3, &git.account).await.unwrap();
        assert_eq!(h.cleanup_account(3, plan, true).await.unwrap(), 2);
        let inv = h.account_inventory(3, &git.account, 0).await.unwrap();
        assert!(inv.revoked);
        assert!(
            inv.slots
                .iter()
                .all(|s| s.health == v::lifecycle::Health::Deleted)
        );
        assert_eq!(store.0.borrow().len(), 1);
        assert!(
            h.select_credential(3, &other.account, v::Purpose::Git)
                .await
                .is_ok()
        );
        let empty = h.plan_account_cleanup(3, &git.account).await.unwrap();
        assert_eq!(h.cleanup_account(3, empty, true).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn account_management_rejects_foreign_owner_and_unresolved_dispatch() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        let a = access();
        let l = live(&a);
        let s = slot(&a);
        let mut foreign = s.account.clone();
        foreign.owner = OwnerId::parse("different").unwrap();
        let rev = h.revisions();
        assert!(h.account_inventory(1, &foreign, 0).await.is_err());
        assert!(h.revoke_account(1, &foreign).await.is_err());
        assert_eq!(h.revisions(), rev);
        h.create(1, s.clone(), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = h.redeem(3, g, a.node, &l).await.unwrap();
        h.revoke_account(4, &s.account).await.unwrap();
        assert!(h.dispatch_held());
        assert!(h.plan_account_cleanup(4, &s.account).await.is_err());
        assert_eq!(store.0.borrow().len(), 1);
        h.reconcile(5, &g, ev("cleaned"), true, true, true)
            .await
            .unwrap();
        let plan = h.plan_account_cleanup(5, &s.account).await.unwrap();
        assert_eq!(h.cleanup_account(5, plan, true).await.unwrap(), 1);
        assert!(store.0.borrow().is_empty());
    }

    #[tokio::test]
    async fn account_inventory_refuses_tampered_anchor() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store).await;
        let s = slot(&access());
        h.create(1, s.clone(), secret(), true).await.unwrap();
        sqlx::query("UPDATE credential_registry SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        assert!(h.account_inventory(2, &s.account, 0).await.is_err());
        assert!(!h.available());
    }

    #[tokio::test]
    async fn host_checks_both_anchors_before_effects() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        let a = access();
        let s = slot(&a);
        sqlx::query("UPDATE credential_registry SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        assert!(h.create(1, s, secret(), true).await.is_err());
        assert!(!h.available());
        assert!(store.0.borrow().is_empty());
    }
    struct HostClock(u64);
    impl c::host::Clock for HostClock {
        fn now_ms(&self) -> Result<u64, c::host::Error> {
            Ok(self.0)
        }
    }
    #[derive(Default)]
    struct StopFixture {
        grants: Vec<c::Grant>,
    }
    impl c::host::Stopper for StopFixture {
        fn request_stop(&mut self, grant: &c::Grant) -> Result<(), c::host::Error> {
            self.grants.push(*grant);
            Ok(())
        }
    }
    #[tokio::test]
    async fn host_shutdown_persists_suspension_and_requests_stop_without_reconciliation() {
        use c::host::{Schedule, maintain};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store).await;
        let a = access();
        let l = live(&a);
        h.create(1, slot(&a), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = h.redeem(3, g, a.node, &l).await.unwrap();
        let shared = h.shared();
        let (_tx, rx) = tokio::sync::watch::channel(true);
        let mut stopper = StopFixture::default();
        maintain(
            shared.clone(),
            &HostClock(4),
            &mut stopper,
            Schedule::new(100, 0).unwrap(),
            rx,
        )
        .await
        .unwrap();
        assert_eq!(stopper.grants, vec![g]);
        let h = shared.lock().await;
        assert!(!h.available());
        assert!(h.dispatch_held());
        let raw: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&raw).unwrap()["available"],
            false
        );
    }
    #[tokio::test]
    async fn host_storage_failure_stops_active_effect_without_clearing_hold() {
        use c::host::{Schedule, maintain};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let mut h = anchored_service(&p, &anchor, store).await;
        let a = access();
        let l = live(&a);
        h.create(1, slot(&a), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let _d = h.redeem(3, g, a.node, &l).await.unwrap();
        sqlx::query("UPDATE credential_registry SET revision=revision+1,snapshot=snapshot||' '")
            .execute(&p)
            .await
            .unwrap();
        let shared = h.shared();
        let (_tx, rx) = tokio::sync::watch::channel(false);
        let mut stopper = StopFixture::default();
        assert!(
            maintain(
                shared.clone(),
                &HostClock(4),
                &mut stopper,
                Schedule::new(100, 0).unwrap(),
                rx
            )
            .await
            .is_err()
        );
        assert_eq!(stopper.grants, vec![g]);
        let h = shared.lock().await;
        assert!(!h.available());
        assert!(h.dispatch_held());
    }

    fn authority_journal(
        p: &sqlx::SqlitePool,
        a: &AnchorFixture,
    ) -> c::journal::SqliteAuthorityJournal {
        c::journal::SqliteAuthorityJournal::anchored(
            p.clone(),
            scope("chat").owner,
            binding(a, c::anchor::Kind::Authority),
        )
        .unwrap()
    }
    fn vault_journal(p: &sqlx::SqlitePool, a: &AnchorFixture) -> j::SqliteJournal {
        j::SqliteJournal::anchored(
            p.clone(),
            scope("chat").owner,
            binding(a, c::anchor::Kind::Vault),
        )
        .unwrap()
    }
    fn approval(plan: c::recovery::Plan) -> c::recovery::Approval {
        c::recovery::Approval {
            plan,
            evidence: ev("recovered"),
            confirmed: true,
            effects_stopped: true,
            locator_owned: true,
            zero_additional_cost: true,
        }
    }
    #[tokio::test]
    async fn recovery_correlates_connector_use_and_keeps_service_suspended() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store.clone()).await;
        h.create(1, s.clone(), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut adapter = ConnectorFixture {
            calls: 0,
            outcome: c::Outcome::Completed,
        };
        h.execute_connector(4, &d, &l, &req, &connector_host(&a, &req), &mut adapter)
            .await
            .unwrap();
        let (ar, vr) = h.revisions();
        drop(h);
        let b = c::journal::DurableBroker::open(authority_journal(&p, &anchor), ar, [12; 32], 5)
            .await
            .unwrap();
        let vault = j::DurableVault::open(store.clone(), vault_journal(&p, &anchor), vr, 5)
            .await
            .unwrap();
        let recovery = c::recovery::Session::new(b, vault).unwrap();
        let plan = recovery.plan().await.unwrap();
        assert_eq!(plan.effect.as_ref().unwrap().locator, s.locator);
        assert_eq!(plan.intent.as_ref().unwrap().kind, j::IntentKind::Use);
        let mut h = recovery.reconcile(5, approval(plan)).await.unwrap();
        assert!(!h.available());
        assert!(!h.dispatch_held());
        assert_eq!(store.0.borrow().len(), 1);
        assert_eq!(
            h.inspect(5, 0).unwrap()[0].health,
            v::lifecycle::Health::Revoked
        );
        h.set_available(6, true, true).await.unwrap();
        assert!(h.review(6, a, &l, ev("new"), 20).await.is_err());
    }
    #[tokio::test]
    async fn recovery_rejects_stale_plan_and_missing_cleanup_or_cost() {
        for case in 0..3 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let store = Store::default();
            let (a, _) = connector_access();
            let l = live(&a);
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            let mut h = anchored_service(&p, &anchor, store.clone()).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let _d = h.redeem(3, g, a.node, &l).await.unwrap();
            let (ar, vr) = h.revisions();
            drop(h);
            let b =
                c::journal::DurableBroker::open(authority_journal(&p, &anchor), ar, [12; 32], 4)
                    .await
                    .unwrap();
            let vault = j::DurableVault::open(store.clone(), vault_journal(&p, &anchor), vr, 4)
                .await
                .unwrap();
            let recovery = c::recovery::Session::new(b, vault).unwrap();
            let mut a = approval(recovery.plan().await.unwrap());
            match case {
                0 => a.plan.authority_revision += 1,
                1 => a.effects_stopped = false,
                _ => a.zero_additional_cost = false,
            }
            assert!(recovery.reconcile(4, a).await.is_err());
            assert_eq!(store.0.borrow().len(), 1);
        }
    }
    #[tokio::test]
    async fn standalone_interrupted_create_is_quarantined_without_replaying() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let fail = Rc::new(std::cell::Cell::new(true));
        let backend = || FailReplacement {
            store: store.clone(),
            fail: fail.clone(),
        };
        let b = c::journal::DurableBroker::initialize(authority_journal(&p, &anchor), [10; 32], 0)
            .await
            .unwrap();
        let mut vault = j::DurableVault::initialize(backend(), vault_journal(&p, &anchor), 0)
            .await
            .unwrap();
        let a = access();
        let s = slot(&a);
        assert!(vault.create(1, s.clone(), secret(), true).await.is_err());
        let vr = vault.revision();
        drop(vault);
        let vault = j::DurableVault::open(backend(), vault_journal(&p, &anchor), vr, 2)
            .await
            .unwrap();
        let recovery = c::recovery::Session::new(b, vault).unwrap();
        let plan = recovery.plan().await.unwrap();
        assert_eq!(plan.intent.as_ref().unwrap().kind, j::IntentKind::Create);
        let mut h = recovery.reconcile(2, approval(plan)).await.unwrap();
        assert!(!h.available());
        assert_eq!(
            h.inspect(2, 0).unwrap()[0].health,
            v::lifecycle::Health::Revoked
        );
        h.set_available(3, true, true).await.unwrap();
        assert!(
            h.review(3, a.clone(), &live(&a), ev("new"), 20)
                .await
                .is_err()
        );
        h.remove(3, &s, true).await.unwrap();
        assert!(store.0.borrow().is_empty());
    }
    #[tokio::test]
    async fn host_does_not_finish_git_without_adapter_or_after_slot_expiry() {
        for expiry in [false, true] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let store = Store::default();
            let mut h = anchored_service(&p, &anchor, store).await;
            let a = access();
            let l = live(&a);
            let mut s = slot(&a);
            if expiry {
                s.expires_ms = 4;
            }
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let result = c::remote_result::Completion {
                outcome: c::Outcome::Completed,
                tokens: None,
                zero_additional_cost: true,
                effects_resolved: true,
            };
            assert!(h.complete(4, d, ev("done"), result, &l).await.is_err());
            assert!(h.dispatch_held());
        }
    }
    #[tokio::test]
    async fn host_connector_completion_denies_expired_slot_even_with_live_claim() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        s.expires_ms = 5;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut adapter = ConnectorFixture {
            calls: 0,
            outcome: c::Outcome::Completed,
        };
        h.execute_connector(4, &d, &l, &req, &connector_host(&a, &req), &mut adapter)
            .await
            .unwrap();
        let result = c::remote_result::Completion {
            outcome: c::Outcome::Completed,
            tokens: None,
            zero_additional_cost: true,
            effects_resolved: true,
        };
        assert!(h.complete(5, d, ev("done"), result, &l).await.is_err());
        assert!(h.dispatch_held());
    }

    struct ConnectorLaunch {
        calls: usize,
        handle: c::Hash,
        fail: bool,
        control: Option<c::supervised::Control>,
    }
    impl c::supervised::ConnectorSupervisor for ConnectorLaunch {
        fn launch(
            &mut self,
            _: &c::Grant,
            p: &c::connector_adapter::Prepared,
            secret: &[u8],
            control: c::supervised::Control,
        ) -> Result<c::Hash, c::supervised::LaunchError> {
            self.control = Some(control);
            self.calls += 1;
            assert_eq!(p.account().provider.as_str(), "vercel");
            assert_eq!(secret, b"fixture-only-secret");
            if self.fail {
                Err(c::supervised::LaunchError::Uncertain)
            } else {
                Ok(self.handle)
            }
        }
    }
    struct ManagedCollector {
        launch: ConnectorLaunch,
        mode: u8,
        ready: Option<tokio::sync::oneshot::Receiver<()>>,
        signal: Option<c::host::StopSignal>,
        stop_sender: Option<tokio::sync::watch::Sender<bool>>,
        stopped: tokio::sync::watch::Receiver<bool>,
    }
    impl c::supervised::ConnectorSupervisor for ManagedCollector {
        fn launch(
            &mut self,
            g: &c::Grant,
            p: &c::connector_adapter::Prepared,
            secret: &[u8],
            control: c::supervised::Control,
        ) -> Result<c::Hash, c::supervised::LaunchError> {
            let handle = c::supervised::ConnectorSupervisor::launch(
                &mut self.launch,
                g,
                p,
                secret,
                control,
            )?;
            let (tx, rx) = match self.stop_sender.take() {
                Some(tx) => {
                    let rx = tx.subscribe();
                    (tx, rx)
                }
                None => tokio::sync::watch::channel(false),
            };
            self.stopped = rx;
            self.signal = Some(
                c::host::StopSignal::new(*g, handle, tx)
                    .map_err(|_| c::supervised::LaunchError::Unavailable)?,
            );
            Ok(handle)
        }
    }
    impl c::host::ConnectorCollector for ManagedCollector {
        fn stop_signal(&self) -> Option<c::host::StopSignal> {
            self.signal.clone()
        }

        fn collect_terminal(
            &mut self,
            grant: c::Grant,
            handle: c::Hash,
        ) -> impl std::future::Future<Output = Result<c::supervised::Observation, c::host::Error>> + '_
        {
            async move {
                if let Some(wait) = &mut self.ready {
                    (&mut *wait).await.map_err(|_| c::host::Error::Recovery)?;
                }
                self.ready = None;
                if self.mode == 1 {
                    return Err(c::host::Error::Recovery);
                }
                let stopped = *self.stopped.borrow()
                    || self
                        .launch
                        .control
                        .as_ref()
                        .is_some_and(|control| control.stop_requested());
                Ok(c::supervised::Observation {
                    grant,
                    handle: if self.mode == 2 { [74; 32] } else { handle },
                    terminal: c::supervised::Terminal::Connector {
                        outcome: if stopped {
                            c::Outcome::Ambiguous
                        } else {
                            c::Outcome::Completed
                        },
                        effects_resolved: !stopped,
                        zero_additional_cost: !stopped,
                    },
                })
            }
        }
    }
    fn managed(mode: u8, ready: Option<tokio::sync::oneshot::Receiver<()>>) -> ManagedCollector {
        ManagedCollector {
            launch: ConnectorLaunch {
                calls: 0,
                handle: [73; 32],
                fail: false,
                control: None,
            },
            mode,
            ready,
            signal: None,
            stop_sender: None,
            stopped: tokio::sync::watch::channel(false).1,
        }
    }
    #[tokio::test]
    async fn registered_connector_scheduler_routes_stop_and_retains_hold() {
        use c::host::{ConnectorRun, Schedule, Stopper, maintain_registered};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let registry = shared.lock().await.stop_registry();
        let mut run = ConnectorRun::start_registered(
            shared.clone(),
            &HostClock(3),
            g,
            a.node,
            &l,
            &req,
            &connector_host(&a, &req),
            managed(0, Some(rx)),
            registry.clone(),
        )
        .await
        .unwrap();
        let mut stopper = registry.clone();
        let mut wrong = g;
        wrong.id += 1;
        assert!(stopper.request_stop(&wrong).is_err());
        let (_shutdown, shutdown) = tokio::sync::watch::channel(true);
        let (collected, ()) = tokio::join!(run.collect(), async {
            maintain_registered(
                shared.clone(),
                &HostClock(4),
                Schedule::new(100, 0).unwrap(),
                shutdown,
            )
            .await
            .unwrap();
            tx.send(()).unwrap();
        });
        collected.unwrap();
        assert!(run.finish(&HostClock(5), &l, ev("done")).await.is_err());
        let mut h = shared.lock().await;
        assert!(h.dispatch_held());
        assert!(
            registry
                .clear_reconciled(&mut h, &g, [73; 32])
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn registered_connector_releases_signal_after_durable_completion() {
        use c::host::{ConnectorRun, StopRegistry, Stopper};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let registry = shared.lock().await.stop_registry();
        // An unrelated registry must fail before consuming the grant.
        assert!(
            ConnectorRun::start_registered(
                shared.clone(),
                &HostClock(3),
                g,
                a.node,
                &l,
                &req,
                &connector_host(&a, &req),
                managed(0, None),
                StopRegistry::default(),
            )
            .await
            .is_err()
        );
        assert!(!shared.lock().await.dispatch_held());
        let mut run = ConnectorRun::start_registered(
            shared.clone(),
            &HostClock(3),
            g,
            a.node,
            &l,
            &req,
            &connector_host(&a, &req),
            managed(0, None),
            registry.clone(),
        )
        .await
        .unwrap();
        let (tx, _rx) = tokio::sync::watch::channel(false);
        let duplicate = c::host::StopSignal::new(g, [73; 32], tx).unwrap();
        assert!(registry.register(&g, [73; 32], duplicate).is_err());
        run.collect().await.unwrap();
        let _receipt = run.finish(&HostClock(5), &l, ev("done")).await.unwrap();
        assert!(!shared.lock().await.dispatch_held());
        assert!(registry.clone().request_stop(&g).is_err());
    }

    #[tokio::test]
    async fn registered_connector_stops_on_drop_failure_and_invalid_terminal() {
        use c::host::{ConnectorRun, Stopper};
        for mode in [0, 1, 2, 3] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let (mut a, req) = connector_access();
            a.job.deadline_ms = 20_000;
            a.limits.effect_ms = 10_000;
            let mut l = live(&a);
            l.valid_until_ms = 20_000;
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            s.expires_ms = 20_000;
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let shared = h.shared();
            let registry = shared.lock().await.stop_registry();
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let mut collector = managed(mode, None);
            collector.stop_sender = Some(sender);
            let mut host = connector_host(&a, &req);
            host.valid_until_ms = 20_000;
            let mut run = ConnectorRun::start_registered(
                shared.clone(), &HostClock(3), g, a.node, &l, &req, &host,
                collector, registry.clone(),
            ).await.unwrap();
            assert!(!*receiver.borrow());
            match mode {
                0 => drop(run),
                1 => {
                    assert!(run.collect().await.is_err());
                    // Stop is immediate, even while the session is retained.
                    assert!(*receiver.borrow());
                    assert!(run.collect().await.is_err());
                    drop(run);
                }
                2 => {
                    run.collect().await.unwrap();
                    assert!(run.finish(&HostClock(5), &l, ev("done")).await.is_err());
                }
                _ => {
                    run.collect().await.unwrap();
                    run.finish(&HostClock(5), &l, ev("done")).await.unwrap();
                    assert!(!*receiver.borrow());
                    assert!(!shared.lock().await.dispatch_held());
                    assert!(registry.clone().request_stop(&g).is_err());
                    continue;
                }
            }
            assert!(*receiver.borrow());
            let mut h = shared.lock().await;
            assert!(h.dispatch_held());
            assert!(registry.clear_reconciled(&mut h, &g, [73; 32]).await.is_err());
        }
    }

    #[tokio::test]
    async fn registered_connector_revocations_stop_before_scheduler_tick() {
        use c::host::{ConnectorRun, Stopper};
        for mode in 0..5 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let (mut a, req) = connector_access();
            a.job.deadline_ms = 20_000;
            a.limits.effect_ms = 10_000;
            let mut l = live(&a);
            l.valid_until_ms = 20_000;
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            s.expires_ms = 20_000;
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let shared = h.shared();
            let registry = shared.lock().await.stop_registry();
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let mut collector = managed(0, None);
            collector.stop_sender = Some(sender);
            let mut host = connector_host(&a, &req);
            host.valid_until_ms = 20_000;
            let mut run = ConnectorRun::start_registered(
                shared.clone(), &HostClock(3), g, a.node, &l, &req, &host,
                collector, registry.clone(),
            ).await.unwrap();
            // The collected success must not win over a later stop.
            run.collect().await.unwrap();
            {
                let mut h = shared.lock().await;
                match mode {
                    0 => { h.revoke_account(4, &a.credential.account).await.unwrap(); }
                    1 => { h.revoke_node(4, a.node.id).await.unwrap(); }
                    2 => { h.revoke_job(4, &a.job.id).await.unwrap(); }
                    3 => { h.set_available(4, false, false).await.unwrap(); }
                    _ => { registry.clone().request_stop(&g).unwrap(); }
                }
            }
            assert!(*receiver.borrow());
            assert!(run.finish(&HostClock(5), &l, ev("done")).await.is_err());
            let mut h = shared.lock().await;
            assert!(h.dispatch_held());
            h.reconcile(6, &g, ev("stopped"), true, true, true).await.unwrap();
            assert!(!h.dispatch_held());
            // Even after the durable hold clears, physical registration
            // must be cleared with the exact grant and handle.
            assert!(h.set_available(7, true, true).await.is_err());
            assert!(registry.clear_reconciled(&mut h, &g, [74; 32]).await.is_err());
            registry.clear_reconciled(&mut h, &g, [73; 32]).await.unwrap();
            assert!(registry.clone().request_stop(&g).is_err());
        }
    }

    #[tokio::test]
    async fn abandoned_registered_effect_has_revision_bound_recovery_without_collector() {
        use c::host::{ConnectorRun, Stopper};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let (mut a, req) = connector_access();
        a.job.deadline_ms = 20_000;
        a.limits.effect_ms = 10_000;
        let mut l = live(&a);
        l.valid_until_ms = 20_000;
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        s.expires_ms = 20_000;
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let registry = shared.lock().await.stop_registry();
        let mut host = connector_host(&a, &req);
        host.valid_until_ms = 20_000;
        let run = ConnectorRun::start_registered(
            shared.clone(), &HostClock(3), g, a.node, &l, &req, &host,
            managed(0, None), registry.clone(),
        ).await.unwrap();
        let mut h = shared.lock().await;
        assert!(h.plan_registered_recovery(4).await.is_err());
        let before = h.revisions();
        drop(run);
        let plan = h.plan_registered_recovery(5).await.unwrap();
        assert_eq!(plan.grant(), g);
        assert_eq!(plan.handle(), [73; 32]);
        assert_eq!(plan.revisions(), (before.0 + 1, before.1));
        assert!(h.dispatch_held());
        let repeated = h.plan_registered_recovery(6).await.unwrap();
        assert_eq!(repeated.revisions(), plan.revisions());
        // Missing cleanup evidence must not release either barrier.
        assert!(h.reconcile_registered(7, plan.clone(), ev("cleanup"), true, false, true)
            .await.is_err());
        assert!(h.dispatch_held());
        assert!(registry.clear_reconciled(&mut h, &g, [73; 32]).await.is_err());
        h.set_available(8, false, false).await.unwrap();
        // New durable revision invalidates the previously approved plan.
        assert!(h.reconcile_registered(9, plan, ev("cleanup"), true, true, true)
            .await.is_err());
        let fresh = h.plan_registered_recovery(10).await.unwrap();
        h.reconcile_registered(11, fresh, ev("cleanup"), true, true, true)
            .await.unwrap();
        assert!(!h.dispatch_held());
        assert!(registry.clone().request_stop(&g).is_err());
        assert!(h.plan_registered_recovery(12).await.is_err());
    }

    #[tokio::test]
    async fn explicit_registered_stop_retains_shutdown_barrier_until_exact_recovery() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let (mut a, req) = connector_access();
        a.job.deadline_ms = 20_000;
        a.limits.effect_ms = 10_000;
        let mut l = live(&a);
        l.valid_until_ms = 20_000;
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        s.expires_ms = 20_000;
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let registry = shared.lock().await.stop_registry();
        let (sender, receiver) = tokio::sync::watch::channel(false);
        let mut collector = managed(0, None);
        collector.stop_sender = Some(sender);
        let mut host = connector_host(&a, &req);
        host.valid_until_ms = 20_000;
        let run = c::host::ConnectorRun::start_registered(
            shared.clone(), &HostClock(3), g, a.node, &l, &req, &host,
            collector, registry.clone(),
        ).await.unwrap();
        {
            let mut h = shared.lock().await;
            assert!(h.reconciliation_required());
            assert!(!h.shutdown_ready().await.unwrap());
            assert!(h.request_registered_stop(4, &g, [74; 32]).await.is_err());
            assert!(!*receiver.borrow());
        }
        run.request_stop(&HostClock(5)).await.unwrap();
        assert!(*receiver.borrow());
        drop(run);
        let mut h = shared.lock().await;
        h.set_available(7, false, false).await.unwrap();
        let plan = h.plan_registered_recovery(8).await.unwrap();
        h.reconcile(9, &g, ev("stopped"), true, true, true).await.unwrap();
        assert!(!h.dispatch_held());
        assert!(h.reconciliation_required());
        assert!(!h.shutdown_ready().await.unwrap());
        registry.clear_reconciled(&mut h, &g, plan.handle()).await.unwrap();
        assert!(!h.reconciliation_required());
        assert!(h.shutdown_ready().await.unwrap());
    }

    #[cfg(feature = "connector-https")]
    #[tokio::test]
    async fn concrete_https_target_mismatch_does_not_consume_grant() {
        use c::{connector_https::{Target, HttpsSupervisor}, connector_adapter::ReadAction};
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let registry = shared.lock().await.stop_registry();
        let target = Target::new(a.credential.account.clone(), ReadAction::VercelProject,
            "team_fixture", "prj_fixture").unwrap();
        assert!(!target.matches_live(&l));
        assert!(HttpsSupervisor::start_registered(shared.clone(), &HostClock(3), g, a.node,
            &l, &connector_host(&a, &req), target, registry).await.is_err());
        let h = shared.lock().await;
        assert!(!h.dispatch_held());
        assert!(!h.reconciliation_required());
    }

    #[tokio::test]
    async fn managed_connector_collects_without_lock_and_finishes_exact_receipt() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (mut a, req) = connector_access();
        a.job.deadline_ms = 20_000;
        a.limits.effect_ms = 10_000;
        let mut l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        // Longer logical deadlines keep this fixture independent of
        // the few milliseconds used by real monotonic scheduling.
        s.expires_ms = 20_000;
        l.valid_until_ms = 20_000;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut host = connector_host(&a, &req);
        host.valid_until_ms = 20_000;
        let mut run = c::host::ConnectorRun::start(
            shared.clone(),
            &HostClock(3),
            g,
            a.node,
            &l,
            &req,
            &host,
            managed(0, Some(rx)),
        )
        .await
        .unwrap();
        let (collected, ()) = tokio::join!(run.collect(), async {
            let guard = tokio::time::timeout(std::time::Duration::from_secs(2), shared.lock())
                .await
                .unwrap();
            assert!(guard.dispatch_held());
            drop(guard);
            tx.send(()).unwrap();
        });
        collected.unwrap();
        assert!(run.collect().await.is_err());
        let receipt = run.finish(&HostClock(5), &l, ev("done")).await.unwrap();
        let mut h = shared.lock().await;
        assert!(!h.dispatch_held());
        assert_eq!(
            h.publish(6, receipt, a.node, &l).await.unwrap(),
            br#"{"version":1,"action":"connector_read","status":"completed"}"#
        );
    }

    #[tokio::test]
    async fn managed_connector_cancelled_wait_and_revocation_keep_hold() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let shared = h.shared();
        let (tx, rx) = tokio::sync::oneshot::channel();
        let mut run = c::host::ConnectorRun::start(
            shared.clone(),
            &HostClock(3),
            g,
            a.node,
            &l,
            &req,
            &connector_host(&a, &req),
            managed(0, Some(rx)),
        )
        .await
        .unwrap();
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(1), run.collect())
                .await
                .is_err()
        );
        shared
            .lock()
            .await
            .revoke_account(4, &a.credential.account)
            .await
            .unwrap();
        tx.send(()).unwrap();
        run.collect().await.unwrap();
        assert!(run.finish(&HostClock(5), &l, ev("done")).await.is_err());
        assert!(shared.lock().await.dispatch_held());
    }

    #[tokio::test]
    async fn managed_connector_rejects_collector_error_wrong_handle_and_missing_result() {
        for mode in 1..=3 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let store = Store::default();
            let (a, req) = connector_access();
            let l = live(&a);
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            let mut h = anchored_service(&p, &anchor, store).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let shared = h.shared();
            let mut run = c::host::ConnectorRun::start(
                shared.clone(),
                &HostClock(3),
                g,
                a.node,
                &l,
                &req,
                &connector_host(&a, &req),
                managed(mode, None),
            )
            .await
            .unwrap();
            if mode == 1 {
                assert!(run.collect().await.is_err());
                assert!(run.collect().await.is_err());
            }
            if mode == 2 {
                run.collect().await.unwrap();
            }
            assert!(run.finish(&HostClock(5), &l, ev("done")).await.is_err());
            assert!(shared.lock().await.dispatch_held());
        }
    }

    #[tokio::test]
    async fn split_connector_launch_terminal_and_release_are_one_shot() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let host = connector_host(&a, &req);
        let mut supervisor = ConnectorLaunch {
            calls: 0,
            handle: [73; 32],
            fail: false,
            control: None,
        };
        let ticket = h
            .launch_connector(4, &d, &l, &req, &host, &mut supervisor)
            .await
            .unwrap();
        assert!(
            h.launch_connector(4, &d, &l, &req, &host, &mut supervisor)
                .await
                .is_err()
        );
        assert_eq!(supervisor.calls, 1);
        let event = c::supervised::Observation {
            grant: g,
            handle: [73; 32],
            terminal: c::supervised::Terminal::Connector {
                outcome: c::Outcome::Completed,
                effects_resolved: true,
                zero_additional_cost: true,
            },
        };
        assert_eq!(
            h.accept_terminal(5, &d, &l, ticket, event).await.unwrap(),
            c::Outcome::Completed
        );
        let completion = c::remote_result::Completion {
            outcome: c::Outcome::Completed,
            tokens: None,
            zero_additional_cost: true,
            effects_resolved: true,
        };
        let receipt = h.complete(6, d, ev("done"), completion, &l).await.unwrap();
        assert!(!h.dispatch_held());
        assert_eq!(
            h.publish(7, receipt, a.node, &l).await.unwrap(),
            br#"{"version":1,"action":"connector_read","status":"completed"}"#
        );
    }

    #[tokio::test]
    async fn split_effect_can_be_revoked_while_supervisor_owns_execution() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let shared = h.shared();
        let mut supervisor = ConnectorLaunch {
            calls: 0,
            handle: [73; 32],
            fail: false,
            control: None,
        };
        let ticket = shared
            .lock()
            .await
            .launch_connector(4, &d, &l, &req, &connector_host(&a, &req), &mut supervisor)
            .await
            .unwrap();
        // The launch returned; another task can obtain the same mutex
        // before any terminal event. No physical stop is simulated.
        assert!(!supervisor.control.as_ref().unwrap().stop_requested());
        assert_eq!(
            shared
                .lock()
                .await
                .revoke_account(5, &a.credential.account)
                .await
                .unwrap(),
            vec![g]
        );
        assert!(supervisor.control.as_ref().unwrap().stop_requested());
        supervisor.control.as_mut().unwrap().stopped().await;
        let event = c::supervised::Observation {
            grant: g,
            handle: [73; 32],
            terminal: c::supervised::Terminal::Connector {
                outcome: c::Outcome::Completed,
                effects_resolved: true,
                zero_additional_cost: true,
            },
        };
        assert!(
            shared
                .lock()
                .await
                .accept_terminal(6, &d, &l, ticket, event)
                .await
                .is_err()
        );
        assert!(shared.lock().await.dispatch_held());
        shared
            .lock()
            .await
            .reconcile(7, &g, ev("stopped"), true, true, true)
            .await
            .unwrap();
        assert!(!shared.lock().await.dispatch_held());
    }
    #[tokio::test]
    async fn split_terminal_rejects_wrong_handle_kind_and_unresolved_effects() {
        for case in 0..3 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let store = Store::default();
            let (a, req) = connector_access();
            let l = live(&a);
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            let mut h = anchored_service(&p, &anchor, store).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let mut supervisor = ConnectorLaunch {
                calls: 0,
                handle: [73; 32],
                fail: false,
                control: None,
            };
            let ticket = h
                .launch_connector(4, &d, &l, &req, &connector_host(&a, &req), &mut supervisor)
                .await
                .unwrap();
            let terminal = if case == 1 {
                c::supervised::Terminal::Git {
                    outcome: c::Outcome::Completed,
                    effects_resolved: true,
                }
            } else {
                c::supervised::Terminal::Connector {
                    outcome: c::Outcome::Completed,
                    effects_resolved: case != 2,
                    zero_additional_cost: true,
                }
            };
            let event = c::supervised::Observation {
                grant: g,
                handle: if case == 0 { [74; 32] } else { [73; 32] },
                terminal,
            };
            assert!(h.accept_terminal(5, &d, &l, ticket, event).await.is_err());
            assert!(h.dispatch_held());
        }
    }
    #[tokio::test]
    async fn split_launch_uncertainty_never_retries_or_releases() {
        for fail in [false, true] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let store = Store::default();
            let (a, req) = connector_access();
            let l = live(&a);
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            let mut h = anchored_service(&p, &anchor, store).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let mut supervisor = ConnectorLaunch {
                calls: 0,
                handle: [0; 32],
                fail,
                control: None,
            };
            assert!(
                h.launch_connector(4, &d, &l, &req, &connector_host(&a, &req), &mut supervisor)
                    .await
                    .is_err()
            );
            assert!(
                h.launch_connector(5, &d, &l, &req, &connector_host(&a, &req), &mut supervisor)
                    .await
                    .is_err()
            );
            assert_eq!(supervisor.calls, 1);
            assert!(h.dispatch_held());
            assert!(supervisor.control.as_ref().unwrap().stop_requested());
        }
    }
    #[tokio::test]
    async fn split_deadline_is_tightened_to_local_slot_and_host() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let store = Store::default();
        let (a, req) = connector_access();
        let l = live(&a);
        let mut s = slot(&a);
        s.purpose = v::Purpose::Connector;
        s.expires_ms = 8;
        let mut h = anchored_service(&p, &anchor, store).await;
        h.create(1, s, secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut host = connector_host(&a, &req);
        host.valid_until_ms = 7;
        let mut supervisor = ConnectorLaunch {
            calls: 0,
            handle: [73; 32],
            fail: false,
            control: None,
        };
        let ticket = h
            .launch_connector(4, &d, &l, &req, &host, &mut supervisor)
            .await
            .unwrap();
        assert_eq!(ticket.deadline_ms(), 7);
        assert_eq!(supervisor.control.as_ref().unwrap().deadline_ms(), 7);
        let event = c::supervised::Observation {
            grant: g,
            handle: [73; 32],
            terminal: c::supervised::Terminal::Connector {
                outcome: c::Outcome::Completed,
                effects_resolved: true,
                zero_additional_cost: true,
            },
        };
        assert!(h.accept_terminal(7, &d, &l, ticket, event).await.is_err());
        assert!(h.dispatch_held());
    }

    #[tokio::test]
    async fn accepted_terminal_does_not_extend_monotonic_or_absolute_deadline() {
        for monotonic in [false, true] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let (mut a, req) = connector_access();
            a.job.deadline_ms = 20_000;
            a.limits.effect_ms = 10_000;
            let mut l = live(&a);
            l.valid_until_ms = 20_000;
            let mut s = slot(&a);
            s.purpose = v::Purpose::Connector;
            s.expires_ms = 20_000;
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let mut host = connector_host(&a, &req);
            host.valid_until_ms = 104;
            let mut supervisor = ConnectorLaunch {
                calls: 0, handle: [73; 32], fail: false, control: None,
            };
            let ticket = h.launch_connector(4, &d, &l, &req, &host, &mut supervisor)
                .await.unwrap();
            assert_eq!(ticket.deadline_ms(), 104);
            let event = c::supervised::Observation {
                grant: g, handle: [73; 32],
                terminal: c::supervised::Terminal::Connector {
                    outcome: c::Outcome::Completed, effects_resolved: true,
                    zero_additional_cost: true,
                },
            };
            h.accept_terminal(5, &d, &l, ticket, event).await.unwrap();
            assert!(!supervisor.control.as_ref().unwrap().stop_requested());
            if monotonic {
                tokio::time::sleep(std::time::Duration::from_millis(120)).await;
            }
            let now = if monotonic { 6 } else { 104 };
            assert!(h.complete(now, d, ev("done"), c::remote_result::Completion {
                outcome: c::Outcome::Completed, tokens: None,
                zero_additional_cost: true, effects_resolved: true,
            }, &l).await.is_err());
            assert!(h.dispatch_held());
            assert!(supervisor.control.as_ref().unwrap().stop_requested());
        }
    }

    #[derive(Default)]
    struct GitLaunch {
        control: Option<c::supervised::Control>,
        calls: usize,
    }
    impl c::supervised::GitSupervisor for GitLaunch {
        fn launch(
            &mut self,
            _: &c::Grant,
            p: &c::git_adapter::Prepared,
            control: c::supervised::Control,
        ) -> Result<c::Hash, c::supervised::LaunchError> {
            self.calls += 1;
            self.control = Some(control);
            assert!(matches!(
                p.invocation(),
                c::git_adapter::Invocation::Git { .. }
            ));
            Ok([74; 32])
        }
    }
    fn git_target() -> (
        c::Access,
        c::git_adapter::Repository,
        c::git_adapter::Request,
        c::git_adapter::HostObservation,
    ) {
        use c::git_adapter::{Branch, HostObservation, Repository, Request};
        let repo = Repository::github("example", "project").unwrap();
        let req = Request::Fetch {
            branch: Branch::new("develop").unwrap(),
            staging: [42; 32],
        };
        let op = req.operation(&repo).unwrap();
        let mut a = access();
        let host = HostObservation {
            repository: op.repository,
            remote: op.remote,
            parameters: op.parameters,
            account: a.credential.account.clone(),
            policy_revision: a.policy_revision,
            staging: Some([42; 32]),
            observed_ms: 1,
            valid_until_ms: 100,
            executable_verified: true,
            isolated_config: true,
            local_account_verified: true,
            exact_egress_verified: true,
            process_tree_supervised: true,
            staging_verified: true,
        };
        a.operation = c::Operation::Git(op);
        (a, repo, req, host)
    }
    fn push_target() -> (
        c::Access,
        c::git_adapter::Repository,
        c::git_adapter::PushPlan,
        c::git_adapter::PushObservation,
    ) {
        use c::git_adapter::{Branch, ObjectId, PushObservation, PushPlan};
        let (mut a, repo, _, mut base) = git_target();
        let previous = ObjectId::parse(&"1".repeat(40)).unwrap();
        let source = ObjectId::parse(&"2".repeat(40)).unwrap();
        let plan = PushPlan::new(
            Branch::new("feature/demo").unwrap(),
            [42; 32],
            previous.clone(),
            source.clone(),
        )
        .unwrap();
        let op = plan.operation(&repo);
        base.parameters = op.parameters;
        a.operation = c::Operation::Git(op);
        let observation = PushObservation {
            base,
            remote_before: previous,
            source_commit: source,
            fast_forward_verified: true,
            isolated_object_graph_verified: true,
            exact_lease_supported: true,
            mutation_policy_verified: true,
        };
        (a, repo, plan, observation)
    }
    #[derive(Default)]
    struct PushLaunch {
        calls: usize,
        control: Option<c::supervised::Control>,
    }
    impl c::supervised::PushSupervisor for PushLaunch {
        fn launch(
            &mut self,
            _: &c::Grant,
            p: &c::git_adapter::PreparedPush,
            control: c::supervised::Control,
        ) -> Result<c::Hash, c::supervised::LaunchError> {
            self.calls += 1;
            self.control = Some(control);
            assert!(p.args().contains(&format!(
                "--force-with-lease=refs/heads/feature/demo:{}",
                "1".repeat(40)
            )));
            assert!(
                p.args()
                    .contains(&format!("{}:refs/heads/feature/demo", "2".repeat(40)))
            );
            assert!(!p.args().iter().any(|a| a == "--force" || a == "--mirror"));
            Ok([79; 32])
        }
    }

    #[tokio::test]
    async fn push_requires_double_confirmation_exact_lease_and_terminal() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        let (a, repo, plan, observation) = push_target();
        let l = live(&a);
        h.create(1, slot(&a), secret(), true).await.unwrap();
        let r = h
            .review(2, a.clone(), &l, ev("push-no-confirm"), 20)
            .await
            .unwrap();
        assert!(h.issue(2, r, &l, [11; 32], true, false).await.is_err());
        let r = h
            .review(2, a.clone(), &l, ev("push-confirm"), 20)
            .await
            .unwrap();
        let g = h.issue(2, r, &l, [12; 32], true, true).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut supervisor = PushLaunch::default();
        let ticket = h
            .launch_push(4, &d, &l, &repo, &plan, &observation, &mut supervisor)
            .await
            .unwrap();
        assert_eq!(supervisor.calls, 1);
        assert!(
            h.launch_push(4, &d, &l, &repo, &plan, &observation, &mut supervisor)
                .await
                .is_err()
        );
        assert_eq!(supervisor.calls, 1);
        let event = c::supervised::Observation {
            grant: g,
            handle: [79; 32],
            terminal: c::supervised::Terminal::Push(c::git_adapter::PushTerminal {
                operation: plan.operation(&repo),
                outcome: c::Outcome::Completed,
                remote_after: observation.source_commit.clone(),
                effects_resolved: true,
                remote_ref_verified: true,
                exact_update_acknowledged: true,
                no_mutation_verified: false,
            }),
        };
        assert_eq!(
            h.accept_terminal(5, &d, &l, ticket, event).await.unwrap(),
            c::Outcome::Completed
        );
        let receipt = h
            .complete(
                6,
                d,
                ev("push-done"),
                c::remote_result::Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true,
                },
                &l,
            )
            .await
            .unwrap();
        assert_eq!(
            h.publish(7, receipt, a.node, &l).await.unwrap(),
            br#"{"version":1,"action":"git_push","status":"completed"}"#
        );
    }

    #[tokio::test]
    async fn push_wrong_old_source_or_ancestry_never_launches() {
        for case in 0..4 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            let (a, repo, plan, mut observation) = push_target();
            let l = live(&a);
            h.create(1, slot(&a), secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, true).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            match case {
                0 => {
                    observation.remote_before =
                        c::git_adapter::ObjectId::parse(&"3".repeat(40)).unwrap()
                }
                1 => {
                    observation.source_commit =
                        c::git_adapter::ObjectId::parse(&"3".repeat(40)).unwrap()
                }
                2 => observation.fast_forward_verified = false,
                _ => observation.exact_lease_supported = false,
            }
            let mut supervisor = PushLaunch::default();
            assert!(
                h.launch_push(4, &d, &l, &repo, &plan, &observation, &mut supervisor)
                    .await
                    .is_err()
            );
            assert_eq!(supervisor.calls, 0);
            assert!(h.dispatch_held());
        }
    }

    #[tokio::test]
    async fn push_generic_or_inconsistent_terminal_stays_held() {
        for case in 0..3 {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            let (a, repo, plan, observation) = push_target();
            let l = live(&a);
            h.create(1, slot(&a), secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, true).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let mut supervisor = PushLaunch::default();
            let ticket = h
                .launch_push(4, &d, &l, &repo, &plan, &observation, &mut supervisor)
                .await
                .unwrap();
            let terminal = if case == 0 {
                c::supervised::Terminal::Git {
                    outcome: c::Outcome::Completed,
                    effects_resolved: true,
                }
            } else {
                c::supervised::Terminal::Push(c::git_adapter::PushTerminal {
                    operation: plan.operation(&repo),
                    outcome: c::Outcome::Completed,
                    remote_after: if case == 1 {
                        observation.remote_before.clone()
                    } else {
                        observation.source_commit.clone()
                    },
                    effects_resolved: true,
                    remote_ref_verified: case != 2,
                    exact_update_acknowledged: true,
                    no_mutation_verified: false,
                })
            };
            let event = c::supervised::Observation {
                grant: g,
                handle: [79; 32],
                terminal,
            };
            assert!(h.accept_terminal(5, &d, &l, ticket, event).await.is_err());
            assert!(h.dispatch_held());
        }
    }

    #[tokio::test]
    async fn durable_push_cannot_finish_without_typed_supervisor_evidence() {
        let p = pool().await;
        let mut b = authority(&p).await;
        let (a, _, _, _) = push_target();
        let l = live(&a);
        let r = b.review(1, a.clone(), &l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, &l, [11; 32], true, true).await.unwrap();
        let d = b.redeem(3, g, a.node, &l).await.unwrap();
        assert!(
            b.complete_remote(
                4,
                d,
                ev("fake-push"),
                c::remote_result::Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true
                },
                &l
            )
            .await
            .is_err()
        );
        assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        assert!(b.dispatch_held());
    }

    #[test]
    fn push_rejects_abbreviated_zero_same_and_revision_expressions() {
        use c::git_adapter::{Branch, ObjectId, PushPlan};
        for value in [
            "HEAD",
            "deadbeef",
            "0000000000000000000000000000000000000000",
            "111111111111111111111111111111111111111~",
        ] {
            assert!(ObjectId::parse(value).is_err());
        }
        let id = ObjectId::parse(&"1".repeat(40)).unwrap();
        assert!(PushPlan::new(Branch::new("develop").unwrap(), [42; 32], id.clone(), id).is_err());
    }

    #[tokio::test]
    async fn split_git_terminal_and_receipt() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        let (a, repo, req, host) = git_target();
        let l = live(&a);
        h.create(1, slot(&a), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut supervisor = GitLaunch::default();
        let ticket = h
            .launch_git(4, &d, &l, &repo, &req, &host, &mut supervisor)
            .await
            .unwrap();
        assert_eq!(supervisor.calls, 1);
        assert!(!supervisor.control.as_ref().unwrap().stop_requested());
        let terminal = c::supervised::Observation {
            grant: g,
            handle: [74; 32],
            terminal: c::supervised::Terminal::Git {
                outcome: c::Outcome::Completed,
                effects_resolved: true,
            },
        };
        assert_eq!(
            h.accept_terminal(5, &d, &l, ticket, terminal)
                .await
                .unwrap(),
            c::Outcome::Completed
        );
        let receipt = h
            .complete(
                6,
                d,
                ev("done"),
                c::remote_result::Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true,
                },
                &l,
            )
            .await
            .unwrap();
        assert_eq!(
            h.publish(7, receipt, a.node, &l).await.unwrap(),
            br#"{"version":1,"action":"git_fetch","status":"completed"}"#
        );
    }
    #[tokio::test]
    async fn split_git_shutdown_signals_without_waiting_for_terminal() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        let (a, repo, req, host) = git_target();
        let l = live(&a);
        h.create(1, slot(&a), secret(), true).await.unwrap();
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut supervisor = GitLaunch::default();
        let _ticket = h
            .launch_git(4, &d, &l, &repo, &req, &host, &mut supervisor)
            .await
            .unwrap();
        h.set_available(5, false, false).await.unwrap();
        assert!(supervisor.control.as_ref().unwrap().stop_requested());
        assert!(h.dispatch_held());
        h.reconcile(6, &g, ev("stopped"), true, true, true)
            .await
            .unwrap();
        assert!(!h.dispatch_held());
    }
    #[derive(Default)]
    struct NativeLaunch {
        control: Option<c::supervised::Control>,
    }
    impl c::supervised::NativeSupervisor for NativeLaunch {
        fn surface(&self) -> c::native_adapter::Surface {
            c::native_adapter::Surface::CodexAppServer
        }
        fn launch(
            &mut self,
            _: &c::Grant,
            p: &c::native_adapter::Prepared,
            request: &[u8],
            control: c::supervised::Control,
        ) -> Result<c::Hash, c::supervised::LaunchError> {
            assert_eq!(request, b"fixture prompt");
            assert_eq!(p.max_tokens(), 100);
            self.control = Some(control);
            Ok([75; 32])
        }
    }
    fn native_host(a: &c::Access) -> c::native_adapter::HostObservation {
        let c::Operation::Native(op) = &a.operation else {
            panic!("native fixture")
        };
        c::native_adapter::HostObservation {
            surface: c::native_adapter::Surface::CodexAppServer,
            account: a.credential.account.clone(),
            thread: op.thread.clone(),
            credential_locator: a.credential.id,
            credential_generation: a.credential.generation,
            policy_revision: a.policy_revision,
            request_sha256: op.request_sha256,
            session: [55; 32],
            observed_ms: 1,
            valid_until_ms: 100,
            subscription_surface_verified: true,
            official_session_verified: true,
            delegation_permitted: true,
            account_and_thread_verified: true,
            no_api_fallback: true,
            isolated_profile_verified: true,
            supervisor_verified: true,
            budget_enforced: true,
            no_raw_output_verified: true,
        }
    }
    #[tokio::test]
    async fn split_native_terminal_must_match_session_and_usage() {
        for valid in [false, true] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            let (a, l) = native(p::Billing::Subscription);
            let host = native_host(&a);
            let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let d = h.redeem(3, g, a.node, &l).await.unwrap();
            let mut supervisor = NativeLaunch::default();
            let ticket = h
                .launch_native(4, &d, &l, b"fixture prompt", &host, &mut supervisor)
                .await
                .unwrap();
            let terminal = c::native_adapter::Terminal {
                outcome: c::Outcome::Completed,
                session: host.session,
                request_sha256: host.request_sha256,
                tokens: Some(if valid { 12 } else { 101 }),
                zero_additional_cost: true,
                effects_resolved: true,
                permissions_resolved: true,
                terminal_event_verified: true,
            };
            let event = c::supervised::Observation {
                grant: g,
                handle: [75; 32],
                terminal: c::supervised::Terminal::Native(terminal),
            };
            let accepted = h.accept_terminal(5, &d, &l, ticket, event).await;
            if valid {
                accepted.unwrap();
                let receipt = h
                    .complete(
                        6,
                        d,
                        ev("done"),
                        c::remote_result::Completion {
                            outcome: c::Outcome::Completed,
                            tokens: Some(12),
                            zero_additional_cost: true,
                            effects_resolved: true,
                        },
                        &l,
                    )
                    .await
                    .unwrap();
                assert_eq!(
                    h.publish(7, receipt, a.node, &l).await.unwrap(),
                    br#"{"version":1,"action":"native_provider","status":"completed"}"#
                );
            } else {
                assert!(accepted.is_err());
                assert!(h.dispatch_held());
            }
        }
    }

    struct RegisteredGitFixture {
        inner: GitLaunch,
        signal: Option<c::host::StopSignal>,
        sender: tokio::sync::watch::Sender<bool>,
    }
    impl c::supervised::GitSupervisor for RegisteredGitFixture {
        fn launch(&mut self, grant: &c::Grant, prepared: &c::git_adapter::Prepared,
            control: c::supervised::Control) -> Result<c::Hash, c::supervised::LaunchError> {
            let handle = self.inner.launch(grant, prepared, control)?;
            self.signal = Some(c::host::StopSignal::new(*grant, handle, self.sender.clone()).unwrap());
            Ok(handle)
        }
    }
    impl c::host::RegisteredCollector for RegisteredGitFixture {
        async fn collect_terminal(&mut self, grant: c::Grant, handle: c::Hash)
            -> Result<c::supervised::Observation, c::host::Error> {
            Ok(c::supervised::Observation { grant, handle, terminal: c::supervised::Terminal::Git {
                outcome: c::Outcome::Completed, effects_resolved: true,
            }})
        }
        fn stop_signal(&self) -> Result<c::host::StopSignal, c::host::Error> {
            self.signal.clone().ok_or(c::host::Error::StopFailed)
        }
    }

    #[tokio::test]
    async fn registered_git_finishes_or_signals_on_drop_without_releasing_hold() {
        use c::host::{RegisteredRun, Stopper};
        for drop_run in [false, true] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            let (mut a, repo, req, mut host) = git_target();
            a.job.deadline_ms = 20_000;
            a.limits.effect_ms = 10_000;
            let mut l = live(&a);
            l.valid_until_ms = 20_000;
            host.valid_until_ms = 20_000;
            let mut s = slot(&a);
            s.expires_ms = 20_000;
            h.create(1, s, secret(), true).await.unwrap();
            let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let shared = h.shared();
            let registry = shared.lock().await.stop_registry();
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let mut run = RegisteredRun::start_git(
                shared.clone(), &HostClock(3), g, a.node, &l, &repo, &req, &host,
                RegisteredGitFixture { inner: GitLaunch::default(), signal: None, sender },
            ).await.unwrap();
            assert!(shared.try_lock().is_ok());
            if drop_run {
                drop(run);
                assert!(*receiver.borrow());
                assert!(shared.lock().await.dispatch_held());
                assert!(registry.clone().request_stop(&g).is_ok());
            } else {
                run.collect().await.unwrap();
                let receipt = run.finish(&HostClock(5), &l, ev("done")).await.unwrap();
                let mut h = shared.lock().await;
                assert!(!h.dispatch_held());
                assert!(registry.clone().request_stop(&g).is_err());
                assert_eq!(h.publish(6, receipt, a.node, &l).await.unwrap(),
                    br#"{"version":1,"action":"git_fetch","status":"completed"}"#);
            }
        }
    }

    struct RegisteredNativeFixture {
        inner: NativeLaunch,
        signal: Option<c::host::StopSignal>,
        sender: tokio::sync::watch::Sender<bool>,
        terminal: Option<c::native_adapter::Terminal>,
    }
    impl c::supervised::NativeSupervisor for RegisteredNativeFixture {
        fn surface(&self) -> c::native_adapter::Surface { self.inner.surface() }
        fn launch(&mut self, grant: &c::Grant, prepared: &c::native_adapter::Prepared,
            request: &[u8], control: c::supervised::Control)
            -> Result<c::Hash, c::supervised::LaunchError> {
            let handle = self.inner.launch(grant, prepared, request, control)?;
            self.signal = Some(c::host::StopSignal::new(*grant, handle, self.sender.clone()).unwrap());
            Ok(handle)
        }
    }
    impl c::host::RegisteredCollector for RegisteredNativeFixture {
        async fn collect_terminal(&mut self, grant: c::Grant, handle: c::Hash)
            -> Result<c::supervised::Observation, c::host::Error> {
            Ok(c::supervised::Observation { grant, handle,
                terminal: c::supervised::Terminal::Native(self.terminal.take()
                    .ok_or(c::host::Error::Recovery)?) })
        }
        fn stop_signal(&self) -> Result<c::host::StopSignal, c::host::Error> {
            self.signal.clone().ok_or(c::host::Error::StopFailed)
        }
    }

    #[tokio::test]
    async fn registered_native_derives_exact_usage_and_preserves_hold_on_invalid_usage() {
        use c::host::{RegisteredRun, Stopper};
        for tokens in [12, 101, 0] {
            let p = pool().await;
            let anchor = AnchorFixture::default();
            let mut h = anchored_service(&p, &anchor, Store::default()).await;
            let (mut a, mut l) = native(p::Billing::Subscription);
            a.job.deadline_ms = 20_000;
            a.limits.effect_ms = 10_000;
            l.access = a.clone();
            l.valid_until_ms = 20_000;
            let mut host = native_host(&a);
            host.valid_until_ms = 20_000;
            let r = h.review(2, a.clone(), &l, ev("review"), 20_000).await.unwrap();
            let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
            let shared = h.shared();
            let registry = shared.lock().await.stop_registry();
            let (sender, receiver) = tokio::sync::watch::channel(false);
            let terminal = c::native_adapter::Terminal {
                outcome: c::Outcome::Completed, session: host.session,
                request_sha256: host.request_sha256, tokens: Some(tokens),
                zero_additional_cost: true, effects_resolved: true,
                permissions_resolved: true, terminal_event_verified: true,
            };
            let mut run = RegisteredRun::start_native(
                shared.clone(), &HostClock(3), g, a.node, &l, b"fixture prompt", &host,
                RegisteredNativeFixture { inner: NativeLaunch::default(), signal: None,
                    sender, terminal: if tokens == 0 { None } else { Some(terminal) } },
            ).await.unwrap();
            if tokens == 0 {
                assert!(run.collect().await.is_err());
                assert!(*receiver.borrow());
                assert!(run.collect().await.is_err());
            } else {
                run.collect().await.unwrap();
            }
            let result = run.finish(&HostClock(5), &l, ev("done")).await;
            let mut h = shared.lock().await;
            if tokens == 12 {
                assert!(!h.dispatch_held());
                assert!(registry.clone().request_stop(&g).is_err());
                assert_eq!(h.publish(6, result.unwrap(), a.node, &l).await.unwrap(),
                    br#"{"version":1,"action":"native_provider","status":"completed"}"#);
            } else {
                assert!(result.is_err());
                assert!(h.dispatch_held());
                assert!(*receiver.borrow());
                assert!(registry.clone().request_stop(&g).is_ok());
            }
        }
    }

    #[tokio::test]
    async fn split_native_interrupt_signals_immediately_and_rejects_late_result() {
        let p = pool().await;
        let anchor = AnchorFixture::default();
        let mut h = anchored_service(&p, &anchor, Store::default()).await;
        let (a, l) = native(p::Billing::Subscription);
        let host = native_host(&a);
        let r = h.review(2, a.clone(), &l, ev("review"), 20).await.unwrap();
        let g = h.issue(2, r, &l, [11; 32], true, false).await.unwrap();
        let d = h.redeem(3, g, a.node, &l).await.unwrap();
        let mut supervisor = NativeLaunch::default();
        let ticket = h
            .launch_native(4, &d, &l, b"fixture prompt", &host, &mut supervisor)
            .await
            .unwrap();
        h.interrupt(5, &g).await.unwrap();
        assert!(supervisor.control.as_ref().unwrap().stop_requested());
        let event = c::supervised::Observation {
            grant: g,
            handle: [75; 32],
            terminal: c::supervised::Terminal::Native(c::native_adapter::Terminal {
                outcome: c::Outcome::Completed,
                session: host.session,
                request_sha256: host.request_sha256,
                tokens: Some(12),
                zero_additional_cost: true,
                effects_resolved: true,
                permissions_resolved: true,
                terminal_event_verified: true,
            }),
        };
        assert!(h.accept_terminal(6, &d, &l, ticket, event).await.is_err());
        assert!(h.dispatch_held());
    }
}

mod durable_broker_tests {
    use super::*;
    use ai_provider_gateway::credential_broker::journal as j;
    use sqlx::sqlite::SqlitePoolOptions;
    async fn pool() -> sqlx::SqlitePool {
        let p = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../../../docs/evidence/f12a-f19e-credential-broker/credential-journal-candidate.sql"
        ))
        .execute(&p)
        .await
        .unwrap();
        p
    }
    fn journal(p: &sqlx::SqlitePool) -> j::SqliteAuthorityJournal {
        j::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner)
    }
    async fn grant(
        b: &mut j::DurableBroker,
        a: &c::Access,
        l: &c::Live,
        name: &str,
        nonce: u8,
    ) -> c::Grant {
        let r = b.review(1, a.clone(), l, ev(name), 20).unwrap();
        b.issue(2, r, l, [nonce; 32], true, false).await.unwrap()
    }
    #[tokio::test]
    async fn all_revocation_classes_survive_restart_and_epoch_cannot_repeat() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        for case in 0..4 {
            // each case uses a new independent principal database
            let p = if case == 0 { p.clone() } else { pool().await };
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            match case {
                0 => {
                    b.revoke_node(1, a.node.id).await.unwrap();
                }
                1 => {
                    b.revoke_credential(1, a.credential.id).await.unwrap();
                }
                2 => {
                    b.revoke_job(1, &a.job.id).await.unwrap();
                }
                _ => {
                    b.revoke_account(1, &a.credential.account).await.unwrap();
                }
            }
            let rev = b.revision();
            drop(b);
            assert!(matches!(
                j::DurableBroker::open(journal(&p), rev, [10; 32], 2).await,
                Err(j::JournalError::Stale)
            ));
            let mut b = j::DurableBroker::open(journal(&p), rev, [11; 32], 2)
                .await
                .unwrap();
            assert!(matches!(
                b.review(2, a.clone(), &l, ev("new"), 20),
                Err(j::JournalError::Broker(c::Error::Denied))
            ));
        }
    }

    #[tokio::test]
    async fn native_dispatch_recovery_blocks_other_accounts_and_requires_zero_cost() {
        let p = pool().await;
        let (a, l) = native(p::Billing::Subscription);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let g = grant(&mut b, &a, &l, "review", 11).await;
        let _d = b.redeem(3, g, a.node, &l).await.unwrap();
        let rev = b.revision();
        drop(b);
        let mut b = j::DurableBroker::open(journal(&p), rev, [12; 32], 4)
            .await
            .unwrap();
        assert!(b.recovery_required());
        let mut other = access();
        other.credential.id = [95; 32];
        assert_eq!(
            b.review(4, other.clone(), &live(&other), ev("other"), 20),
            Err(j::JournalError::Busy)
        );
        assert_eq!(
            b.reconcile_recovered(4, ev("recovered"), true, true, true, false)
                .await,
            Err(j::JournalError::Recovery)
        );
        b.reconcile_recovered(4, ev("recovered"), true, true, true, true)
            .await
            .unwrap();
        assert!(!b.dispatch_held());
        assert_eq!(
            b.review(4, a.clone(), &l, ev("again"), 20),
            Err(j::JournalError::Broker(c::Error::Denied))
        );
        // A different account must not reuse the revoked native locator.
        let mut alias = other.clone();
        alias.credential.id = a.credential.id;
        assert_eq!(
            b.review(4, alias.clone(), &live(&alias), ev("alias"), 20),
            Err(j::JournalError::Broker(c::Error::Denied))
        );
        assert!(
            b.review(4, other.clone(), &live(&other), ev("other"), 20)
                .is_ok()
        );
    }

    #[tokio::test]
    async fn terminal_release_and_old_grant_cannot_redeem_after_restart() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let g = grant(&mut b, &a, &l, "review", 11).await;
        let d = b.redeem(3, g, a.node, &l).await.unwrap();
        assert_eq!(b.release(&g).await, Err(j::JournalError::Recovery));
        b.finish(4, d, result(g), &l).await.unwrap();
        assert!(b.dispatch_held());
        b.release(&g).await.unwrap();
        let rev = b.revision();
        drop(b);
        let mut b = j::DurableBroker::open(journal(&p), rev, [12; 32], 5)
            .await
            .unwrap();
        assert!(matches!(
            b.redeem(5, g, a.node, &l).await,
            Err(j::JournalError::Broker(c::Error::Stale))
        ));
        let r = b.review(5, a.clone(), &l, ev("review"), 20).unwrap();
        assert_eq!(
            b.issue(5, r, &l, [13; 32], true, false).await,
            Err(j::JournalError::Broker(c::Error::Evidence))
        );
    }

    #[tokio::test]
    async fn stale_writer_cannot_return_dispatch_and_journal_has_no_nonce() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let g = grant(&mut b, &a, &l, "review", 111).await;
        let mut other = j::DurableBroker::open(journal(&p), b.revision(), [12; 32], 2)
            .await
            .unwrap();
        assert!(matches!(
            b.redeem(3, g, a.node, &l).await,
            Err(j::JournalError::Stale)
        ));
        assert!(matches!(
            b.review(3, a.clone(), &l, ev("new"), 20),
            Err(j::JournalError::Poisoned)
        ));
        let snapshot: String = sqlx::query_scalar("SELECT snapshot FROM credential_authority")
            .fetch_one(&p)
            .await
            .unwrap();
        assert!(!snapshot.contains("nonce"));
        assert!(!other.recovery_required());
        other
            .revoke_account(4, &a.credential.account)
            .await
            .unwrap();
    }
}

mod remote_result_tests {
    use super::*;
    use ai_provider_gateway::credential_broker::{journal as j, remote_result::Completion};
    use sqlx::sqlite::SqlitePoolOptions;
    async fn pool() -> sqlx::SqlitePool {
        let p = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../../../docs/evidence/f12a-f19e-credential-broker/credential-journal-candidate.sql"
        ))
        .execute(&p)
        .await
        .unwrap();
        p
    }
    fn journal(p: &sqlx::SqlitePool) -> j::SqliteAuthorityJournal {
        j::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner)
    }
    async fn dispatch(b: &mut j::DurableBroker, a: &c::Access, l: &c::Live) -> c::Dispatch {
        let r = b.review(1, a.clone(), l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, l, [11; 32], true, true).await.unwrap();
        b.redeem(3, g, a.node, l).await.unwrap()
    }
    fn completed() -> Completion {
        Completion {
            outcome: c::Outcome::Completed,
            tokens: None,
            zero_additional_cost: true,
            effects_resolved: true,
        }
    }
    #[tokio::test]
    async fn exact_finite_payload_after_release() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let d = dispatch(&mut b, &a, &l).await;
        let g = d.grant();
        let receipt = b
            .complete_remote(4, d, ev("completed"), completed(), &l)
            .await
            .unwrap();
        assert!(b.dispatch_held());
        b.release(&g).await.unwrap();
        let bytes = b.publish_remote(5, receipt, a.node, &l).unwrap();
        assert_eq!(
            bytes,
            br#"{"version":1,"action":"git_fetch","status":"completed"}"#
        );
    }

    #[tokio::test]
    async fn denies_publication_before_durable_release() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let d = dispatch(&mut b, &a, &l).await;
        let g = d.grant();
        let receipt = b
            .complete_remote(4, d, ev("completed"), completed(), &l)
            .await
            .unwrap();
        assert_eq!(
            b.publish_remote(5, receipt, a.node, &l),
            Err(j::JournalError::Busy)
        );
        b.release(&g).await.unwrap();
    }

    #[tokio::test]
    async fn audience_scope_and_revocation_rechecked_at_publication() {
        for case in 0..4 {
            let p = pool().await;
            let a = access();
            let mut l = live(&a);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let receipt = b
                .complete_remote(4, d, ev("completed"), completed(), &l)
                .await
                .unwrap();
            b.release(&g).await.unwrap();
            let mut peer = a.node;
            match case {
                0 => peer.certificate_spki = [98; 32],
                1 => l.access.job.fence += 1,
                2 => {
                    b.revoke_account(5, &a.credential.account).await.unwrap();
                }
                _ => l.node_online = false,
            }
            assert!(b.publish_remote(5, receipt, peer, &l).is_err());
        }
    }

    #[tokio::test]
    async fn expired_or_previous_epoch_receipt_is_not_publishable() {
        let p = pool().await;
        let a = access();
        let l = live(&a);
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let d = dispatch(&mut b, &a, &l).await;
        let g = d.grant();
        let receipt = b
            .complete_remote(4, d, ev("completed"), completed(), &l)
            .await
            .unwrap();
        b.release(&g).await.unwrap();
        let revision = b.revision();
        drop(b);
        let mut b = j::DurableBroker::open(journal(&p), revision, [12; 32], 5)
            .await
            .unwrap();
        assert!(b.publish_remote(5, receipt, a.node, &l).is_err());

        let p = pool().await;
        let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
            .await
            .unwrap();
        let d = dispatch(&mut b, &a, &l).await;
        let g = d.grant();
        let deadline = d.deadline_ms();
        let receipt = b
            .complete_remote(4, d, ev("completed"), completed(), &l)
            .await
            .unwrap();
        b.release(&g).await.unwrap();
        assert!(b.publish_remote(deadline, receipt, a.node, &l).is_err());
    }

    #[tokio::test]
    async fn invalid_completion_holds_uncertainty_and_no_payload() {
        for case in 0..3 {
            let p = pool().await;
            let mut a = access();
            if case == 0 {
                a.limits.max_result_bytes = 1;
            }
            let l = live(&a);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let mut completion = completed();
            if case == 1 {
                completion.effects_resolved = false;
            }
            if case == 2 {
                completion.tokens = Some(1);
            }
            assert!(
                b.complete_remote(4, d, ev("completed"), completion, &l)
                    .await
                    .is_err()
            );
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
            assert!(b.dispatch_held());
        }
    }

    #[tokio::test]
    async fn native_cost_and_usage_are_checked_but_not_exported() {
        for approved in [false, true] {
            let p = pool().await;
            let (a, l) = native(p::Billing::Subscription);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let host = host(&a);
            let mut adapter = NativeFixture {
                calls: 0,
                terminal: terminal(&host, approved),
            };
            let execution = b.execute_native(4, &d, &l, b"fixture prompt", &host, &mut adapter);
            if approved {
                assert!(execution.is_ok());
                let completion = Completion {
                    tokens: Some(12),
                    zero_additional_cost: true,
                    ..completed()
                };
                let receipt = b
                    .complete_remote(5, d, ev("completed"), completion, &l)
                    .await
                    .unwrap();
                b.release(&g).await.unwrap();
                assert_eq!(
                    b.publish_remote(6, receipt, a.node, &l).unwrap(),
                    br#"{"version":1,"action":"native_provider","status":"completed"}"#
                );
            } else {
                assert!(execution.is_err());
                assert!(b.dispatch_held());
                assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
            }
        }
    }

    fn host(a: &c::Access) -> c::native_adapter::HostObservation {
        use c::native_adapter::{HostObservation, Surface};
        let c::Operation::Native(op) = &a.operation else {
            panic!("native fixture")
        };
        HostObservation {
            surface: Surface::CodexAppServer,
            account: a.credential.account.clone(),
            thread: op.thread.clone(),
            credential_locator: a.credential.id,
            credential_generation: a.credential.generation,
            policy_revision: a.policy_revision,
            request_sha256: op.request_sha256,
            session: [55; 32],
            observed_ms: 1,
            valid_until_ms: 100,
            subscription_surface_verified: true,
            official_session_verified: true,
            delegation_permitted: true,
            account_and_thread_verified: true,
            no_api_fallback: true,
            isolated_profile_verified: true,
            supervisor_verified: true,
            budget_enforced: true,
            no_raw_output_verified: true,
        }
    }
    fn terminal(
        host: &c::native_adapter::HostObservation,
        approved: bool,
    ) -> c::native_adapter::Terminal {
        c::native_adapter::Terminal {
            outcome: c::Outcome::Completed,
            session: host.session,
            request_sha256: host.request_sha256,
            tokens: Some(12),
            zero_additional_cost: approved,
            effects_resolved: true,
            permissions_resolved: true,
            terminal_event_verified: true,
        }
    }
    struct NativeFixture {
        calls: usize,
        terminal: c::native_adapter::Terminal,
    }
    impl c::native_adapter::LocalNativeAdapter for NativeFixture {
        fn surface(&self) -> c::native_adapter::Surface {
            c::native_adapter::Surface::CodexAppServer
        }
        fn execute(
            &mut self,
            p: &c::native_adapter::Prepared,
            request: &[u8],
        ) -> c::native_adapter::Terminal {
            self.calls += 1;
            assert_eq!(p.account().provider.as_str(), "codex");
            assert_eq!(request, b"fixture prompt");
            assert_eq!(p.max_tokens(), 100);
            self.terminal
        }
    }

    #[tokio::test]
    async fn native_request_session_and_host_proof_are_exact() {
        for case in 0..5 {
            let p = pool().await;
            let (a, l) = native(p::Billing::Subscription);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let mut host = host(&a);
            match case {
                1 => host.credential_generation += 1,
                2 => host.no_api_fallback = false,
                3 => host.surface = c::native_adapter::Surface::ClaudeSubscription,
                4 => host.delegation_permitted = false,
                _ => {}
            }
            let mut adapter = NativeFixture {
                calls: 0,
                terminal: terminal(&host, true),
            };
            let payload: &[u8] = if case == 0 {
                b"changed"
            } else {
                b"fixture prompt"
            };
            assert!(
                b.execute_native(4, &d, &l, payload, &host, &mut adapter)
                    .is_err()
            );
            assert_eq!(adapter.calls, 0);
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        }
    }

    #[tokio::test]
    async fn native_terminal_requires_real_adapter_and_exact_completion() {
        for case in 0..3 {
            let p = pool().await;
            let (a, l) = native(p::Billing::Subscription);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let host = host(&a);
            let mut adapter = NativeFixture {
                calls: 0,
                terminal: terminal(&host, true),
            };
            if case != 0 {
                b.execute_native(4, &d, &l, b"fixture prompt", &host, &mut adapter)
                    .unwrap();
                assert!(
                    b.execute_native(4, &d, &l, b"fixture prompt", &host, &mut adapter)
                        .is_err()
                );
                assert_eq!(adapter.calls, 1);
            }
            let completion = Completion {
                tokens: Some(if case == 1 { 13 } else { 12 }),
                outcome: if case == 2 {
                    c::Outcome::FailedClean
                } else {
                    c::Outcome::Completed
                },
                ..completed()
            };
            assert!(
                b.complete_remote(5, d, ev("completed"), completion, &l)
                    .await
                    .is_err()
            );
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        }
    }

    #[tokio::test]
    async fn native_unresolved_permissions_missing_usage_and_wrong_session_hold() {
        for case in 0..5 {
            let p = pool().await;
            let (a, l) = native(p::Billing::Subscription);
            let mut b = j::DurableBroker::initialize(journal(&p), [10; 32], 0)
                .await
                .unwrap();
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let host = host(&a);
            let mut t = terminal(&host, true);
            match case {
                0 => t.permissions_resolved = false,
                1 => t.tokens = None,
                2 => t.session = [56; 32],
                3 => t.terminal_event_verified = false,
                _ => t.tokens = Some(101),
            }
            let mut adapter = NativeFixture {
                calls: 0,
                terminal: t,
            };
            assert!(
                b.execute_native(4, &d, &l, b"fixture prompt", &host, &mut adapter)
                    .is_err()
            );
            assert_eq!(adapter.calls, 1);
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
            assert!(b.release(&g).await.is_err());
        }
    }
}

mod git_adapter_tests {
    use super::*;
    use ai_provider_gateway::credential_broker::{
        git_adapter as git, journal as j, remote_result::Completion,
    };
    use sqlx::sqlite::SqlitePoolOptions;
    async fn pool() -> sqlx::SqlitePool {
        let p = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::raw_sql(include_str!(
            "../../../docs/evidence/f12a-f19e-credential-broker/credential-journal-candidate.sql"
        ))
        .execute(&p)
        .await
        .unwrap();
        p
    }
    fn target() -> git::Repository {
        git::Repository::github("Example", "Project").unwrap()
    }
    fn fetch() -> git::Request {
        git::Request::Fetch {
            branch: git::Branch::new("feature/demo").unwrap(),
            staging: [42; 32],
        }
    }
    fn observation(a: &c::Access, staging: Option<c::Hash>) -> git::HostObservation {
        let c::Operation::Git(g) = &a.operation else {
            panic!("git fixture")
        };
        git::HostObservation {
            repository: g.repository,
            remote: g.remote,
            parameters: g.parameters,
            account: a.credential.account.clone(),
            policy_revision: a.policy_revision,
            staging,
            observed_ms: 1,
            valid_until_ms: 100,
            executable_verified: true,
            isolated_config: true,
            local_account_verified: true,
            exact_egress_verified: true,
            process_tree_supervised: true,
            staging_verified: true,
        }
    }
    async fn broker_with(p: &sqlx::SqlitePool) -> j::DurableBroker {
        j::DurableBroker::initialize(
            j::SqliteAuthorityJournal::new(p.clone(), scope("chat").owner),
            [10; 32],
            0,
        )
        .await
        .unwrap()
    }
    async fn dispatch(b: &mut j::DurableBroker, a: &c::Access, l: &c::Live) -> c::Dispatch {
        let r = b.review(1, a.clone(), l, ev("review"), 20).unwrap();
        let g = b.issue(2, r, l, [11; 32], true, true).await.unwrap();
        b.redeem(3, g, a.node, l).await.unwrap()
    }
    struct Adapter {
        calls: usize,
        outcome: c::Outcome,
    }
    impl git::LocalGitAdapter for Adapter {
        fn execute(&mut self, p: &git::Prepared) -> c::Outcome {
            self.calls += 1;
            assert_eq!(p.account(), &account("git"));
            match p.invocation() {
                git::Invocation::Git {
                    args,
                    staging,
                    fresh,
                } => {
                    assert_eq!(*staging, [42; 32]);
                    assert!(args.contains(&"http.followRedirects=false".to_owned()));
                    assert!(args.contains(&"https://github.com/example/project.git".to_owned()));
                    assert!(args.contains(&"--no-recurse-submodules".to_owned()));
                    if *fresh {
                        assert!(args.contains(&"--bare".to_owned()));
                    } else {
                        assert!(
                            args.contains(
                                &"refs/heads/feature/demo:refs/rustollama/incoming/feature/demo"
                                    .to_owned()
                            )
                        );
                    }
                }
                git::Invocation::GitHubPullRequest { path } => {
                    assert_eq!(path, "/repos/example/project/pulls/18")
                }
            }
            self.outcome
        }
    }
    #[test]
    fn rejects_urls_injection_and_invalid_branches() {
        for value in [
            "https://evil",
            "a@b",
            "..",
            "a/b",
            "-option",
            "a.git",
            "a%2fb",
        ] {
            assert!(git::Repository::github("owner", value).is_err());
        }
        for value in [
            "-option",
            "HEAD",
            "refs/heads/main",
            "foo..bar",
            "a/.hidden",
            "a.lock",
            "a//b",
            "a:b",
            "a@{1}",
            "a*",
        ] {
            assert!(git::Branch::new(value).is_err());
        }
        assert_eq!(
            target().https_url(),
            "https://github.com/example/project.git"
        );
    }

    #[tokio::test]
    async fn executes_only_exact_reviewed_fetch_once_and_completes_receipt() {
        let p = pool().await;
        let mut b = broker_with(&p).await;
        let repo = target();
        let req = fetch();
        let mut a = access();
        a.operation = c::Operation::Git(req.operation(&repo).unwrap());
        let l = live(&a);
        let host = observation(&a, Some([42; 32]));
        let d = dispatch(&mut b, &a, &l).await;
        let g = d.grant();
        let mut adapter = Adapter {
            calls: 0,
            outcome: c::Outcome::Completed,
        };
        assert_eq!(
            b.execute_git(4, &d, &l, &repo, &req, &host, &mut adapter),
            Ok(c::Outcome::Completed)
        );
        assert!(
            b.execute_git(5, &d, &l, &repo, &req, &host, &mut adapter)
                .is_err()
        );
        assert_eq!(adapter.calls, 1);
        let receipt = b
            .complete_remote(
                6,
                d,
                ev("result"),
                Completion {
                    outcome: c::Outcome::Completed,
                    tokens: None,
                    zero_additional_cost: true,
                    effects_resolved: true,
                },
                &l,
            )
            .await
            .unwrap();
        b.release(&g).await.unwrap();
        assert_eq!(
            b.publish_remote(7, receipt, a.node, &l).unwrap(),
            br#"{"version":1,"action":"git_fetch","status":"completed"}"#
        );
    }

    #[tokio::test]
    async fn wrong_target_staging_account_or_host_proof_never_executes() {
        for case in 0..5 {
            let p = pool().await;
            let mut b = broker_with(&p).await;
            let repo = target();
            let req = fetch();
            let mut a = access();
            a.operation = c::Operation::Git(req.operation(&repo).unwrap());
            let l = live(&a);
            let mut host = observation(&a, Some([42; 32]));
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let mut adapter = Adapter {
                calls: 0,
                outcome: c::Outcome::Completed,
            };
            let wrong_repo = git::Repository::github("example", "other").unwrap();
            match case {
                1 => host.staging = Some([43; 32]),
                2 => host.account = account("other"),
                3 => host.isolated_config = false,
                4 => host.valid_until_ms = 4,
                _ => {}
            }
            assert!(
                b.execute_git(
                    4,
                    &d,
                    &l,
                    if case == 0 { &wrong_repo } else { &repo },
                    &req,
                    &host,
                    &mut adapter
                )
                .is_err()
            );
            assert_eq!(adapter.calls, 0);
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        }
    }

    #[tokio::test]
    async fn clone_pr_and_ambiguous_result_are_typed() {
        for req in [
            git::Request::Clone {
                branch: git::Branch::new("develop").unwrap(),
                staging: [42; 32],
            },
            git::Request::PullRequestRead { number: 18 },
        ] {
            let p = pool().await;
            let mut b = broker_with(&p).await;
            let repo = target();
            let mut a = access();
            a.operation = c::Operation::Git(req.operation(&repo).unwrap());
            let l = live(&a);
            let staging = if matches!(&req, git::Request::Clone { .. }) {
                Some([42; 32])
            } else {
                None
            };
            let host = observation(&a, staging);
            let d = dispatch(&mut b, &a, &l).await;
            let g = d.grant();
            let mut adapter = Adapter {
                calls: 0,
                outcome: c::Outcome::Ambiguous,
            };
            assert_eq!(
                b.execute_git(4, &d, &l, &repo, &req, &host, &mut adapter),
                Ok(c::Outcome::Ambiguous)
            );
            assert_eq!(adapter.calls, 1);
            assert_eq!(b.phase(&g), Some(c::Phase::Unknown));
        }
    }

    #[tokio::test]
    async fn push_is_not_enabled_by_review_alone() {
        let p = pool().await;
        let mut b = broker_with(&p).await;
        let repo = target();
        let req = fetch();
        let mut a = access();
        let mut op = req.operation(&repo).unwrap();
        op.action = c::GitAction::Push;
        op.push_precondition = Some([91; 32]);
        a.operation = c::Operation::Git(op);
        let l = live(&a);
        let host = observation(&a, Some([42; 32]));
        let d = dispatch(&mut b, &a, &l).await;
        let mut adapter = Adapter {
            calls: 0,
            outcome: c::Outcome::Completed,
        };
        assert!(
            b.execute_git(4, &d, &l, &repo, &req, &host, &mut adapter)
                .is_err()
        );
        assert_eq!(adapter.calls, 0);
    }
}

#[cfg(feature = "connector-mcp")]
mod mcp_grant_tests {
    use super::*;
    use ai_domain::{ProjectId,SessionId};
    use ai_tool_broker::{self as t, connectors::{self as co, invocation::{Review,
        dispatcher::{Intent,f01::{Projection,Reservation},mcp::Session}}}};
    use sha2::Sha256;

    fn fixture()->(Reservation,Session,c::CredentialRef,c::Job,c::Node){
        let project=ProjectId::parse("project").unwrap();
        let mut job=access().job;job.scope.project=Some(project.clone());job.revision=[3;32];
        let scope=t::Scope{owner:job.scope.owner.clone(),workspace:job.scope.workspace.clone(),
            project:Some(project),conversation:Some(job.scope.conversation.clone())};
        let binding=co::Binding{key:co::AccountKey{connector:"stripe".into(),account:"acct".into()},
            manifest_sha256:[5;32],target_sha256:[6;32],environment:co::Environment::Test,policy_revision:1};
        let session=Session{binding:binding.clone(),incarnation:[7;32],protocol_revision:"2025-11-25".into()};
        let review=Review{id:1,turn:1,request:t::Request{scope:scope.clone(),action:t::Action::Read,fingerprint:[8;32]},
            deadline_ms:100,schema_sha256:[9;32],arguments_sha256:Sha256::digest(b"{}").into()};
        let intent=Intent{scope:scope.clone(),run:job.run.clone(),
            key:t::toolset::ToolKey{connector:"stripe".into(),account:"acct".into(),name:"list".into(),version:"v1".into()},
            review,target_sha256:[6;32],permission_revision:1,approval_issued_ms:1,approval_expires_ms:80};
        let live=Projection{scope,run:job.run.clone(),session:SessionId::parse("session").unwrap(),binding,
            installation_id:"install".into(),account_id:"account".into(),account_epoch:1,catalog_no:1,
            activation_version:1,exposure_version:1,tool_id:"list".into(),policy_hash:[10;32],
            workspace_revision:Some([3;32]),permission_revision:1,actor_ref:"local".into()};
        let hex="08".repeat(32);
        let r=Reservation{intent,live,call_id:format!("call_{hex}"),idempotency_key:format!("mcp_{hex}"),
            approval_id:format!("approval_{hex}"),created_ms:1,dispatch_ms:2};
        let credential=c::CredentialRef{id:[11;32],generation:1,service:c::Service::Connector,
            account:p::AccountKey{owner:job.scope.owner.clone(),provider:p::ProviderId::parse("stripe").unwrap(),
                account:p::AccountId::parse("acct").unwrap()}};
        (r,session,credential,job,access().node)
    }
    #[test]
    fn exact_mcp_grant_uses_existing_broker_and_blocks_generic_completion(){
        let (r,s,credential,job,node)=fixture();
        let op=c::mcp_adapter::McpOperation::new(&r,&s,&credential,2,1024).unwrap();
        let a=op.access(node,job,c::Limits{max_result_bytes:1024,effect_ms:100},2).unwrap();
        let mut l=live(&a);l.observed_ms=2;l.valid_until_ms=200;
        let mut b=broker();
        let review=b.review(2,a.clone(),&l,ev("mcp_review"),100).unwrap();
        let g=b.issue(3,review,&l,[22;32],true,false).unwrap();
        assert_eq!(g.expires_ms,80);
        let d=b.redeem(4,g,node,&l).unwrap();
        assert_eq!(d.deadline_ms(),80);
        assert!(b.redeem(4,g,node,&l).is_err());
        assert_eq!(b.finish(5,d,result(g),&l),Err(c::Error::Evidence));
        assert_eq!(b.phase(&g),Some(c::Phase::Unknown));
    }
    #[test]
    fn rejects_scope_generation_mutation_and_session_drift(){
        let (r,s,credential,job,node)=fixture();
        let op=c::mcp_adapter::McpOperation::new(&r,&s,&credential,2,1024).unwrap();
        let limits=c::Limits{max_result_bytes:1024,effect_ms:100};
        let mut other=job.clone();other.scope.conversation=ConversationId::parse("other").unwrap();
        assert!(op.access(node,other,limits,2).is_err());
        assert!(op.access(node,job.clone(),limits,80).is_err());
        let mut changed=r.clone();changed.intent.review.request.action=t::Action::Write;
        assert!(c::mcp_adapter::McpOperation::new(&changed,&s,&credential,2,1024).is_err());
        let mut changed=s.clone();changed.binding.key.account="other".into();
        assert!(c::mcp_adapter::McpOperation::new(&r,&changed,&credential,2,1024).is_err());
        let mut a=op.access(node,job,limits,2).unwrap();
        a.credential.generation+=1;
        assert!(broker().review(2,a.clone(),&live(&a),ev("bad"),10).is_err());
    }
    #[test]
    fn fixed_connector_operation_and_mcp_are_distinct(){
        let (r,s,credential,_,_)=fixture();
        let op=c::mcp_adapter::McpOperation::new(&r,&s,&credential,2,1024).unwrap();
        let c::Operation::Connector(mcp)=op.operation() else {panic!("expected MCP")};
        let fixed=c::connector_adapter::Request::new(c::connector_adapter::ReadAction::StripeProduct,[1;32],[2;32]).unwrap().operation();
        assert_ne!(fixed,mcp);
        assert_ne!(fixed.digest(),mcp.digest());
        assert!(fixed.mcp().is_none());
        assert!(mcp.mcp().is_some_and(|o|o.matches_reservation(&r)));
        let mut changed=r.clone();changed.intent.review.arguments_sha256=[99;32];
        let changed=c::mcp_adapter::McpOperation::new(&changed,&s,&credential,2,1024).unwrap();
        assert_ne!(op.digest(),changed.digest());
    }
}
