#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_domain::{ConversationId, EvidenceId, OwnerId, WorkspaceId};
use ai_provider_gateway::claude::manual::*;
use ai_provider_gateway::claude::manual::{
    authorization as a, journal::Lifecycle, supervisor as s, terminal_access as t,
};
use ai_provider_gateway::{
    AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope,
};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};
fn ev(v: &str) -> EvidenceId {
    EvidenceId::parse(v).unwrap()
}
fn verified() -> Verified {
    let root = if cfg!(windows) {
        "C:\\fixture"
    } else {
        "/fixture"
    };
    let owner = OwnerId::parse("owner").unwrap();
    Verified {
        target: Target::new(
            PathBuf::from(root).join("claude"),
            PathBuf::from(root).join("workspace"),
            "fixture".into(),
            [1; 32],
            [2; 32],
        )
        .unwrap(),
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
        official_binary: ev("binary"),
        permitted_interactive_use: ev("terms"),
        subscription_no_extra_charge: ev("billing"),
        effective_config_review: ev("config"),
        workspace_review: ev("workspace"),
        observed_at_ms: 1,
        valid_until_ms: 80,
    }
}
fn account() -> a::AccountObservation {
    a::AccountObservation {
        verified: verified(),
        generation: 1,
        login_binding: ev("native-login"),
        isolation_evidence: ev("account-isolated"),
        login: a::NativeLogin::OfficialIsolated,
        charge: a::Charge::VerifiedNoExtraCharge,
        observed_at_ms: 1,
        valid_until_ms: 80,
    }
}
fn process() -> ProcessRef {
    ProcessRef {
        pid: 7,
        start_identity: 11,
    }
}
fn isolation(v: &Verified) -> s::Isolation {
    s::Isolation {
        verified: v.clone(),
        native_login_only: true,
        no_transcript_retention: true,
        no_model_input: true,
        no_shell_or_headless: true,
        isolated_account_config: true,
        process_tree_contained: true,
        evidence: ev("platform-isolation"),
    }
}
fn handoff(v: &Verified) -> Handoff {
    let mut g = Gate::new(EpochId::parse("epoch").unwrap(), 1);
    let r = g
        .preview(AttemptId::parse("attempt").unwrap(), v.clone(), 20, 2)
        .unwrap();
    g.confirm(
        Confirmation {
            review: r,
            evidence: ev("confirm"),
        },
        v,
        3,
    )
    .unwrap()
}
struct Source {
    live: Rc<RefCell<a::AccountObservation>>,
    reads: Rc<Cell<usize>>,
}
impl a::Authority for Source {
    fn current(
        &mut self,
        key: &AccountKey,
        scope: &Scope,
    ) -> Result<a::AccountObservation, a::Error> {
        self.reads.set(self.reads.get() + 1);
        let v = self.live.borrow().clone();
        if &v.verified.account.key != key || &v.verified.account.scope != scope {
            return Err(a::Error::Identity);
        }
        Ok(v)
    }
}
#[derive(Default)]
struct Effects {
    inspect: usize,
    prepare: usize,
    resume: usize,
    grant: usize,
    revoke: usize,
    stop: usize,
    observe: usize,
    reconcile: usize,
}
struct Host {
    now: Rc<Cell<u64>>,
    effects: Rc<RefCell<Effects>>,
    live: Rc<RefCell<a::AccountObservation>>,
    revoke_during_resume: bool,
}
impl s::Host for Host {
    fn inspect(&mut self, v: &Verified) -> Result<s::Isolation, s::BackendError> {
        self.effects.borrow_mut().inspect += 1;
        Ok(isolation(v))
    }
    fn launch(&mut self, _: &Handoff, _: &s::Isolation) -> Result<s::Launch, s::BackendError> {
        panic!("legacy route must not be used")
    }
    fn staged_now_ms(&self) -> Result<u64, s::BackendError> {
        Ok(self.now.get())
    }
    fn prepare_suspended(
        &mut self,
        h: &Handoff,
        _: &s::Isolation,
    ) -> Result<s::Launch, s::BackendError> {
        self.effects.borrow_mut().prepare += 1;
        Ok(s::Launch::Spawned(SpawnProof {
            review: h.review().clone(),
            process: process(),
            observed_target: h.target().clone(),
            evidence: ev("spawn"),
        }))
    }
    fn resume_suspended(
        &mut self,
        p: &SpawnProof,
        _: &s::Isolation,
    ) -> Result<SpawnProof, s::BackendError> {
        self.effects.borrow_mut().resume += 1;
        if self.revoke_during_resume {
            self.live.borrow_mut().login = a::NativeLogin::Revoked;
        }
        let mut p = p.clone();
        p.evidence = ev("resume");
        Ok(p)
    }
    fn terminal_grant(
        &mut self,
        b: &t::Binding,
        until: u64,
    ) -> Result<t::Observation, s::BackendError> {
        self.effects.borrow_mut().grant += 1;
        Ok(t::Observation::Bound {
            binding: b.clone(),
            access: t::Access::HumanOnly { until_ms: until },
        })
    }
    fn terminal_revoke(&mut self, _: &Review) -> Result<(), s::BackendError> {
        self.effects.borrow_mut().revoke += 1;
        Ok(())
    }
    fn observe(&mut self, _: &Review) -> Result<s::Observation, s::BackendError> {
        self.effects.borrow_mut().observe += 1;
        Ok(s::Observation::Unknown)
    }
    fn reconcile(&mut self, _: &Review, _: &Lifecycle) -> Result<s::Observation, s::BackendError> {
        self.effects.borrow_mut().reconcile += 1;
        Ok(s::Observation::Unknown)
    }
    fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), s::BackendError> {
        self.effects.borrow_mut().stop += 1;
        Ok(())
    }
}
type Auth = a::AuthorizedHost<Host, Source>;
struct Fixture {
    auth: Auth,
    live: Rc<RefCell<a::AccountObservation>>,
    effects: Rc<RefCell<Effects>>,
    now: Rc<Cell<u64>>,
    reads: Rc<Cell<usize>>,
}
fn setup(revoke_during_resume: bool) -> Fixture {
    let live = Rc::new(RefCell::new(account()));
    let effects = Rc::new(RefCell::new(Effects::default()));
    let now = Rc::new(Cell::new(3));
    let reads = Rc::new(Cell::new(0));
    let host = Host {
        now: now.clone(),
        effects: effects.clone(),
        live: live.clone(),
        revoke_during_resume,
    };
    let auth = a::AuthorizedHost::new(
        host,
        Source {
            live: live.clone(),
            reads: reads.clone(),
        },
        a::Pin::new(account(), 3).unwrap(),
        3,
    )
    .unwrap();
    Fixture {
        auth,
        live,
        effects,
        now,
        reads,
    }
}
fn spawn(f: &mut Fixture) -> SpawnProof {
    let v = verified();
    let h = handoff(&v);
    match s::Host::prepare_suspended(&mut f.auth, &h, &isolation(&v)).unwrap() {
        s::Launch::Spawned(p) => p,
        _ => panic!("fixture did not spawn"),
    }
}
#[test]
fn pin_requires_native_login_and_no_extra_charge() {
    for charge in [a::Charge::Unknown, a::Charge::AdditionalCharge] {
        let mut o = account();
        o.charge = charge;
        assert!(matches!(a::Pin::new(o, 3), Err(a::Error::Billing)));
    }
    for login in [
        a::NativeLogin::Unknown,
        a::NativeLogin::Expired,
        a::NativeLogin::Revoked,
        a::NativeLogin::OtherAccount,
    ] {
        let mut o = account();
        o.login = login;
        assert!(matches!(a::Pin::new(o, 3), Err(a::Error::Login)));
    }
}
#[test]
fn pin_rejects_foreign_provider_reused_evidence_and_short_lease() {
    let mut o = account();
    o.verified.account.key.provider = ProviderId::parse("codex").unwrap();
    assert!(matches!(a::Pin::new(o, 3), Err(a::Error::Identity)));
    let mut o = account();
    o.login_binding = o.verified.subscription_no_extra_charge.clone();
    assert!(matches!(a::Pin::new(o, 3), Err(a::Error::Evidence)));
    let mut o = account();
    o.valid_until_ms = 79;
    assert!(matches!(a::Pin::new(o, 3), Err(a::Error::Expired)));
}
#[test]
fn changed_generation_latches_denial_without_effect() {
    let mut f = setup(false);
    let v = verified();
    s::Host::inspect(&mut f.auth, &v).unwrap();
    f.live.borrow_mut().generation = 2;
    assert_eq!(
        s::Host::prepare_suspended(&mut f.auth, &handoff(&v), &isolation(&v)),
        Err(s::BackendError::Unavailable)
    );
    f.live.borrow_mut().generation = 1;
    assert_eq!(
        s::Host::inspect(&mut f.auth, &v),
        Err(s::BackendError::Unavailable)
    );
    assert_eq!(f.effects.borrow().prepare, 0);
}
#[test]
fn account_revocation_between_prepare_and_resume_still_allows_cleanup() {
    let mut f = setup(false);
    let p = spawn(&mut f);
    f.live.borrow_mut().login = a::NativeLogin::Revoked;
    assert_eq!(
        s::Host::resume_suspended(&mut f.auth, &p, &isolation(&verified())),
        Err(s::BackendError::Unavailable)
    );
    assert_eq!(f.effects.borrow().resume, 0);
    s::Host::terminal_revoke(&mut f.auth, &p.review).unwrap();
    s::Host::stop(&mut f.auth, &p.review, Some(&p.process)).unwrap();
    s::Host::observe(&mut f.auth, &p.review).unwrap();
    s::Host::reconcile(&mut f.auth, &p.review, &Lifecycle::default()).unwrap();
    let e = f.effects.borrow();
    assert_eq!((e.revoke, e.stop, e.observe, e.reconcile), (1, 1, 1, 1));
}
#[test]
fn revocation_during_resume_cannot_confirm_input() {
    let mut f = setup(true);
    let p = spawn(&mut f);
    assert_eq!(
        s::Host::resume_suspended(&mut f.auth, &p, &isolation(&verified())),
        Err(s::BackendError::UnknownEffect)
    );
    let binding = t::Binding {
        review: p.review.clone(),
        process: p.process.clone(),
        surface: ev("surface"),
        privacy: t::Privacy {
            human_surface_only: true,
            no_raw_replay: true,
            no_capture_or_export: true,
            no_model_input_or_output: true,
            no_clipboard_bridge: true,
            no_automatic_input: true,
        },
    };
    assert_eq!(
        s::Host::terminal_grant(&mut f.auth, &binding, 80),
        Err(s::BackendError::Unavailable)
    );
    assert_eq!(f.effects.borrow().resume, 1);
    assert_eq!(f.effects.borrow().grant, 0);
}
#[test]
fn expired_pin_or_clock_rollback_never_calls_native_effect() {
    let mut f = setup(false);
    let v = verified();
    f.now.set(80);
    assert_eq!(
        s::Host::prepare_suspended(&mut f.auth, &handoff(&v), &isolation(&v)),
        Err(s::BackendError::Unavailable)
    );
    assert_eq!(f.effects.borrow().prepare, 0);
    let mut f = setup(false);
    f.now.set(2);
    assert_eq!(
        s::Host::inspect(&mut f.auth, &v),
        Err(s::BackendError::Unavailable)
    );
    assert_eq!(f.effects.borrow().inspect, 0);
}
#[test]
fn fresh_authority_checked_before_and_after_preparation_and_no_legacy_launch() {
    let mut f = setup(false);
    let v = verified();
    let h = handoff(&v);
    assert_eq!(
        s::Host::launch(&mut f.auth, &h, &isolation(&v)),
        Err(s::BackendError::Unavailable)
    );
    let p = spawn(&mut f);
    assert_eq!(p.process, process());
    assert_eq!(f.reads.get(), 2);
    assert_eq!(f.effects.borrow().prepare, 1);
}
#[test]
fn gate_rejects_non_claude_provider() {
    let mut v = verified();
    v.account.key.provider = ProviderId::parse("codex").unwrap();
    let mut g = Gate::new(EpochId::parse("epoch").unwrap(), 1);
    assert_eq!(
        g.preview(AttemptId::parse("attempt").unwrap(), v, 20, 2),
        Err(Error::Identity)
    );
}
