#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, OwnerId, WorkspaceId};
use ai_provider_gateway::claude::manual::*;
use ai_provider_gateway::{
    AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope,
};
use std::path::PathBuf;

fn evidence(s: &str) -> EvidenceId {
    EvidenceId::parse(s).unwrap()
}
fn target() -> Target {
    let root = if cfg!(windows) {
        "C:\\fixture"
    } else {
        "/fixture"
    };
    Target::new(
        PathBuf::from(root).join("claude"),
        PathBuf::from(root).join("project"),
        "fixture-release".into(),
        [1; 32],
        [2; 32],
    )
    .unwrap()
}
fn verified() -> Verified {
    let owner = OwnerId::parse("owner").unwrap();
    Verified {
        target: target(),
        account: AccountSnapshot {
            key: AccountKey {
                owner: owner.clone(),
                provider: ProviderId::parse("claude").unwrap(),
                account: AccountId::parse("account").unwrap(),
            },
            scope: Scope {
                owner,
                workspace: WorkspaceId::parse("workspace").unwrap(),
                project: None,
                conversation: ConversationId::parse("chat").unwrap(),
            },
            billing: Billing::Subscription,
            state: AccountState::Active,
            valid_until_ms: 100,
        },
        official_binary: evidence("binary"),
        permitted_interactive_use: evidence("terms"),
        subscription_no_extra_charge: evidence("billing"),
        effective_config_review: evidence("config"),
        workspace_review: evidence("workspace"),
        observed_at_ms: 1,
        valid_until_ms: 80,
    }
}
fn gate() -> Gate {
    Gate::new(EpochId::parse("epoch").unwrap(), 1)
}
fn preview(g: &mut Gate, v: &Verified) -> Review {
    g.preview(AttemptId::parse("attempt").unwrap(), v.clone(), 20, 2)
        .unwrap()
}
fn confirm(g: &mut Gate, r: &Review, v: &Verified) -> Handoff {
    g.confirm(
        Confirmation {
            review: r.clone(),
            evidence: evidence("confirm"),
        },
        v,
        3,
    )
    .unwrap()
}
fn process() -> ProcessRef {
    ProcessRef {
        pid: 7,
        start_identity: 10,
    }
}
fn spawn(g: &mut Gate, r: &Review, v: &Verified) {
    g.spawned(
        SpawnProof {
            review: r.clone(),
            process: process(),
            observed_target: v.target.clone(),
            evidence: evidence("spawn"),
        },
        v,
        4,
    )
    .unwrap();
}
fn release(r: &Review) -> ReleaseProof {
    ReleaseProof {
        review: r.clone(),
        process: Some(process()),
        end: End::ProcessTreeReleased,
        evidence: evidence("release"),
        reconciliation: None,
    }
}
#[test]
fn rejects_api_unknown_and_unreviewed_evidence() {
    let mut g = gate();
    let mut v = verified();
    for billing in [Billing::Api, Billing::Unknown, Billing::Local] {
        v.account.billing = billing;
        assert_eq!(
            g.preview(AttemptId::parse("attempt").unwrap(), v.clone(), 20, 2),
            Err(Error::Billing)
        );
    }
    v = verified();
    v.effective_config_review = v.official_binary.clone();
    assert_eq!(
        g.preview(AttemptId::parse("attempt").unwrap(), v, 20, 2),
        Err(Error::MissingEvidence)
    );
}
#[test]
fn paths_and_missing_hashes_rejected() {
    assert_eq!(
        Target::new(
            "claude".into(),
            target().workspace().into(),
            "v1".into(),
            [1; 32],
            [2; 32]
        ),
        Err(Error::InvalidPath)
    );
    assert_eq!(
        Target::new(
            target().executable().into(),
            target().workspace().into(),
            "v1".into(),
            [0; 32],
            [2; 32]
        ),
        Err(Error::MissingEvidence)
    );
}
#[test]
fn human_handoff_has_no_args_or_structured_capabilities() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    let h = confirm(&mut g, &r, &v);
    assert_eq!(h.target(), &v.target);
    assert_eq!(h.scope(), &v.account.scope);
    assert!(h.args().is_empty());
    spawn(&mut g, &r, &v);
    let ui = g.presentation();
    assert_eq!(ui.phase, Phase::Interactive);
    assert!(ui.human_terminal_only && ui.native_permissions_only);
    assert!(
        !ui.quota_available
            && !ui.structured_events_available
            && !ui.automatic_resume_available
            && !ui.compaction_control_available
    );
}
#[test]
fn exact_review_expiry_account_and_epoch() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    let c = Confirmation {
        review: r.clone(),
        evidence: evidence("confirm"),
    };
    let mut different = v.clone();
    different.account.key.account = AccountId::parse("other").unwrap();
    assert_eq!(g.confirm(c.clone(), &different, 3), Err(Error::Identity));
    let mut other = Gate::new(EpochId::parse("other").unwrap(), 1);
    assert_eq!(other.confirm(c.clone(), &v, 3), Err(Error::Sequence));
    assert_eq!(g.confirm(c, &v, 20), Err(Error::Expired));
}
#[test]
fn one_handoff_and_replay_rejected_after_release() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    spawn(&mut g, &r, &v);
    let c = Confirmation {
        review: r.clone(),
        evidence: evidence("confirm"),
    };
    assert_eq!(g.confirm(c.clone(), &v, 5), Err(Error::Busy));
    g.release(&release(&r), 6).unwrap();
    assert_eq!(g.confirm(c, &v, 7), Err(Error::Sequence));
}
#[test]
fn drift_after_spawn_retains_process_until_exact_release() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    let mut drift = v.clone();
    drift.account.state = AccountState::Revoked;
    assert_eq!(
        g.spawned(
            SpawnProof {
                review: r.clone(),
                process: process(),
                observed_target: v.target.clone(),
                evidence: evidence("spawn")
            },
            &drift,
            4
        ),
        Err(Error::Identity)
    );
    assert_eq!(g.phase(), Phase::StopRequired);
    let mut wrong = release(&r);
    wrong.process.as_mut().unwrap().start_identity = 11;
    assert_eq!(g.release(&wrong, 5), Err(Error::Correlation));
    g.release(&release(&r), 6).unwrap();
    assert_eq!(g.phase(), Phase::Idle);
}
#[test]
fn lost_spawn_requires_independent_reconciliation() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    g.lost(&r).unwrap();
    let mut p = release(&r);
    assert_eq!(g.release(&p, 4), Err(Error::Uncertain));
    p.reconciliation = Some(p.evidence.clone());
    assert_eq!(g.release(&p, 5), Err(Error::MissingEvidence));
    p.reconciliation = Some(evidence("reconcile"));
    g.release(&p, 6).unwrap();
    assert_eq!(g.phase(), Phase::Idle);
}
#[test]
fn expiry_requests_stop_but_not_completion() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    spawn(&mut g, &r, &v);
    assert_eq!(g.revalidate(&v, 80), Err(Error::Identity));
    assert_eq!(g.phase(), Phase::StopRequired);
    let p = ReleaseProof {
        review: r.clone(),
        process: None,
        end: End::NoSpawn,
        evidence: evidence("no-spawn"),
        reconciliation: None,
    };
    assert_eq!(g.release(&p, 81), Err(Error::Correlation));
    g.release(&release(&r), 82).unwrap();
}
#[test]
fn clock_regression_quarantines_active_attempt() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    spawn(&mut g, &r, &v);
    assert_eq!(g.revalidate(&v, 3), Err(Error::Clock));
    assert_eq!(g.phase(), Phase::Uncertain);
    assert_eq!(g.release(&release(&r), 5), Err(Error::Uncertain));
}
#[test]
fn stop_before_spawn_needs_absence_evidence() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    confirm(&mut g, &r, &v);
    g.request_stop(&r).unwrap();
    let p = ReleaseProof {
        review: r,
        process: None,
        end: End::NoSpawn,
        evidence: evidence("absence"),
        reconciliation: None,
    };
    g.release(&p, 4).unwrap();
    assert_eq!(g.phase(), Phase::Idle);
}

#[test]
fn forged_replaced_and_withdrawn_previews_cannot_launch() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    let mut forged = r.clone();
    forged.attempt = AttemptId::parse("forged").unwrap();
    let c = |review: Review| Confirmation {
        review,
        evidence: evidence("confirm"),
    };
    assert_eq!(g.confirm(c(forged), &v, 3), Err(Error::Correlation));
    let fresh = g
        .preview(AttemptId::parse("fresh").unwrap(), v.clone(), 20, 3)
        .unwrap();
    assert_eq!(g.confirm(c(r), &v, 3), Err(Error::Correlation));
    g.withdraw(&fresh).unwrap();
    assert_eq!(g.confirm(c(fresh), &v, 4), Err(Error::Sequence));
}
#[test]
fn clock_regression_invalidates_preview_before_launch() {
    let mut g = gate();
    let v = verified();
    let r = preview(&mut g, &v);
    let c = Confirmation {
        review: r,
        evidence: evidence("confirm"),
    };
    assert_eq!(g.confirm(c.clone(), &v, 1), Err(Error::Clock));
    assert_eq!(g.confirm(c, &v, 3), Err(Error::Correlation));
}

