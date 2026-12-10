#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, OwnerId, WorkspaceId};
use ai_provider_gateway::{AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope};
use ai_provider_gateway::claude::manual::*;
use std::path::PathBuf;

fn evidence(s: &str) -> EvidenceId { EvidenceId::parse(s).unwrap() }
fn target() -> Target {
    let root = if cfg!(windows) { "C:\\fixture" } else { "/fixture" };
    Target::new(PathBuf::from(root).join("claude"), PathBuf::from(root).join("project"),
        "fixture-release".into(), [1; 32], [2; 32]).unwrap()
}
fn verified() -> Verified {
    let owner = OwnerId::parse("owner").unwrap();
    Verified {
        target: target(),
        account: AccountSnapshot {
            key: AccountKey { owner: owner.clone(), provider: ProviderId::parse("claude").unwrap(),
                account: AccountId::parse("account").unwrap() },
            scope: Scope { owner, workspace: WorkspaceId::parse("workspace").unwrap(),
                project: None, conversation: ConversationId::parse("chat").unwrap() },
            billing: Billing::Subscription, state: AccountState::Active, valid_until_ms: 100,
        },
        official_binary: evidence("binary"), permitted_interactive_use: evidence("terms"),
        subscription_no_extra_charge: evidence("billing"), effective_config_review: evidence("config"),
        workspace_review: evidence("workspace"), observed_at_ms: 1, valid_until_ms: 80,
    }
}
fn gate() -> Gate { Gate::new(EpochId::parse("epoch").unwrap(), 1) }
fn preview(g: &mut Gate, v: &Verified) -> Review {
    g.preview(AttemptId::parse("attempt").unwrap(), v.clone(), 20, 2).unwrap()
}
fn confirm(g: &mut Gate, r: &Review, v: &Verified) -> Handoff {
    g.confirm(Confirmation { review: r.clone(), evidence: evidence("confirm") }, v, 3).unwrap()
}
fn process() -> ProcessRef { ProcessRef { pid: 7, start_identity: 10 } }
fn spawn(g: &mut Gate, r: &Review, v: &Verified) {
    g.spawned(SpawnProof { review: r.clone(), process: process(), observed_target: v.target.clone(),
        evidence: evidence("spawn") }, v, 4).unwrap();
}
fn release(r: &Review) -> ReleaseProof {
    ReleaseProof { review: r.clone(), process: Some(process()), end: End::ProcessTreeReleased,
        evidence: evidence("release"), reconciliation: None }
}
#[test]
fn rejects_api_unknown_and_unreviewed_evidence() {
    let mut g = gate();
    let mut v = verified();
    for billing in [Billing::Api, Billing::Unknown, Billing::Local] {
        v.account.billing = billing;
        assert_eq!(g.preview(AttemptId::parse("attempt").unwrap(), v.clone(), 20, 2), Err(Error::Billing));
    }
    v = verified(); v.effective_config_review = v.official_binary.clone();
    assert_eq!(g.preview(AttemptId::parse("attempt").unwrap(), v, 20, 2), Err(Error::MissingEvidence));
}
#[test]
fn paths_and_missing_hashes_rejected() {
    assert_eq!(Target::new("claude".into(), target().workspace().into(), "v1".into(), [1;32], [2;32]),
        Err(Error::InvalidPath));
    assert_eq!(Target::new(target().executable().into(), target().workspace().into(), "v1".into(), [0;32], [2;32]),
        Err(Error::MissingEvidence));
}
#[test]
fn human_handoff_has_no_args_or_structured_capabilities() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    let h = confirm(&mut g, &r, &v);
    assert_eq!(h.target(), &v.target); assert_eq!(h.scope(), &v.account.scope);
    assert!(h.args().is_empty()); spawn(&mut g, &r, &v);
    let ui = g.presentation(); assert_eq!(ui.phase, Phase::Interactive);
    assert!(ui.human_terminal_only && ui.native_permissions_only);
    assert!(!ui.quota_available && !ui.structured_events_available &&
        !ui.automatic_resume_available && !ui.compaction_control_available);
}
#[test]
fn exact_review_expiry_account_and_epoch() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    let c = Confirmation { review: r.clone(), evidence: evidence("confirm") };
    let mut different = v.clone(); different.account.key.account = AccountId::parse("other").unwrap();
    assert_eq!(g.confirm(c.clone(), &different, 3), Err(Error::Identity));
    let mut other = Gate::new(EpochId::parse("other").unwrap(), 1);
    assert_eq!(other.confirm(c.clone(), &v, 3), Err(Error::Sequence));
    assert_eq!(g.confirm(c, &v, 20), Err(Error::Expired));
}
#[test]
fn one_handoff_and_replay_rejected_after_release() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v); spawn(&mut g, &r, &v);
    let c = Confirmation { review: r.clone(), evidence: evidence("confirm") };
    assert_eq!(g.confirm(c.clone(), &v, 5), Err(Error::Busy));
    g.release(&release(&r), 6).unwrap();
    assert_eq!(g.confirm(c, &v, 7), Err(Error::Sequence));
}
#[test]
fn drift_after_spawn_retains_process_until_exact_release() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    let mut drift = v.clone(); drift.account.state = AccountState::Revoked;
    assert_eq!(g.spawned(SpawnProof { review: r.clone(), process: process(),
        observed_target: v.target.clone(), evidence: evidence("spawn") }, &drift, 4), Err(Error::Identity));
    assert_eq!(g.phase(), Phase::StopRequired);
    let mut wrong = release(&r); wrong.process.as_mut().unwrap().start_identity = 11;
    assert_eq!(g.release(&wrong, 5), Err(Error::Correlation));
    g.release(&release(&r), 6).unwrap(); assert_eq!(g.phase(), Phase::Idle);
}
#[test]
fn lost_spawn_requires_independent_reconciliation() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v); g.lost(&r).unwrap();
    let mut p = release(&r);
    assert_eq!(g.release(&p, 4), Err(Error::Uncertain));
    p.reconciliation = Some(p.evidence.clone());
    assert_eq!(g.release(&p, 5), Err(Error::MissingEvidence));
    p.reconciliation = Some(evidence("reconcile"));
    g.release(&p, 6).unwrap(); assert_eq!(g.phase(), Phase::Idle);
}
#[test]
fn expiry_requests_stop_but_not_completion() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v); spawn(&mut g, &r, &v);
    assert_eq!(g.revalidate(&v, 80), Err(Error::Identity));
    assert_eq!(g.phase(), Phase::StopRequired);
    let p = ReleaseProof { review: r.clone(), process: None, end: End::NoSpawn,
        evidence: evidence("no-spawn"), reconciliation: None };
    assert_eq!(g.release(&p, 81), Err(Error::Correlation));
    g.release(&release(&r), 82).unwrap();
}
#[test]
fn clock_regression_quarantines_active_attempt() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v); spawn(&mut g, &r, &v);
    assert_eq!(g.revalidate(&v, 3), Err(Error::Clock)); assert_eq!(g.phase(), Phase::Uncertain);
    assert_eq!(g.release(&release(&r), 5), Err(Error::Uncertain));
}
#[test]
fn stop_before_spawn_needs_absence_evidence() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v); g.request_stop(&r).unwrap();
    let p = ReleaseProof { review: r, process: None, end: End::NoSpawn,
        evidence: evidence("absence"), reconciliation: None };
    g.release(&p, 4).unwrap(); assert_eq!(g.phase(), Phase::Idle);
}

#[test]
fn forged_replaced_and_withdrawn_previews_cannot_launch() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    let mut forged = r.clone(); forged.attempt = AttemptId::parse("forged").unwrap();
    let c = |review: Review| Confirmation { review, evidence: evidence("confirm") };
    assert_eq!(g.confirm(c(forged), &v, 3), Err(Error::Correlation));
    let fresh = g.preview(AttemptId::parse("fresh").unwrap(), v.clone(), 20, 3).unwrap();
    assert_eq!(g.confirm(c(r), &v, 3), Err(Error::Correlation));
    g.withdraw(&fresh).unwrap();
    assert_eq!(g.confirm(c(fresh), &v, 4), Err(Error::Sequence));
}
#[test]
fn clock_regression_invalidates_preview_before_launch() {
    let mut g = gate(); let v = verified(); let r = preview(&mut g, &v);
    let c = Confirmation { review: r, evidence: evidence("confirm") };
    assert_eq!(g.confirm(c.clone(), &v, 1), Err(Error::Clock));
    assert_eq!(g.confirm(c, &v, 3), Err(Error::Correlation));
}