mod supervisor_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::supervisor as s;
    use std::{cell::RefCell, rc::Rc};
    struct Shared {
        isolation: s::Isolation,
        launches: usize,
        stops: usize,
        lost_launch: bool,
        lost_stop: bool,
        observation: s::Observation,
        last: Option<Review>,
    }
    struct Host(Rc<RefCell<Shared>>);
    impl s::Host for Host {
        fn inspect(&mut self, _: &Verified) -> Result<s::Isolation, s::BackendError> {
            Ok(self.0.borrow().isolation.clone())
        }
        fn launch(&mut self, h: &Handoff, _: &s::Isolation) -> Result<s::Launch, s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.launches += 1;
            x.last = Some(h.review().clone());
            if x.lost_launch {
                return Err(s::BackendError::UnknownEffect);
            }
            Ok(s::Launch::Spawned(SpawnProof {
                review: h.review().clone(),
                process: process(),
                observed_target: h.target().clone(),
                evidence: evidence("spawn"),
            }))
        }
        fn observe(&mut self, _: &Review) -> Result<s::Observation, s::BackendError> {
            Ok(self.0.borrow().observation.clone())
        }
        fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.stops += 1;
            if x.lost_stop {
                Err(s::BackendError::UnknownEffect)
            } else {
                Ok(())
            }
        }
    }
    fn setup() -> (s::Supervisor<Host>, Rc<RefCell<Shared>>) {
        let shared = Rc::new(RefCell::new(Shared {
            isolation: s::Isolation {
                verified: verified(),
                native_login_only: true,
                no_transcript_retention: true,
                no_model_input: true,
                no_shell_or_headless: true,
                isolated_account_config: true,
                process_tree_contained: true,
                evidence: evidence("isolation"),
            },
            launches: 0,
            stops: 0,
            lost_launch: false,
            lost_stop: false,
            observation: s::Observation::Alive(process()),
            last: None,
        }));
        (
            s::Supervisor::new(
                Host(Rc::clone(&shared)),
                EpochId::parse("epoch").unwrap(),
                1,
            ),
            shared,
        )
    }
    fn preview(sup: &mut s::Supervisor<Host>) -> s::Preview {
        sup.preview(AttemptId::parse("attempt").unwrap(), verified(), 20, 2)
            .unwrap()
    }
    #[test]
    fn denies_recorded_terminal_or_uncontained_process() {
        let (mut sup, h) = setup();
        h.borrow_mut().isolation.no_transcript_retention = false;
        assert_eq!(
            sup.preview(AttemptId::parse("attempt").unwrap(), verified(), 20, 2),
            Err(s::Error::Isolation)
        );
        h.borrow_mut().isolation.no_transcript_retention = true;
        h.borrow_mut().isolation.process_tree_contained = false;
        assert_eq!(
            sup.preview(AttemptId::parse("attempt").unwrap(), verified(), 20, 2),
            Err(s::Error::Isolation)
        );
        assert_eq!(h.borrow().launches, 0);
    }
    #[test]
    fn review_drift_prevents_spawn() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        h.borrow_mut().isolation.isolated_account_config = false;
        assert_eq!(
            sup.launch(&p, evidence("confirm"), 3),
            Err(s::Error::Isolation)
        );
        assert_eq!(h.borrow().launches, 0);
    }
    #[test]
    fn child_exit_retains_slot_until_tree_release() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        sup.launch(&p, evidence("confirm"), 3).unwrap();
        assert!(sup.status().can_accept_human_input);
        h.borrow_mut().observation = s::Observation::DirectChildExited(process());
        let status = sup.tick(4).unwrap();
        assert!(status.direct_child_exited);
        assert!(!status.can_accept_human_input);
        assert_eq!(h.borrow().stops, 1);
        assert_eq!(
            sup.preview(AttemptId::parse("new").unwrap(), verified(), 20, 5),
            Err(s::Error::Busy)
        );
        h.borrow_mut().observation = s::Observation::Released(release(&p.review));
        assert_eq!(sup.tick(6).unwrap().phase, Phase::Idle);
    }
    #[test]
    fn unknown_stop_never_replayed_and_needs_reconciliation() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        sup.launch(&p, evidence("confirm"), 3).unwrap();
        h.borrow_mut().lost_stop = true;
        assert_eq!(sup.stop(&p, 4), Err(s::Error::Uncertain));
        sup.stop(&p, 5).unwrap();
        assert_eq!(h.borrow().stops, 1);
        h.borrow_mut().observation = s::Observation::Released(release(&p.review));
        assert!(sup.tick(6).is_err());
        let mut proof = release(&p.review);
        proof.reconciliation = Some(evidence("reconcile"));
        h.borrow_mut().observation = s::Observation::Released(proof);
        assert_eq!(sup.tick(7).unwrap().phase, Phase::Idle);
    }
    #[test]
    fn lost_launch_cannot_repeat_or_adopt_pid() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        h.borrow_mut().lost_launch = true;
        assert_eq!(
            sup.launch(&p, evidence("confirm"), 3),
            Err(s::Error::Uncertain)
        );
        assert_eq!(sup.launch(&p, evidence("confirm"), 4), Err(s::Error::Busy));
        assert!(sup.tick(5).is_err());
        assert_eq!(h.borrow().launches, 1);
        let mut proof = release(&p.review);
        proof.reconciliation = Some(evidence("reconcile"));
        h.borrow_mut().observation = s::Observation::Released(proof);
        assert_eq!(sup.tick(6).unwrap().phase, Phase::Idle);
    }
    #[test]
    fn live_revocation_blocks_input_and_requests_stop() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        sup.launch(&p, evidence("confirm"), 3).unwrap();
        h.borrow_mut().isolation.verified.account.state = AccountState::Revoked;
        assert_eq!(sup.tick(4).unwrap().phase, Phase::StopRequired);
        assert!(!sup.status().can_accept_human_input);
        sup.tick(5).unwrap();
        assert_eq!(h.borrow().stops, 1);
    }
    #[test]
    fn foreign_process_observation_quarantines() {
        let (mut sup, h) = setup();
        let p = preview(&mut sup);
        sup.launch(&p, evidence("confirm"), 3).unwrap();
        h.borrow_mut().observation = s::Observation::Alive(ProcessRef {
            pid: 7,
            start_identity: 11,
        });
        assert_eq!(sup.tick(4), Err(s::Error::Correlation));
        assert_eq!(sup.status().phase, Phase::Uncertain);
    }
}

mod native_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{journal as j, native as n};
    use std::{fs, path::Path};
    fn directory(root: &Path, name: &str) -> PathBuf {
        let path = root.join(name);
        fs::create_dir(&path).unwrap();
        fs::canonicalize(path).unwrap()
    }
    fn profile(root: &Path, name: &str, key: AccountKey) -> n::Profile {
        let home = directory(root, name);
        let config = directory(&home, "config");
        let temp = directory(&home, "temp");
        n::Profile::new(key, &home, &config, &temp).unwrap()
    }
    fn local() -> (tempfile::TempDir, Verified, n::Profiles) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let exe = root.join(if cfg!(windows) {
            "fixture.exe"
        } else {
            "fixture"
        });
        fs::write(&exe, b"not a real executable").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let exe = fs::canonicalize(exe).unwrap();
        let cwd = directory(&root, "workspace");
        let mut v = verified();
        v.target = Target::new(
            exe.clone(),
            cwd,
            "fixture-release".into(),
            n::binary_sha256(&exe).unwrap(),
            [2; 32],
        )
        .unwrap();
        let mut profiles = n::Profiles::new();
        profiles
            .register(profile(&root, "account-a", v.account.key.clone()))
            .unwrap();
        (dir, v, profiles)
    }
    #[test]
    fn preflight_reads_binary_and_constructs_only_path_environment() {
        let (_dir, v, profiles) = local();
        let p = n::Prepared::verify(&v, &profiles, 10).unwrap();
        assert_eq!(p.account(), &v.account.key);
        assert!(p.args().is_empty());
        assert_eq!(p.executable(), v.target.executable());
        let env = p.environment();
        assert!(env.iter().any(|(k, _)| *k == "CLAUDE_CONFIG_DIR"));
        assert!(
            !env.iter()
                .any(|(k, _)| k.contains("API") || k.contains("TOKEN") || *k == "PATH")
        );
        p.revalidate(&v, &profiles, 11).unwrap();
        fs::write(p.executable(), b"changed").unwrap();
        assert_eq!(p.revalidate(&v, &profiles, 12), Err(n::Error::Changed));
    }
    #[test]
    fn other_account_and_expiry_do_not_select_profile() {
        let (_dir, mut v, profiles) = local();
        assert!(matches!(
            n::Prepared::verify(&v, &profiles, 80),
            Err(n::Error::Account)
        ));
        v.account.key.account = AccountId::parse("other").unwrap();
        assert!(matches!(
            n::Prepared::verify(&v, &profiles, 10),
            Err(n::Error::Account)
        ));
    }
    #[test]
    fn profile_overlap_is_denied_even_for_different_accounts() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let home = directory(&root, "home");
        let config = directory(&home, "config");
        let temp = directory(&home, "temp");
        let mut profiles = n::Profiles::new();
        let mut key = verified().account.key;
        profiles
            .register(n::Profile::new(key.clone(), &home, &config, &temp).unwrap())
            .unwrap();
        key.account = AccountId::parse("second").unwrap();
        assert_eq!(
            profiles.register(n::Profile::new(key, &home, &config, &temp).unwrap()),
            Err(n::Error::Overlap)
        );
    }
    #[test]
    fn profile_config_and_temp_cannot_overlap() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let home = directory(&root, "home");
        let config = directory(&home, "config");
        assert!(matches!(
            n::Profile::new(verified().account.key, &home, &config, &config),
            Err(n::Error::Overlap)
        ));
    }
    #[test]
    fn journal_retains_marker_after_drop_and_requires_reconciliation() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        {
            let mut j = j::Journal::open(&root).unwrap();
            j.reserve(&r).unwrap();
            assert!(j.pending().unwrap());
            assert!(matches!(j::Journal::open(&root), Err(j::Error::Busy)));
        }
        let mut j = j::Journal::open(&root).unwrap();
        assert_eq!(j.reserve(&r), Err(j::Error::Pending));
        let mut proof = release(&r);
        assert_eq!(j.clear_after_release(&proof), Err(j::Error::Reconciliation));
        proof.reconciliation = Some(evidence("recovery"));
        j.clear_after_release(&proof).unwrap();
        assert!(!j.pending().unwrap());
    }
    #[test]
    fn journal_rejects_mismatched_review_and_corrupt_marker() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        let mut j = j::Journal::open(&root).unwrap();
        j.reserve(&r).unwrap();
        let mut other = release(&r);
        other.review.serial += 1;
        other.reconciliation = Some(evidence("recovery"));
        assert_eq!(j.clear_after_release(&other), Err(j::Error::Correlation));
        fs::write(root.join("claude-manual.pending"), b"partial").unwrap();
        assert_eq!(j.pending(), Err(j::Error::Corrupt));
        assert_eq!(j.clear_after_release(&release(&r)), Err(j::Error::Corrupt));
    }
    #[test]
    fn journal_clean_release_and_no_plaintext_account() {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        let mut j = j::Journal::open(&root).unwrap();
        j.reserve(&r).unwrap();
        let bytes = fs::read(root.join("claude-manual.pending")).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains(v.account.key.account.as_str()));
        j.clear_after_release(&release(&r)).unwrap();
        assert!(!j.pending().unwrap());
    }
    #[cfg(unix)]
    #[test]
    fn executable_symlink_is_rejected() {
        let (dir, v, _) = local();
        let alias = fs::canonicalize(dir.path()).unwrap().join("alias");
        std::os::unix::fs::symlink(v.target.executable(), &alias).unwrap();
        assert_eq!(n::binary_sha256(&alias), Err(n::Error::Path));
    }
}

mod durable_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{
        host as nh, journal as j, native as n, supervisor as sup,
    };
    use std::{cell::RefCell, fs, path::Path, rc::Rc};
    struct Shared {
        launches: usize,
        stops: usize,
        observation: sup::Observation,
        root: PathBuf,
        contained: bool,
    }
    struct Backend(Rc<RefCell<Shared>>);
    fn isolation(v: &Verified, contained: bool) -> sup::Isolation {
        sup::Isolation {
            verified: v.clone(),
            native_login_only: true,
            no_transcript_retention: true,
            no_model_input: true,
            no_shell_or_headless: true,
            isolated_account_config: true,
            process_tree_contained: contained,
            evidence: evidence("isolation"),
        }
    }
    impl sup::Host for Backend {
        fn inspect(&mut self, v: &Verified) -> Result<sup::Isolation, sup::BackendError> {
            Ok(isolation(v, self.0.borrow().contained))
        }
        fn launch(
            &mut self,
            h: &Handoff,
            _: &sup::Isolation,
        ) -> Result<sup::Launch, sup::BackendError> {
            let mut s = self.0.borrow_mut();
            assert!(s.root.join("claude-manual.pending").is_file());
            s.launches += 1;
            Ok(sup::Launch::Spawned(SpawnProof {
                review: h.review().clone(),
                process: process(),
                observed_target: h.target().clone(),
                evidence: evidence("spawn"),
            }))
        }
        fn observe(&mut self, _: &Review) -> Result<sup::Observation, sup::BackendError> {
            Ok(self.0.borrow().observation.clone())
        }
        fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), sup::BackendError> {
            self.0.borrow_mut().stops += 1;
            Ok(())
        }
    }
    impl nh::Platform for Backend {
        fn now_ms(&self) -> u64 {
            3
        }
        fn attest(
            &mut self,
            _: &n::Prepared,
            v: &Verified,
        ) -> Result<sup::Isolation, sup::BackendError> {
            sup::Host::inspect(self, v)
        }
        fn start(
            &mut self,
            p: &n::Prepared,
            h: &Handoff,
            i: &sup::Isolation,
        ) -> Result<sup::Launch, sup::BackendError> {
            assert!(p.args().is_empty());
            assert_eq!(p.target(), h.target());
            sup::Host::launch(self, h, i)
        }
        fn observe(&mut self, r: &Review) -> Result<sup::Observation, sup::BackendError> {
            sup::Host::observe(self, r)
        }
        fn stop(&mut self, r: &Review, p: Option<&ProcessRef>) -> Result<(), sup::BackendError> {
            sup::Host::stop(self, r, p)
        }
    }
    fn setup() -> (tempfile::TempDir, Rc<RefCell<Shared>>) {
        let dir = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(dir.path()).unwrap();
        (
            dir,
            Rc::new(RefCell::new(Shared {
                launches: 0,
                stops: 0,
                observation: sup::Observation::Alive(process()),
                root,
                contained: true,
            })),
        )
    }
    fn durable(s: Rc<RefCell<Shared>>, epoch: &str) -> sup::Supervisor<Backend> {
        let journal = j::Journal::open(&s.borrow().root).unwrap();
        sup::Supervisor::durable(Backend(s), EpochId::parse(epoch).unwrap(), 1, journal).unwrap()
    }
    fn prepare<H: sup::Host>(s: &mut sup::Supervisor<H>, v: Verified) -> sup::Preview {
        s.preview(AttemptId::parse("attempt").unwrap(), v, 20, 2)
            .unwrap()
    }
    #[test]
    fn reserve_precedes_effect_and_release_follows_tree_proof() {
        let (_dir, h) = setup();
        let mut s = durable(h.clone(), "epoch");
        let p = prepare(&mut s, verified());
        s.launch(&p, evidence("confirm"), 3).unwrap();
        assert_eq!(h.borrow().launches, 1);
        assert!(s.status().durable);
        h.borrow_mut().observation = sup::Observation::DirectChildExited(process());
        s.tick(4).unwrap();
        assert!(h.borrow().root.join("claude-manual.pending").exists());
        h.borrow_mut().observation = sup::Observation::Released(release(&p.review));
        s.tick(5).unwrap();
        assert!(!h.borrow().root.join("claude-manual.pending").exists());
    }
    #[test]
    fn restart_requires_exact_release_and_reconciliation() {
        let (_dir, h) = setup();
        let p = {
            let mut s = durable(h.clone(), "epoch");
            let p = prepare(&mut s, verified());
            s.launch(&p, evidence("confirm"), 3).unwrap();
            p
        };
        let mut s = durable(h.clone(), "new-epoch");
        assert!(s.status().recovery_required);
        assert_eq!(
            s.preview(AttemptId::parse("new").unwrap(), verified(), 20, 2),
            Err(sup::Error::RecoveryRequired)
        );
        assert_eq!(s.recover(&p.review, 3), Err(sup::Error::Uncertain));
        let mut wrong = p.review.clone();
        wrong.serial += 1;
        assert_eq!(s.recover(&wrong, 4), Err(sup::Error::Correlation));
        h.borrow_mut().observation = sup::Observation::Released(release(&p.review));
        assert_eq!(s.recover(&p.review, 5), Err(sup::Error::Correlation));
        let mut proof = release(&p.review);
        proof.reconciliation = Some(evidence("recovery"));
        h.borrow_mut().observation = sup::Observation::Released(proof);
        s.recover(&p.review, 6).unwrap();
        assert_eq!(s.status().phase, Phase::Idle);
        assert_eq!(h.borrow().launches, 1);
    }
    #[test]
    fn corrupt_marker_blocks_open() {
        let (_dir, h) = setup();
        fs::write(h.borrow().root.join("claude-manual.pending"), b"partial").unwrap();
        let journal = j::Journal::open(&h.borrow().root).unwrap();
        assert!(matches!(
            sup::Supervisor::durable(
                Backend(h.clone()),
                EpochId::parse("epoch").unwrap(),
                1,
                journal
            ),
            Err(sup::Error::Journal(j::Error::Corrupt))
        ));
        assert_eq!(h.borrow().launches, 0);
    }
    #[test]
    fn missing_marker_blocks_input_and_requests_stop() {
        let (_dir, h) = setup();
        let mut s = durable(h.clone(), "epoch");
        let p = prepare(&mut s, verified());
        s.launch(&p, evidence("confirm"), 3).unwrap();
        fs::remove_file(h.borrow().root.join("claude-manual.pending")).unwrap();
        assert_eq!(s.tick(4), Err(sup::Error::RecoveryRequired));
        assert!(!s.status().can_accept_human_input);
        assert_eq!(h.borrow().stops, 1);
    }
    #[test]
    fn marker_inserted_after_preview_prevents_effect() {
        let (_dir, h) = setup();
        let mut s = durable(h.clone(), "epoch");
        let p = prepare(&mut s, verified());
        fs::write(h.borrow().root.join("claude-manual.pending"), b"partial").unwrap();
        assert!(s.launch(&p, evidence("confirm"), 3).is_err());
        assert_eq!(h.borrow().launches, 0);
    }
    fn directory(root: &Path, name: &str) -> PathBuf {
        let p = root.join(name);
        fs::create_dir(&p).unwrap();
        fs::canonicalize(p).unwrap()
    }
    fn native_fixture(root: &Path) -> (Verified, n::Profiles) {
        let exe = root.join(if cfg!(windows) {
            "fixture.exe"
        } else {
            "fixture"
        });
        fs::write(&exe, b"fixture not executable code").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let exe = fs::canonicalize(exe).unwrap();
        let cwd = directory(root, "workspace");
        let home = directory(root, "profile");
        let config = directory(&home, "config");
        let temp = directory(&home, "temp");
        let mut v = verified();
        v.target = Target::new(
            exe.clone(),
            cwd,
            "fixture-release".into(),
            n::binary_sha256(&exe).unwrap(),
            [2; 32],
        )
        .unwrap();
        let mut profiles = n::Profiles::new();
        profiles
            .register(n::Profile::new(v.account.key.clone(), &home, &config, &temp).unwrap())
            .unwrap();
        (v, profiles)
    }
    #[test]
    fn preflight_and_platform_are_composed_with_durable_supervisor() {
        let (_dir, h) = setup();
        let (v, profiles) = native_fixture(&h.borrow().root);
        let journal = j::Journal::open(&h.borrow().root).unwrap();
        let host = nh::PreparedHost::new(Backend(h.clone()), profiles);
        let mut s =
            sup::Supervisor::durable(host, EpochId::parse("epoch").unwrap(), 1, journal).unwrap();
        let p = prepare(&mut s, v);
        s.launch(&p, evidence("confirm"), 3).unwrap();
        assert_eq!(h.borrow().launches, 1);
    }
    #[test]
    fn changed_binary_prevents_native_effect() {
        let (_dir, h) = setup();
        let (v, profiles) = native_fixture(&h.borrow().root);
        let path = v.target.executable().to_owned();
        let journal = j::Journal::open(&h.borrow().root).unwrap();
        let host = nh::PreparedHost::new(Backend(h.clone()), profiles);
        let mut s =
            sup::Supervisor::durable(host, EpochId::parse("epoch").unwrap(), 1, journal).unwrap();
        let p = prepare(&mut s, v);
        fs::write(path, b"tampered").unwrap();
        assert!(s.launch(&p, evidence("confirm"), 3).is_err());
        assert_eq!(h.borrow().launches, 0);
        assert!(!h.borrow().root.join("claude-manual.pending").exists());
    }
    #[test]
    fn missing_containment_prevents_native_effect() {
        let (_dir, h) = setup();
        let (v, profiles) = native_fixture(&h.borrow().root);
        h.borrow_mut().contained = false;
        let journal = j::Journal::open(&h.borrow().root).unwrap();
        let host = nh::PreparedHost::new(Backend(h.clone()), profiles);
        let mut s =
            sup::Supervisor::durable(host, EpochId::parse("epoch").unwrap(), 1, journal).unwrap();
        assert_eq!(
            s.preview(AttemptId::parse("attempt").unwrap(), v, 20, 2),
            Err(sup::Error::Isolation)
        );
        assert_eq!(h.borrow().launches, 0);
    }
}

mod record_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{journal as j, supervisor as sup};
    use std::{fs, path::Path};
    fn root() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        (d, p)
    }
    fn reservation(root: &Path) -> Review {
        let mut g = gate();
        let mut v = verified();
        v.account.scope.project = Some(ai_domain::ProjectId::parse("project-a").unwrap());
        let r = preview(&mut g, &v);
        let mut j = j::Journal::open(root).unwrap();
        j.reserve(&r).unwrap();
        r
    }
    #[test]
    fn v2_round_trip_reconstructs_complete_review() {
        let (_d, root) = root();
        let r = reservation(&root);
        let j = j::Journal::open(&root).unwrap();
        assert_eq!(j.saved_review().unwrap(), Some(r.clone()));
        assert!(j.matches_review(&r).unwrap());
        let mut wrong = r;
        wrong.verified.account.scope.project = None;
        assert!(!j.matches_review(&wrong).unwrap());
    }
    #[test]
    fn v2_single_byte_tamper_and_oversize_block_admission() {
        let (_d, root) = root();
        reservation(&root);
        let p = root.join("claude-manual.pending");
        let mut bytes = fs::read(&p).unwrap();
        let idx = bytes.len() - 2;
        bytes[idx] = if bytes[idx] == b'a' { b'b' } else { b'a' };
        fs::write(&p, bytes).unwrap();
        let j = j::Journal::open(&root).unwrap();
        assert_eq!(j.saved_review(), Err(j::Error::Corrupt));
        fs::write(&p, vec![b'a'; 128 * 1024]).unwrap();
        assert_eq!(j.pending(), Err(j::Error::Corrupt));
    }
    #[test]
    fn legacy_marker_remains_blocked_without_original_review() {
        let (_d, root) = root();
        fs::write(
            root.join("claude-manual.pending"),
            format!("rust-ai-claude-reservation-v1\n{}\n", "a".repeat(64)),
        )
        .unwrap();
        let j = j::Journal::open(&root).unwrap();
        assert!(j.pending().unwrap());
        assert_eq!(j.saved_review(), Err(j::Error::Legacy));
    }
    struct Host {
        review: Review,
        released: bool,
    }
    impl sup::Host for Host {
        fn inspect(&mut self, _: &Verified) -> Result<sup::Isolation, sup::BackendError> {
            Err(sup::BackendError::Unavailable)
        }
        fn launch(
            &mut self,
            _: &Handoff,
            _: &sup::Isolation,
        ) -> Result<sup::Launch, sup::BackendError> {
            panic!("recovery must never launch");
        }
        fn observe(&mut self, r: &Review) -> Result<sup::Observation, sup::BackendError> {
            assert_eq!(r, &self.review);
            if !self.released {
                self.released = true;
                return Ok(sup::Observation::Unknown);
            }
            let mut proof = release(r);
            proof.reconciliation = Some(evidence("independent-recovery"));
            Ok(sup::Observation::Released(proof))
        }
        fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), sup::BackendError> {
            panic!("recovery must never stop an unowned process");
        }
    }
    #[test]
    fn recover_saved_after_restart_and_expiry_without_original_caller_review() {
        let (_d, root) = root();
        let r = reservation(&root);
        let j = j::Journal::open(&root).unwrap();
        let host = Host {
            review: r,
            released: false,
        };
        let mut s =
            sup::Supervisor::durable(host, EpochId::parse("restart").unwrap(), 101, j).unwrap();
        assert!(s.status().recovery_required);
        assert_eq!(s.recover_saved(102), Err(sup::Error::Uncertain));
        assert!(s.status().recovery_required);
        s.recover_saved(103).unwrap();
        assert_eq!(s.status().phase, Phase::Idle);
        assert!(!root.join("claude-manual.pending").exists());
    }
    #[test]
    fn saved_review_is_not_admission_and_invalid_billing_cannot_persist() {
        let (_d, root) = root();
        let mut g = gate();
        let v = verified();
        let mut r = preview(&mut g, &v);
        r.verified.account.billing = Billing::Api;
        let mut j = j::Journal::open(&root).unwrap();
        assert_eq!(j.reserve(&r), Err(j::Error::Correlation));
        assert!(!j.pending().unwrap());
    }
}

mod lifecycle_receipt_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::journal as j;
    use std::{fs, path::Path};
    fn root() -> (tempfile::TempDir, PathBuf) {
        let d = tempfile::tempdir().unwrap();
        let p = fs::canonicalize(d.path()).unwrap();
        (d, p)
    }
    fn reserve(root: &Path) -> (j::Journal, Review) {
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        let mut j = j::Journal::open(root).unwrap();
        j.reserve(&r).unwrap();
        (j, r)
    }
    fn spawned(r: &Review) -> SpawnProof {
        SpawnProof {
            review: r.clone(),
            process: process(),
            observed_target: r.verified.target.clone(),
            evidence: evidence("spawn-receipt"),
        }
    }
    #[test]
    fn process_and_lifecycle_survive_restart() {
        let (_d, root) = root();
        let r = {
            let (mut j, r) = reserve(&root);
            j.record_spawn(&spawned(&r)).unwrap();
            j.record_exit(&r, &process()).unwrap();
            j.record_stop(&r).unwrap();
            j.record_stop_ack(&r).unwrap();
            r
        };
        let mut j = j::Journal::open(&root).unwrap();
        let h = j.lifecycle(&r).unwrap();
        assert_eq!(h.process, Some(process()));
        assert!(h.stop_requested && h.stop_acknowledged && h.direct_child_exited);
        assert_eq!(h.spawn_evidence, Some(evidence("spawn-receipt")));
        let mut proof = release(&r);
        proof.reconciliation = Some(evidence("recovery"));
        j.clear_after_release(&proof).unwrap();
        assert!(!j.pending().unwrap());
        assert!(!root.join("claude-manual.lifecycle").exists());
    }
    #[test]
    fn known_process_rejects_reused_pid_and_no_spawn_release() {
        let (_d, root) = root();
        let (mut j, r) = reserve(&root);
        j.record_spawn(&spawned(&r)).unwrap();
        let mut p = release(&r);
        p.process = Some(ProcessRef {
            pid: 7,
            start_identity: 11,
        });
        assert_eq!(j.clear_after_release(&p), Err(j::Error::Correlation));
        p.process = None;
        p.end = End::NoSpawn;
        assert_eq!(j.clear_after_release(&p), Err(j::Error::Correlation));
        assert!(j.pending().unwrap());
    }
    #[test]
    fn unknown_stop_requires_reconciliation_even_with_live_owner() {
        let (_d, root) = root();
        let (mut j, r) = reserve(&root);
        j.record_spawn(&spawned(&r)).unwrap();
        j.record_stop(&r).unwrap();
        assert_eq!(
            j.clear_after_release(&release(&r)),
            Err(j::Error::Reconciliation)
        );
        let mut p = release(&r);
        p.reconciliation = Some(evidence("independent"));
        j.clear_after_release(&p).unwrap();
    }
    #[test]
    fn duplicate_or_foreign_receipts_rejected() {
        let (_d, root) = root();
        let (mut j, r) = reserve(&root);
        j.record_spawn(&spawned(&r)).unwrap();
        assert_eq!(j.record_spawn(&spawned(&r)), Err(j::Error::Correlation));
        let mut wrong = r.clone();
        wrong.serial += 1;
        assert_eq!(j.record_stop(&wrong), Err(j::Error::Correlation));
        assert_eq!(j.record_stop_ack(&r), Err(j::Error::Correlation));
        assert_eq!(
            j.record_exit(
                &r,
                &ProcessRef {
                    pid: 7,
                    start_identity: 11
                }
            ),
            Err(j::Error::Correlation)
        );
    }
    #[test]
    fn partial_or_orphan_receipt_blocks_admission() {
        let (_d, root) = root();
        let (mut j, r) = reserve(&root);
        j.record_spawn(&spawned(&r)).unwrap();
        let path = root.join("claude-manual.lifecycle");
        let mut bytes = fs::read(&path).unwrap();
        bytes.pop();
        fs::write(&path, bytes).unwrap();
        assert_eq!(j.pending(), Err(j::Error::Corrupt));
        fs::remove_file(root.join("claude-manual.pending")).unwrap();
        assert_eq!(j.pending(), Err(j::Error::Corrupt));
    }
    #[test]
    fn reservation_without_receipt_is_not_proof_of_no_spawn() {
        let (_d, root) = root();
        let (j, r) = reserve(&root);
        drop(j);
        let mut j = j::Journal::open(&root).unwrap();
        assert_eq!(j.lifecycle(&r).unwrap().process, None);
        let mut p = ReleaseProof {
            review: r,
            process: None,
            end: End::NoSpawn,
            evidence: evidence("absence"),
            reconciliation: None,
        };
        assert_eq!(j.clear_after_release(&p), Err(j::Error::Reconciliation));
        p.reconciliation = Some(evidence("independent"));
        j.clear_after_release(&p).unwrap();
    }
}

mod os_identity_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::os_identity as os;
    #[cfg(target_os = "linux")]
    #[test]
    fn current_process_identity_matches_without_spawning() {
        let pid = std::process::id();
        let executable = std::fs::canonicalize(std::env::current_exe().unwrap()).unwrap();
        let sample = os::sample_executable(pid, &executable).unwrap();
        assert_eq!(sample.process.pid, pid);
        assert!(matches!(
            os::compare(&sample.process),
            Ok(os::Comparison::Same(_))
        ));
        let mut wrong = sample.process;
        wrong.start_identity ^= 1;
        if wrong.start_identity != 0 {
            assert_eq!(os::compare(&wrong), Ok(os::Comparison::Different));
        }
    }
    #[cfg(target_os = "linux")]
    #[test]
    fn rejects_wrong_executable_and_cgroup_root() {
        assert!(os::sample_executable(std::process::id(), std::path::Path::new("/")).is_err());
        assert_eq!(
            os::group_sample(std::path::Path::new("/sys/fs/cgroup")),
            Err(os::Error::Invalid)
        );
        assert_eq!(os::sample(0), Err(os::Error::Invalid));
    }
    #[cfg(not(any(
        target_os = "linux",
        all(windows, feature = "claude-windows-observation")
    )))]
    #[test]
    fn unsupported_platform_does_not_invent_identity() {
        assert_eq!(os::sample(std::process::id()), Err(os::Error::Unsupported));
    }
    #[test]
    fn zero_identity_cannot_be_compared() {
        assert_eq!(
            os::compare(&ProcessRef {
                pid: 0,
                start_identity: 10
            }),
            Err(os::Error::Invalid)
        );
        assert_eq!(
            os::compare(&ProcessRef {
                pid: 7,
                start_identity: 0
            }),
            Err(os::Error::Invalid)
        );
    }
}

#[cfg(all(windows, feature = "claude-windows-observation"))]
mod windows_identity_tests {
    use ai_provider_gateway::claude::manual::os_identity as os;
    #[test]
    fn current_process_has_stable_filetime_identity() {
        let pid = std::process::id();
        let executable = std::env::current_exe().unwrap();
        let s = os::sample_executable(pid, &executable).unwrap();
        assert_eq!(s.process.pid, pid);
        assert_ne!(s.process.start_identity, 0);
        assert!(matches!(
            os::compare(&s.process),
            Ok(os::Comparison::Same(_))
        ));
        let mut wrong = s.process;
        wrong.start_identity ^= 1;
        if wrong.start_identity != 0 {
            assert_eq!(os::compare(&wrong), Ok(os::Comparison::Different));
        }
    }
    #[test]
    fn windows_rejects_zero_pid_and_wrong_image() {
        assert_eq!(os::sample(0), Err(os::Error::Invalid));
        let root = std::env::current_exe()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf();
        assert!(os::sample_executable(std::process::id(), &root).is_err());
    }
}

#[cfg(any(
    target_os = "linux",
    all(windows, feature = "claude-windows-observation")
))]
mod observed_host_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{
        journal::Lifecycle, observed::ObservedHost, os_identity as os, supervisor as s,
    };
    struct Host {
        process: ProcessRef,
        stop_called: bool,
    }
    impl s::Host for Host {
        fn inspect(&mut self, _: &Verified) -> Result<s::Isolation, s::BackendError> {
            Err(s::BackendError::Unavailable)
        }
        fn launch(&mut self, h: &Handoff, _: &s::Isolation) -> Result<s::Launch, s::BackendError> {
            Ok(s::Launch::Spawned(SpawnProof {
                review: h.review().clone(),
                process: self.process.clone(),
                observed_target: h.target().clone(),
                evidence: evidence("fixture"),
            }))
        }
        fn observe(&mut self, r: &Review) -> Result<s::Observation, s::BackendError> {
            Ok(s::Observation::Released(ReleaseProof {
                review: r.clone(),
                process: Some(self.process.clone()),
                end: End::ProcessTreeReleased,
                evidence: evidence("release"),
                reconciliation: Some(evidence("recovery")),
            }))
        }
        fn stop(&mut self, _: &Review, p: Option<&ProcessRef>) -> Result<(), s::BackendError> {
            assert!(p.is_none());
            self.stop_called = true;
            Ok(())
        }
    }
    #[test]
    fn physical_liveness_vetoes_fake_release_and_recovery() {
        let process = os::sample(std::process::id()).unwrap().process;
        let mut host = ObservedHost::new(Host {
            process: process.clone(),
            stop_called: false,
        });
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        assert_eq!(s::Host::observe(&mut host, &r), Ok(s::Observation::Unknown));
        let history = Lifecycle {
            process: Some(process),
            ..Lifecycle::default()
        };
        assert_eq!(
            s::Host::reconcile(&mut host, &r, &history),
            Ok(s::Observation::Unknown)
        );
    }
    #[test]
    fn wrong_target_spawn_is_not_exposed_as_verified() {
        let process = os::sample(std::process::id()).unwrap().process;
        let mut host = ObservedHost::new(Host {
            process,
            stop_called: false,
        });
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        let h = confirm(&mut g, &r, &v);
        let i = s::Isolation {
            verified: v,
            native_login_only: true,
            no_transcript_retention: true,
            no_model_input: true,
            no_shell_or_headless: true,
            isolated_account_config: true,
            process_tree_contained: true,
            evidence: evidence("isolation"),
        };
        assert_eq!(s::Host::launch(&mut host, &h, &i), Ok(s::Launch::Unknown));
    }
}

mod resume_receipt_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::journal as j;
    fn reserve() -> (tempfile::TempDir, j::Journal, Review) {
        let d = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(d.path()).unwrap();
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        let mut j = j::Journal::open(&root).unwrap();
        j.reserve(&r).unwrap();
        (d, j, r)
    }
    fn spawn(j: &mut j::Journal, r: &Review) {
        j.record_spawn(&SpawnProof {
            review: r.clone(),
            process: process(),
            observed_target: r.verified.target.clone(),
            evidence: evidence("spawn"),
        })
        .unwrap();
    }
    #[test]
    fn resume_requires_spawn_and_single_ordered_ack() {
        let (_d, mut j, r) = reserve();
        assert_eq!(j.record_resume(&r), Err(j::Error::Correlation));
        spawn(&mut j, &r);
        assert_eq!(j.record_resume_ack(&r), Err(j::Error::Correlation));
        j.record_resume(&r).unwrap();
        assert_eq!(j.record_resume(&r), Err(j::Error::Correlation));
        j.record_resume_ack(&r).unwrap();
        assert_eq!(j.record_resume_ack(&r), Err(j::Error::Correlation));
        j.record_exit(&r, &process()).unwrap();
        j.record_stop(&r).unwrap();
        j.record_stop_ack(&r).unwrap(); // all six events in one durable sequence
        let h = j.lifecycle(&r).unwrap();
        assert!(
            h.resume_requested
                && h.resume_acknowledged
                && h.stop_acknowledged
                && h.direct_child_exited
        );
        j.clear_after_release(&release(&r)).unwrap();
    }
    #[test]
    fn ambiguous_resume_requires_independent_reconciliation() {
        let (_d, mut j, r) = reserve();
        spawn(&mut j, &r);
        j.record_resume(&r).unwrap();
        j.record_stop(&r).unwrap();
        j.record_stop_ack(&r).unwrap();
        assert_eq!(j.record_resume_ack(&r), Err(j::Error::Correlation));
        assert_eq!(
            j.clear_after_release(&release(&r)),
            Err(j::Error::Reconciliation)
        );
        let mut proof = release(&r);
        proof.reconciliation = Some(evidence("independent"));
        j.clear_after_release(&proof).unwrap();
    }
    #[test]
    fn restart_preserves_pending_resume_without_authorizing_replay() {
        let (d, mut j, r) = reserve();
        spawn(&mut j, &r);
        j.record_resume(&r).unwrap();
        drop(j);
        let root = std::fs::canonicalize(d.path()).unwrap();
        let mut j = j::Journal::open(&root).unwrap();
        let history = j.lifecycle(&r).unwrap();
        assert!(history.resume_requested && !history.resume_acknowledged);
        assert_eq!(j.record_resume_ack(&r), Err(j::Error::Correlation));
        assert_eq!(
            j.clear_after_release(&release(&r)),
            Err(j::Error::Reconciliation)
        );
    }
}

mod staged_supervisor_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::terminal_access as term;
    use ai_provider_gateway::claude::manual::{journal as j, supervisor as s};
    use std::{cell::RefCell, path::PathBuf, rc::Rc};
    struct Shared {
        root: PathBuf,
        now: u64,
        isolation: s::Isolation,
        prepare_count: usize,
        resume_count: usize,
        stop_count: usize,
        lose_resume: bool,
        wrong_ack: bool,
        expire_during_prepare: bool,
        observed: s::Observation,
        terminal: term::Observation,
        privacy_ok: bool,
        grant_count: usize,
        revoke_count: usize,
        lose_grant: bool,
        lose_revoke: bool,
    }
    struct Host(Rc<RefCell<Shared>>);
    impl s::Host for Host {
        fn inspect(&mut self, _: &Verified) -> Result<s::Isolation, s::BackendError> {
            Ok(self.0.borrow().isolation.clone())
        }
        fn launch(&mut self, _: &Handoff, _: &s::Isolation) -> Result<s::Launch, s::BackendError> {
            panic!("staged mode must never fall back to legacy launch");
        }
        fn staged_now_ms(&self) -> Result<u64, s::BackendError> {
            Ok(self.0.borrow().now)
        }
        fn prepare_suspended(
            &mut self,
            h: &Handoff,
            _: &s::Isolation,
        ) -> Result<s::Launch, s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.prepare_count += 1;
            assert!(x.root.join("claude-manual.pending").is_file());
            assert!(!x.root.join("claude-manual.lifecycle").exists());
            if x.expire_during_prepare {
                x.now = 20;
            }
            x.terminal = term::Observation::Bound {
                binding: term::Binding {
                    review: h.review().clone(),
                    process: process(),
                    surface: evidence("surface"),
                    privacy: term::Privacy {
                        human_surface_only: true,
                        no_raw_replay: x.privacy_ok,
                        no_capture_or_export: true,
                        no_model_input_or_output: true,
                        no_clipboard_bridge: true,
                        no_automatic_input: true,
                    },
                },
                access: term::Access::Sealed,
            };
            Ok(s::Launch::Spawned(SpawnProof {
                review: h.review().clone(),
                process: process(),
                observed_target: h.target().clone(),
                evidence: evidence("suspended"),
            }))
        }
        fn resume_suspended(
            &mut self,
            proof: &SpawnProof,
            _: &s::Isolation,
        ) -> Result<SpawnProof, s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.resume_count += 1;
            let bytes = std::fs::read_to_string(x.root.join("claude-manual.lifecycle")).unwrap();
            assert!(bytes.contains(" spawn ") && bytes.contains(" resume "));
            assert!(!bytes.contains(" resume-ack "));
            if x.lose_resume {
                return Err(s::BackendError::UnknownEffect);
            }
            let mut ack = proof.clone();
            ack.evidence = evidence("resume-proof");
            if x.wrong_ack {
                ack.process.start_identity += 1;
            }
            Ok(ack)
        }
        fn terminal_status(&mut self, _: &Review) -> Result<term::Observation, s::BackendError> {
            Ok(self.0.borrow().terminal.clone())
        }
        fn terminal_grant(
            &mut self,
            binding: &term::Binding,
            until_ms: u64,
        ) -> Result<term::Observation, s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.grant_count += 1;
            let data = std::fs::read_to_string(x.root.join("claude-manual.lifecycle")).unwrap();
            assert!(data.contains(" resume-ack "));
            x.terminal = term::Observation::Bound {
                binding: binding.clone(),
                access: term::Access::HumanOnly { until_ms },
            };
            if x.lose_grant {
                return Err(s::BackendError::UnknownEffect);
            }
            Ok(x.terminal.clone())
        }
        fn terminal_revoke(&mut self, _: &Review) -> Result<(), s::BackendError> {
            let mut x = self.0.borrow_mut();
            x.revoke_count += 1;
            if x.lose_revoke {
                return Err(s::BackendError::UnknownEffect);
            }
            if let term::Observation::Bound { access, .. } = &mut x.terminal {
                *access = term::Access::Sealed;
            }
            Ok(())
        }
        fn observe(&mut self, _: &Review) -> Result<s::Observation, s::BackendError> {
            Ok(self.0.borrow().observed.clone())
        }
        fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), s::BackendError> {
            self.0.borrow_mut().stop_count += 1;
            Ok(())
        }
    }
    fn setup() -> (tempfile::TempDir, s::Supervisor<Host>, Rc<RefCell<Shared>>) {
        setup_mode(false)
    }
    fn setup_mode(strict: bool) -> (tempfile::TempDir, s::Supervisor<Host>, Rc<RefCell<Shared>>) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let h = Rc::new(RefCell::new(Shared {
            root: root.clone(),
            now: 1,
            isolation: s::Isolation {
                verified: verified(),
                native_login_only: true,
                no_transcript_retention: true,
                no_model_input: true,
                no_shell_or_headless: true,
                isolated_account_config: true,
                process_tree_contained: true,
                evidence: evidence("isolation"),
            },
            prepare_count: 0,
            resume_count: 0,
            stop_count: 0,
            lose_resume: false,
            wrong_ack: false,
            expire_during_prepare: false,
            observed: s::Observation::Alive(process()),
            terminal: term::Observation::Unknown,
            privacy_ok: true,
            grant_count: 0,
            revoke_count: 0,
            lose_grant: false,
            lose_revoke: false,
        }));
        let journal = j::Journal::open(&root).unwrap();
        let epoch = EpochId::parse("epoch").unwrap();
        let sup = if strict {
            s::Supervisor::durable_terminal(Host(h.clone()), epoch, 1, journal)
        } else {
            s::Supervisor::durable_staged(Host(h.clone()), epoch, 1, journal)
        }
        .unwrap();
        (dir, sup, h)
    }
    fn preview(sup: &mut s::Supervisor<Host>, h: &Rc<RefCell<Shared>>) -> s::Preview {
        h.borrow_mut().now = 2;
        sup.preview(AttemptId::parse("attempt").unwrap(), verified(), 20, 2)
            .unwrap()
    }
    fn prepare(sup: &mut s::Supervisor<Host>, h: &Rc<RefCell<Shared>>) -> s::Preview {
        let p = preview(sup, h);
        h.borrow_mut().now = 3;
        sup.launch(&p, evidence("confirm"), 3).unwrap();
        p
    }
    #[test]
    fn suspended_child_has_no_input_until_durable_resume_ack() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        assert!(sup.status().awaiting_resume);
        assert_eq!(sup.status().phase, Phase::Starting);
        assert!(!sup.status().can_accept_human_input);
        h.borrow_mut().now = 4;
        sup.tick(4).unwrap(); // Alive alone never promotes a suspended child.
        assert!(!sup.status().can_accept_human_input);
        sup.resume_prepared(&p, 4).unwrap();
        assert_eq!(sup.status().phase, Phase::Interactive);
        assert!(sup.status().can_accept_human_input);
        assert!(!sup.status().awaiting_resume);
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Busy));
        assert_eq!(h.borrow().resume_count, 1);
    }
    #[test]
    fn stop_before_resume_retains_identity_and_releases_without_running() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        h.borrow_mut().now = 4;
        sup.stop(&p, 4).unwrap();
        assert!(!sup.status().awaiting_resume);
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Busy));
        h.borrow_mut().observed = s::Observation::Released(release(&p.review));
        h.borrow_mut().now = 5;
        assert_eq!(sup.tick(5).unwrap().phase, Phase::Idle);
        assert_eq!(h.borrow().resume_count, 0);
    }
    #[test]
    fn failed_resume_latches_uncertainty_and_never_replays() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        h.borrow_mut().lose_resume = true;
        h.borrow_mut().now = 4;
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Uncertain));
        assert_eq!(sup.status().phase, Phase::Uncertain);
        assert!(!sup.status().can_accept_human_input);
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Busy));
        assert_eq!(h.borrow().resume_count, 1);
        assert_eq!(h.borrow().stop_count, 1);
        h.borrow_mut().observed = s::Observation::Released(release(&p.review));
        h.borrow_mut().now = 5;
        assert!(sup.tick(5).is_err());
    }
    #[test]
    fn different_resume_identity_cannot_open_terminal() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        h.borrow_mut().wrong_ack = true;
        h.borrow_mut().now = 4;
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Uncertain));
        assert!(!sup.status().can_accept_human_input);
        assert_eq!(h.borrow().stop_count, 1);
    }
    #[test]
    fn revoked_or_expired_review_stops_suspended_child() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        h.borrow_mut().now = 20;
        assert!(sup.resume_prepared(&p, 20).is_err());
        assert_eq!(h.borrow().resume_count, 0);
        assert_eq!(h.borrow().stop_count, 1);
    }
    #[test]
    fn clock_sample_after_prepare_rejects_expired_review() {
        let (_d, mut sup, h) = setup();
        let p = preview(&mut sup, &h);
        h.borrow_mut().expire_during_prepare = true;
        h.borrow_mut().now = 3;
        assert!(sup.launch(&p, evidence("confirm"), 3).is_err());
        assert!(!sup.status().awaiting_resume);
        assert_eq!(h.borrow().resume_count, 0);
        assert_eq!(h.borrow().stop_count, 1);
    }
    #[test]
    fn restart_cannot_resume_prepared_child() {
        let (d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        drop(sup);
        h.borrow_mut().now = 4;
        let root = std::fs::canonicalize(d.path()).unwrap();
        let j = j::Journal::open(&root).unwrap();
        let mut next = s::Supervisor::durable_staged(
            Host(h.clone()),
            EpochId::parse("restart").unwrap(),
            4,
            j,
        )
        .unwrap();
        assert!(next.status().recovery_required);
        assert_eq!(next.resume_prepared(&p, 4), Err(s::Error::Busy));
        assert_eq!(h.borrow().resume_count, 0);
    }
    #[test]
    fn different_preview_cannot_resume_and_storage_loss_stops() {
        let (_d, mut sup, h) = setup();
        let p = prepare(&mut sup, &h);
        h.borrow_mut().now = 4;
        let mut wrong = p.clone();
        wrong.review.serial += 1;
        assert_eq!(sup.resume_prepared(&wrong, 4), Err(s::Error::Correlation));
        std::fs::remove_file(h.borrow().root.join("claude-manual.pending")).unwrap();
        assert!(sup.resume_prepared(&p, 4).is_err());
        assert!(sup.status().recovery_required);
        assert_eq!(h.borrow().resume_count, 0);
        assert_eq!(h.borrow().stop_count, 1);
    }

    #[test]
    fn strict_terminal_grants_only_after_durable_resume_and_exact_surface() {
        let (_d, mut sup, h) = setup_mode(true);
        let p = prepare(&mut sup, &h);
        assert!(sup.status().terminal_required);
        assert_eq!(sup.status().terminal_access, Some(term::Access::Sealed));
        assert_eq!(h.borrow().grant_count, 0);
        h.borrow_mut().now = 4;
        sup.resume_prepared(&p, 4).unwrap();
        assert_eq!(
            sup.status().terminal_access,
            Some(term::Access::HumanOnly { until_ms: 80 })
        );
        assert!(sup.status().can_accept_human_input);
        assert_eq!(h.borrow().grant_count, 1);
        h.borrow_mut().now = 5;
        sup.stop(&p, 5).unwrap();
        assert!(!sup.status().can_accept_human_input);
        assert_eq!(h.borrow().revoke_count, 1);
    }
    #[test]
    fn strict_terminal_denies_replay_capable_backend() {
        let (_d, mut sup, h) = setup_mode(true);
        h.borrow_mut().privacy_ok = false;
        let p = preview(&mut sup, &h);
        h.borrow_mut().now = 3;
        assert_eq!(
            sup.launch(&p, evidence("confirm"), 3),
            Err(s::Error::Isolation)
        );
        assert!(!sup.status().awaiting_resume);
        assert_eq!(h.borrow().resume_count, 0);
        assert_eq!(h.borrow().revoke_count, 1);
        assert_eq!(h.borrow().stop_count, 1);
    }
    #[test]
    fn surface_drift_before_resume_prevents_effect() {
        let (_d, mut sup, h) = setup_mode(true);
        let p = prepare(&mut sup, &h);
        if let term::Observation::Bound { binding, .. } = &mut h.borrow_mut().terminal {
            binding.surface = evidence("different-surface");
        }
        h.borrow_mut().now = 4;
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Isolation));
        assert_eq!(h.borrow().resume_count, 0);
        assert_eq!(h.borrow().grant_count, 0);
        assert_eq!(h.borrow().stop_count, 1);
    }
    #[test]
    fn lost_terminal_grant_revoke_and_stop_without_replay() {
        let (_d, mut sup, h) = setup_mode(true);
        let p = prepare(&mut sup, &h);
        h.borrow_mut().lose_grant = true;
        h.borrow_mut().lose_revoke = true;
        h.borrow_mut().now = 4;
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Isolation));
        assert!(!sup.status().can_accept_human_input);
        assert_eq!(sup.status().phase, Phase::Uncertain);
        assert_eq!(h.borrow().grant_count, 1);
        assert_eq!(h.borrow().revoke_count, 1);
        assert_eq!(h.borrow().stop_count, 1);
        assert_eq!(sup.resume_prepared(&p, 4), Err(s::Error::Busy));
    }
    #[test]
    fn strict_terminal_release_requires_independent_absence() {
        let (_d, mut sup, h) = setup_mode(true);
        let p = prepare(&mut sup, &h);
        h.borrow_mut().now = 4;
        sup.stop(&p, 4).unwrap();
        h.borrow_mut().observed = s::Observation::Released(release(&p.review));
        h.borrow_mut().now = 5;
        assert_eq!(sup.tick(5), Err(s::Error::Uncertain));
        let mut proof = release(&p.review);
        proof.reconciliation = Some(evidence("independent"));
        h.borrow_mut().observed = s::Observation::Released(proof);
        h.borrow_mut().terminal = term::Observation::Absent {
            review: p.review.clone(),
            evidence: evidence("release"),
        };
        h.borrow_mut().now = 6;
        assert_eq!(sup.tick(6), Err(s::Error::Uncertain));
        h.borrow_mut().terminal = term::Observation::Absent {
            review: p.review.clone(),
            evidence: evidence("surface-absent"),
        };
        h.borrow_mut().now = 7;
        assert_eq!(sup.tick(7).unwrap().phase, Phase::Idle);
    }
    #[test]
    fn terminal_drift_while_interactive_revokes_input_and_stops() {
        let (_d, mut sup, h) = setup_mode(true);
        let p = prepare(&mut sup, &h);
        h.borrow_mut().now = 4;
        sup.resume_prepared(&p, 4).unwrap();
        h.borrow_mut().terminal = term::Observation::Unknown;
        h.borrow_mut().now = 5;
        assert_eq!(sup.tick(5), Err(s::Error::Isolation));
        assert!(!sup.status().can_accept_human_input);
        assert_eq!(h.borrow().revoke_count, 1);
        assert_eq!(h.borrow().stop_count, 1);
    }
}

mod live_surface_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{live_surface as live, terminal_access as term};
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
        rc::Rc,
    };
    #[derive(Default)]
    struct State {
        chunks: VecDeque<Vec<u8>>,
        eof: bool,
        closed: bool,
        fail_close: bool,
        fail_view: bool,
        fail_clear: bool,
        writes: usize,
        renders: usize,
        clears: usize,
        closes: usize,
        write_limit: usize,
        pending: bool,
        deadline: Option<u64>,
        advance_read: Option<u64>,
    }
    struct Io(Rc<RefCell<State>>, Rc<Cell<u64>>);
    impl live::Transport for Io {
        fn read_live(&mut self, b: &mut [u8]) -> Result<live::ReadProgress, live::TransportError> {
            let mut s = self.0.borrow_mut();
            if let Some(now) = s.advance_read.take() {
                self.1.set(now);
            }
            if let Some(chunk) = s.chunks.pop_front() {
                b[..chunk.len()].copy_from_slice(&chunk);
                Ok(live::ReadProgress::Data(chunk.len()))
            } else if s.eof {
                Ok(live::ReadProgress::Eof)
            } else {
                Ok(live::ReadProgress::Pending)
            }
        }
        fn write_human(
            &mut self,
            b: &[u8],
            deadline: u64,
        ) -> Result<live::WriteProgress, live::TransportError> {
            let mut s = self.0.borrow_mut();
            s.writes += 1;
            s.deadline = Some(deadline);
            if s.pending {
                Ok(live::WriteProgress::Pending)
            } else {
                Ok(live::WriteProgress::Accepted(b.len().min(s.write_limit)))
            }
        }
        fn request_close(&mut self) -> Result<(), live::TransportError> {
            let mut s = self.0.borrow_mut();
            s.closes += 1;
            if s.fail_close {
                Err(live::TransportError::UnknownEffect)
            } else {
                Ok(())
            }
        }
        fn closed(&mut self) -> Result<bool, live::TransportError> {
            Ok(self.0.borrow().closed)
        }
    }
    struct View(Rc<RefCell<State>>);
    impl live::View for View {
        fn render_live(&mut self, _: &[u8]) -> Result<(), live::ViewError> {
            let mut s = self.0.borrow_mut();
            s.renders += 1;
            if s.fail_view {
                Err(live::ViewError::Failed)
            } else {
                Ok(())
            }
        }
        fn clear(&mut self) -> Result<(), live::ViewError> {
            let mut s = self.0.borrow_mut();
            s.clears += 1;
            if s.fail_clear {
                Err(live::ViewError::Failed)
            } else {
                Ok(())
            }
        }
    }
    struct Clock(Rc<Cell<u64>>);
    impl live::Clock for Clock {
        fn now_ms(&self) -> Result<u64, live::Error> {
            Ok(self.0.get())
        }
    }
    type Surface = live::Surface<Io, View, Clock>;
    fn binding() -> term::Binding {
        let mut g = gate();
        let v = verified();
        let r = preview(&mut g, &v);
        term::Binding {
            review: r,
            process: process(),
            surface: evidence("surface"),
            privacy: term::Privacy {
                human_surface_only: true,
                no_raw_replay: true,
                no_capture_or_export: true,
                no_model_input_or_output: true,
                no_clipboard_bridge: true,
                no_automatic_input: true,
            },
        }
    }
    fn setup() -> (Surface, term::Binding, Rc<RefCell<State>>, Rc<Cell<u64>>) {
        let s = Rc::new(RefCell::new(State {
            write_limit: usize::MAX,
            ..State::default()
        }));
        let now = Rc::new(Cell::new(3));
        let b = binding();
        let surface = live::Surface::new(
            b.clone(),
            Io(s.clone(), now.clone()),
            View(s.clone()),
            Clock(now.clone()),
        )
        .unwrap();
        (surface, b, s, now)
    }
    fn gesture<'a>(b: &'a term::Binding, seq: u64, bytes: &'a [u8]) -> live::HumanGesture<'a> {
        live::HumanGesture {
            binding: b,
            sequence: seq,
            bytes,
        }
    }
    #[test]
    fn sealed_view_renders_live_but_never_writes() {
        let (mut surface, b, s, _) = setup();
        s.borrow_mut().chunks.push_back(b"fixture".to_vec());
        assert_eq!(
            surface.submit(gesture(&b, 1, b"x")),
            Err(live::Error::Denied)
        );
        surface.poll().unwrap();
        surface.poll().unwrap();
        assert_eq!(s.borrow().renders, 1);
        assert_eq!(s.borrow().writes, 0);
        surface.grant(&b, 50).unwrap();
        assert_eq!(
            surface.submit(gesture(&b, 1, b"x")),
            Ok(live::WriteProgress::Accepted(1))
        );
        assert_eq!(s.borrow().deadline, Some(50));
        assert_eq!(surface.grant(&b, 60), Err(live::Error::Denied));
    }
    #[test]
    fn partial_and_pending_write_consume_gesture_without_replay() {
        let (mut surface, b, s, _) = setup();
        surface.grant(&b, 50).unwrap();
        s.borrow_mut().write_limit = 1;
        assert_eq!(
            surface.submit(gesture(&b, 1, b"abc")),
            Ok(live::WriteProgress::Accepted(1))
        );
        assert_eq!(
            surface.submit(gesture(&b, 1, b"abc")),
            Err(live::Error::Sequence)
        );
        s.borrow_mut().pending = true;
        assert_eq!(
            surface.submit(gesture(&b, 2, b"bc")),
            Ok(live::WriteProgress::Pending)
        );
        assert_eq!(
            surface.submit(gesture(&b, 2, b"bc")),
            Err(live::Error::Sequence)
        );
        assert_eq!(s.borrow().writes, 2);
    }
    #[test]
    fn foreign_surface_and_oversized_input_denied_before_effect() {
        let (mut surface, b, s, _) = setup();
        let mut wrong = b.clone();
        wrong.surface = evidence("foreign");
        assert_eq!(surface.grant(&wrong, 50), Err(live::Error::Correlation));
        assert_eq!(surface.grant(&b, 81), Err(live::Error::Denied));
        surface.grant(&b, 50).unwrap();
        assert_eq!(
            surface.submit(gesture(&wrong, 1, b"x")),
            Err(live::Error::Correlation)
        );
        assert_eq!(
            surface.submit(gesture(&b, 1, &[0; live::MAX_INPUT + 1])),
            Err(live::Error::Limit)
        );
        assert_eq!(s.borrow().writes, 0);
    }
    #[test]
    fn expiry_revokes_before_input_and_never_reopens() {
        let (mut surface, b, s, now) = setup();
        surface.grant(&b, 50).unwrap();
        now.set(50);
        assert_eq!(
            surface.submit(gesture(&b, 1, b"x")),
            Err(live::Error::Expired)
        );
        assert!(!surface.status().can_accept_input);
        assert_eq!(s.borrow().writes, 0);
        assert_eq!(s.borrow().closes, 1);
        assert_eq!(s.borrow().clears, 1);
        assert_eq!(surface.grant(&b, 60), Err(live::Error::Denied));
    }
    #[test]
    fn output_arriving_after_expiry_is_not_rendered() {
        let (mut surface, b, s, _) = setup();
        surface.grant(&b, 50).unwrap();
        s.borrow_mut().chunks.push_back(b"late".to_vec());
        s.borrow_mut().advance_read = Some(50);
        assert!(surface.poll().is_err());
        assert_eq!(s.borrow().renders, 0);
        assert_eq!(s.borrow().closes, 1);
    }
    #[test]
    fn revoked_surface_drains_tail_without_view_or_release_inference() {
        let (mut surface, b, s, _) = setup();
        surface.grant(&b, 50).unwrap();
        surface.revoke(&b).unwrap();
        s.borrow_mut().chunks.push_back(b"tail".to_vec());
        surface.poll().unwrap();
        assert_eq!(s.borrow().renders, 0);
        s.borrow_mut().eof = true;
        surface.poll().unwrap();
        assert_eq!(surface.status().phase, live::Phase::Closing);
        s.borrow_mut().closed = true;
        surface.poll().unwrap();
        assert_eq!(surface.status().phase, live::Phase::Closed);
        assert!(matches!(
            surface.observation(),
            term::Observation::Bound {
                access: term::Access::Closed,
                ..
            }
        ));
        assert_eq!(s.borrow().closes, 1);
    }
    #[test]
    fn renderer_failure_still_requests_close() {
        let (mut surface, _, s, _) = setup();
        s.borrow_mut().fail_view = true;
        s.borrow_mut().fail_clear = true;
        s.borrow_mut().chunks.push_back(b"fixture".to_vec());
        assert_eq!(surface.poll(), Err(live::Error::Renderer));
        assert_eq!(surface.status().phase, live::Phase::Uncertain);
        assert_eq!(s.borrow().closes, 1);
        assert_eq!(s.borrow().clears, 1);
    }
    #[test]
    fn lost_close_ack_never_becomes_success_or_retries() {
        let (mut surface, b, s, _) = setup();
        s.borrow_mut().fail_close = true;
        assert_eq!(surface.revoke(&b), Err(live::Error::Uncertain));
        assert_eq!(surface.revoke(&b), Err(live::Error::Uncertain));
        s.borrow_mut().eof = true;
        s.borrow_mut().closed = true;
        assert_eq!(surface.poll(), Err(live::Error::Uncertain));
        assert_eq!(s.borrow().closes, 1);
    }
    #[test]
    fn clock_rollback_closes_without_effect() {
        let (mut surface, b, s, now) = setup();
        surface.grant(&b, 50).unwrap();
        now.set(2);
        assert_eq!(
            surface.submit(gesture(&b, 1, b"x")),
            Err(live::Error::Clock)
        );
        assert_eq!(s.borrow().writes, 0);
        assert_eq!(s.borrow().closes, 1);
    }
    #[test]
    fn drop_requests_close_once_without_retaining_view() {
        let (surface, _, s, _) = setup();
        drop(surface);
        assert_eq!(s.borrow().closes, 1);
        assert_eq!(s.borrow().clears, 1);
    }
}

mod config_review_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::{config_review as c, native as n};
    use std::{
        fs,
        path::{Path, PathBuf},
    };
    struct Fixture {
        _d: tempfile::TempDir,
        home: PathBuf,
        config: PathBuf,
        cwd: PathBuf,
        temp: PathBuf,
        managed: PathBuf,
        exe: PathBuf,
    }
    fn dir(parent: &Path, name: &str) -> PathBuf {
        let p = parent.join(name);
        fs::create_dir(&p).unwrap();
        fs::canonicalize(p).unwrap()
    }
    fn fixture() -> Fixture {
        let d = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(d.path()).unwrap();
        let home = dir(&root, "home");
        let config = dir(&home, "config");
        let temp = dir(&home, "temp");
        let cwd = dir(&root, "workspace");
        let managed = dir(&root, "managed");
        dir(&cwd, ".claude");
        let exe = root.join(if cfg!(windows) {
            "fixture.exe"
        } else {
            "fixture"
        });
        fs::write(&exe, b"hash fixture").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&exe, fs::Permissions::from_mode(0o700)).unwrap();
        }
        Fixture {
            _d: d,
            home,
            config,
            cwd,
            temp,
            managed,
            exe: fs::canonicalize(exe).unwrap(),
        }
    }
    fn roots(f: &Fixture) -> c::Roots {
        c::Roots::new(&f.config, &f.cwd, Some(&f.managed)).unwrap()
    }
    fn stamp(s: &str, n: u8) -> c::Stamp {
        c::Stamp {
            evidence: evidence(s),
            fingerprint: [n; 32],
        }
    }
    fn coverage() -> c::Coverage {
        c::Coverage {
            managed: stamp("managed", 1),
            global_mcp: stamp("global", 2),
            environment: stamp("environment", 3),
            extensions: stamp("extensions", 4),
            trust_permissions: stamp("trust", 5),
            no_extra_charge: stamp("billing", 6),
        }
    }
    fn seal(
        inv: c::Inventory,
        approvals: Vec<c::Approval>,
        cov: c::Coverage,
    ) -> Result<c::Reviewed, c::Error> {
        let v = verified();
        c::Reviewed::new(
            inv,
            v.account.key,
            v.account.scope,
            "fixture-release",
            cov,
            approvals,
            evidence("config"),
            70,
        )
    }
    #[test]
    fn distinguishes_missing_and_external() {
        let f = fixture();
        let inv = c::Inventory::scan(&c::Roots::new(&f.config, &f.cwd, None).unwrap()).unwrap();
        assert_eq!(inv.items().len(), 6);
        assert!(
            inv.items()[..4]
                .iter()
                .all(|i| i.presence == c::Presence::Missing)
        );
        assert!(
            inv.items()[4..]
                .iter()
                .all(|i| i.presence == c::Presence::External)
        );
    }
    #[test]
    fn classifies_extensions_without_returning_values() {
        let f = fixture();
        fs::write(f.config.join("settings.json"),r#"{"hooks":{"PreToolUse":[{"command":"secret-fixture"}]},"permissions":{"allow":["Bash(*)"]},"enabledPlugins":{"fixture":true},"agent":"local"}"#).unwrap();
        fs::write(f.cwd.join(".mcp.json"),r#"{"mcpServers":{"private-name":{"type":"http","url":"https://example.invalid"},"stdio":{"command":"fixture"}}}"#).unwrap();
        let inv = c::Inventory::scan(&roots(&f)).unwrap();
        let a = &inv.items()[0];
        let m = &inv.items()[3];
        for finding in [
            c::Finding::Hooks,
            c::Finding::Permissions,
            c::Finding::Plugins,
            c::Finding::AgentsSkills,
        ] {
            assert!(a.findings.contains(&finding));
        }
        assert_eq!(m.server_count, 2);
        assert!(m.findings.contains(&c::Finding::Remote));
        assert!(m.findings.contains(&c::Finding::Stdio));
        let redacted = format!("{:?}", inv.items());
        assert!(!redacted.contains("secret-fixture"));
        assert!(!redacted.contains("private-name"));
        assert!(!redacted.contains("example.invalid"));
    }
    #[test]
    fn rejects_duplicate_keys_and_invalid_root() {
        let f = fixture();
        let p = f.config.join("settings.json");
        for raw in [
            r#"{"env":{"A":"1","A":"2"}}"#,
            r#"{"hooks":{},"hooks":{}}"#,
            "[]",
            "{",
        ] {
            fs::write(&p, raw).unwrap();
            assert!(matches!(
                c::Inventory::scan(&roots(&f)),
                Err(c::Error::Syntax)
            ));
        }
    }
    #[test]
    fn rejects_oversized_file() {
        let f = fixture();
        fs::write(f.config.join("settings.json"), vec![b' '; 256 * 1024 + 1]).unwrap();
        assert!(matches!(
            c::Inventory::scan(&roots(&f)),
            Err(c::Error::Limit)
        ));
    }
    #[cfg(unix)]
    #[test]
    fn rejects_symlink_settings() {
        let f = fixture();
        fs::write(f.managed.join("fixture.json"), "{}").unwrap();
        std::os::unix::fs::symlink(
            f.managed.join("fixture.json"),
            f.config.join("settings.json"),
        )
        .unwrap();
        assert!(matches!(
            c::Inventory::scan(&roots(&f)),
            Err(c::Error::Path)
        ));
    }
    #[test]
    fn requires_exact_unknown_source_approval() {
        let f = fixture();
        fs::write(f.config.join("settings.json"), r#"{"futureSetting":true}"#).unwrap();
        let inv = c::Inventory::scan(&roots(&f)).unwrap();
        assert!(matches!(
            seal(inv.clone(), vec![], coverage()),
            Err(c::Error::Review)
        ));
        let a = c::Approval {
            source: c::Source::User,
            hash: inv.items()[0].hash.unwrap(),
            evidence: evidence("approval"),
        };
        assert!(seal(inv, vec![a], coverage()).is_ok());
    }
    #[test]
    fn denies_bypass_and_api_overrides() {
        let f = fixture();
        let p = f.config.join("settings.json");
        for raw in [
            r#"{"permissions":{"defaultMode":"bypassPermissions"}}"#,
            r#"{"env":{"ANTHROPIC_API_KEY":"fixture"}}"#,
        ] {
            fs::write(&p, raw).unwrap();
            let inv = c::Inventory::scan(&roots(&f)).unwrap();
            assert!(matches!(
                seal(inv, vec![], coverage()),
                Err(c::Error::Prohibited)
            ));
        }
    }
    #[test]
    fn review_detects_disk_external_and_scope_drift() {
        let f = fixture();
        let cov = coverage();
        let review = seal(c::Inventory::scan(&roots(&f)).unwrap(), vec![], cov.clone()).unwrap();
        let mut v = verified();
        v.target = Target::new(
            f.exe.clone(),
            f.cwd.clone(),
            "fixture-release".into(),
            n::binary_sha256(&f.exe).unwrap(),
            review.digest(),
        )
        .unwrap();
        let mut profiles = n::Profiles::new();
        profiles
            .register(n::Profile::new(v.account.key.clone(), &f.home, &f.config, &f.temp).unwrap())
            .unwrap();
        let p = n::Prepared::verify(&v, &profiles, 3).unwrap();
        review.verify(&p, &v, &cov, 3).unwrap();
        let mut changed = cov.clone();
        changed.environment.fingerprint = [9; 32];
        assert_eq!(review.verify(&p, &v, &changed, 3), Err(c::Error::Review));
        let mut foreign = v.clone();
        foreign.account.scope.conversation = ConversationId::parse("other").unwrap();
        assert_eq!(review.verify(&p, &foreign, &cov, 3), Err(c::Error::Review));
        assert_eq!(review.verify(&p, &v, &cov, 70), Err(c::Error::Expired));
        fs::write(f.cwd.join(".claude/settings.local.json"), "{}").unwrap();
        assert_eq!(review.verify(&p, &v, &cov, 3), Err(c::Error::Changed));
    }
    #[test]
    fn does_not_read_login_files() {
        let f = fixture();
        fs::write(f.home.join(".claude.json"), "invalid fixture").unwrap();
        fs::write(f.config.join(".credentials.json"), "invalid fixture").unwrap();
        assert!(c::Inventory::scan(&roots(&f)).is_ok());
    }
}

mod capability_policy_tests {
    use super::*;
    use ai_provider_gateway::claude::manual::capability_policy as c;
    fn obs(v: &Verified, f: c::Feature, s: ai_domain::Support) -> c::NativeObservation {
        c::NativeObservation {
            account: v.account.key.clone(),
            scope: v.account.scope.clone(),
            release: v.target.release().into(),
            feature: f,
            support: s,
            evidence: evidence("observed"),
            observed_at_ms: 2,
            valid_until_ms: 30,
        }
    }
    #[test]
    fn absence_is_unknown_not_unsupported() {
        let cat = c::Catalog::new(verified(), 3).unwrap();
        assert_eq!(
            cat.row(c::Route::OfficialInteractiveCli, c::Feature::Mcp, 3)
                .availability,
            c::Availability::Unknown
        );
        assert_eq!(cat.rows(c::Route::OfficialInteractiveCli, 3).len(), 16);
    }
    #[test]
    fn native_support_never_enables_automation_or_quota() {
        let v = verified();
        let mut cat = c::Catalog::new(v.clone(), 3).unwrap();
        cat.record(
            obs(&v, c::Feature::Compact, ai_domain::Support::Supported),
            3,
        )
        .unwrap();
        let row = cat.row(c::Route::OfficialInteractiveCli, c::Feature::Compact, 3);
        assert_eq!(row.availability, c::Availability::NativeHumanOnly);
        assert!(!row.rustollama_automation);
        assert!(!row.measured_telemetry);
        assert_eq!(
            cat.row(
                c::Route::OfficialInteractiveCli,
                c::Feature::SubscriptionLimits,
                3
            )
            .availability,
            c::Availability::Unknown
        );
        assert_eq!(
            cat.row(c::Route::OfficialInteractiveCli, c::Feature::Compact, 30)
                .availability,
            c::Availability::Unknown
        );
    }
    #[test]
    fn a2_blocks_sdk_headless_api_and_manual_structured_events() {
        let v = verified();
        let mut cat = c::Catalog::new(v.clone(), 3).unwrap();
        cat.record(
            obs(
                &v,
                c::Feature::StructuredEvents,
                ai_domain::Support::Supported,
            ),
            3,
        )
        .unwrap();
        for route in [
            c::Route::AgentSdk,
            c::Route::HeadlessCli,
            c::Route::BillableApi,
            c::Route::OfficialInteractiveCli,
        ] {
            assert_eq!(
                cat.row(route, c::Feature::StructuredEvents, 3).availability,
                c::Availability::BlockedByPolicy
            );
            assert_eq!(
                cat.native_action(route, c::Feature::StructuredEvents, 3),
                Err(c::Error::Blocked)
            );
        }
    }
    #[test]
    fn foreign_scope_release_and_duplicate_evidence_rejected() {
        let v = verified();
        let mut cat = c::Catalog::new(v.clone(), 3).unwrap();
        let mut o = obs(&v, c::Feature::Hooks, ai_domain::Support::Supported);
        o.release = "different".into();
        assert_eq!(cat.record(o, 3), Err(c::Error::Scope));
        let mut o = obs(&v, c::Feature::Hooks, ai_domain::Support::Supported);
        o.scope.conversation = ConversationId::parse("other").unwrap();
        assert_eq!(cat.record(o, 3), Err(c::Error::Scope));
        let o = obs(&v, c::Feature::Hooks, ai_domain::Support::Unsupported);
        cat.record(o.clone(), 3).unwrap();
        assert_eq!(
            cat.row(c::Route::OfficialInteractiveCli, c::Feature::Hooks, 3)
                .availability,
            c::Availability::ProviderUnsupported
        );
        assert_eq!(cat.record(o, 3), Err(c::Error::Evidence));
    }
    #[test]
    fn refresh_requires_newer_observation_and_evidence() {
        let v = verified();
        let mut cat = c::Catalog::new(v.clone(), 3).unwrap();
        cat.record(obs(&v, c::Feature::Mcp, ai_domain::Support::Supported), 3)
            .unwrap();
        let mut o = obs(&v, c::Feature::Mcp, ai_domain::Support::Unsupported);
        o.evidence = evidence("new-observation");
        assert_eq!(cat.record(o.clone(), 3), Err(c::Error::Duplicate));
        o.observed_at_ms = 4;
        cat.record(o, 4).unwrap();
        assert_eq!(
            cat.row(c::Route::OfficialInteractiveCli, c::Feature::Mcp, 4)
                .availability,
            c::Availability::ProviderUnsupported
        );
        assert_eq!(
            cat.row(c::Route::OfficialInteractiveCli, c::Feature::Mcp, 3)
                .availability,
            c::Availability::Unknown
        );
    }
    #[test]
    fn invalidation_drops_observations_without_authorizing_actions() {
        let v = verified();
        let mut cat = c::Catalog::new(v.clone(), 3).unwrap();
        cat.record(
            obs(&v, c::Feature::Subagents, ai_domain::Support::Supported),
            3,
        )
        .unwrap();
        let mut changed = v.clone();
        changed.effective_config_review = evidence("changed");
        assert_eq!(cat.invalidate(&changed, 4), Err(c::Error::Scope));
        assert_eq!(
            cat.native_action(c::Route::OfficialInteractiveCli, c::Feature::Subagents, 4),
            Err(c::Error::Blocked)
        );
        assert!(
            cat.rows(c::Route::OfficialInteractiveCli, 4)
                .iter()
                .all(|r| !r.rustollama_automation)
        );
    }
}
