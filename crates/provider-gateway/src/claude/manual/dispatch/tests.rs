#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::super::authorization::{AccountObservation, Charge, NativeLogin};
use super::super::supervisor::{BackendError, Isolation, Launch, Observation};
use super::super::terminal_access::{self as t, Access, Binding, Privacy};
use super::super::{End, Handoff, ProcessRef, ReleaseProof, Review, SpawnProof, Target};
use super::*;
use crate::{AccountId, AccountSnapshot, AccountState, Billing, ProviderId};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use std::{
    cell::{Cell, RefCell},
    path::PathBuf,
    rc::Rc,
};
fn ev(s: &str) -> EvidenceId {
    EvidenceId::parse(s).unwrap()
}
fn attempt(s: &str) -> AttemptId {
    AttemptId::parse(s).unwrap()
}
fn account() -> AccountObservation {
    let root = if cfg!(windows) {
        "C:\\fixture"
    } else {
        "/fixture"
    };
    let owner = OwnerId::parse("owner").unwrap();
    let v = Verified {
        target: Target::new(
            PathBuf::from(root).join("claude"),
            PathBuf::from(root).join("project"),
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
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 100,
        },
        official_binary: ev("binary"),
        permitted_interactive_use: ev("terms"),
        subscription_no_extra_charge: ev("billing"),
        effective_config_review: ev("config"),
        workspace_review: ev("workspace"),
        observed_at_ms: 1,
        valid_until_ms: 80,
    };
    AccountObservation {
        verified: v,
        generation: 1,
        login_binding: ev("login"),
        isolation_evidence: ev("account-isolated"),
        login: NativeLogin::OfficialIsolated,
        charge: Charge::VerifiedNoExtraCharge,
        observed_at_ms: 1,
        valid_until_ms: 80,
    }
}
fn request(e: &str) -> Request {
    let v = account().verified;
    Request {
        route: Route::OfficialInteractiveCli,
        origin: Origin::LocalHuman,
        account: v.account.key,
        scope: v.account.scope,
        evidence: ev(e),
    }
}
fn process() -> ProcessRef {
    ProcessRef {
        pid: 42,
        start_identity: 99,
    }
}
#[derive(Default)]
struct State {
    prepare: usize,
    resume: usize,
    stop: usize,
    revoke: usize,
    grant: usize,
    inspects: usize,
    revoke_on_prepare: bool,
    release: Option<ReleaseProof>,
    surface: Option<t::Observation>,
}
struct Mock {
    now: Rc<Cell<u64>>,
    state: Rc<RefCell<State>>,
    live: Rc<RefCell<AccountObservation>>,
}
impl Host for Mock {
    fn inspect(&mut self, v: &Verified) -> Result<Isolation, BackendError> {
        self.state.borrow_mut().inspects += 1;
        Ok(Isolation {
            verified: v.clone(),
            native_login_only: true,
            no_transcript_retention: true,
            no_model_input: true,
            no_shell_or_headless: true,
            isolated_account_config: true,
            process_tree_contained: true,
            evidence: ev("platform"),
        })
    }
    fn launch(&mut self, _: &Handoff, _: &Isolation) -> Result<Launch, BackendError> {
        panic!("no legacy launch")
    }
    fn staged_now_ms(&self) -> Result<u64, BackendError> {
        Ok(self.now.get())
    }
    fn prepare_suspended(&mut self, h: &Handoff, _: &Isolation) -> Result<Launch, BackendError> {
        let mut s = self.state.borrow_mut();
        s.prepare += 1;
        let b = Binding {
            review: h.review().clone(),
            process: process(),
            surface: ev("surface"),
            privacy: Privacy {
                human_surface_only: true,
                no_raw_replay: true,
                no_capture_or_export: true,
                no_model_input_or_output: true,
                no_clipboard_bridge: true,
                no_automatic_input: true,
            },
        };
        s.surface = Some(t::Observation::Bound {
            binding: b,
            access: Access::Sealed,
        });
        if s.revoke_on_prepare {
            self.live.borrow_mut().login = NativeLogin::Revoked;
        }
        Ok(Launch::Spawned(SpawnProof {
            review: h.review().clone(),
            process: process(),
            observed_target: h.target().clone(),
            evidence: ev("spawn"),
        }))
    }
    fn resume_suspended(
        &mut self,
        p: &SpawnProof,
        _: &Isolation,
    ) -> Result<SpawnProof, BackendError> {
        self.state.borrow_mut().resume += 1;
        let mut p = p.clone();
        p.evidence = ev("resume");
        Ok(p)
    }
    fn terminal_status(&mut self, _: &Review) -> Result<t::Observation, BackendError> {
        Ok(self
            .state
            .borrow()
            .surface
            .clone()
            .unwrap_or(t::Observation::Unknown))
    }
    fn terminal_grant(
        &mut self,
        b: &Binding,
        until_ms: u64,
    ) -> Result<t::Observation, BackendError> {
        let mut s = self.state.borrow_mut();
        s.grant += 1;
        let o = t::Observation::Bound {
            binding: b.clone(),
            access: Access::HumanOnly { until_ms },
        };
        s.surface = Some(o.clone());
        Ok(o)
    }
    fn terminal_revoke(&mut self, _: &Review) -> Result<(), BackendError> {
        self.state.borrow_mut().revoke += 1;
        Ok(())
    }
    fn stop(&mut self, _: &Review, _: Option<&ProcessRef>) -> Result<(), BackendError> {
        self.state.borrow_mut().stop += 1;
        Ok(())
    }
    fn observe(&mut self, _: &Review) -> Result<Observation, BackendError> {
        Ok(self
            .state
            .borrow()
            .release
            .clone()
            .map_or_else(|| Observation::Alive(process()), Observation::Released))
    }
}
struct Source(Rc<RefCell<AccountObservation>>);
impl Authority for Source {
    fn current(
        &mut self,
        _: &AccountKey,
        _: &Scope,
    ) -> Result<AccountObservation, authorization::Error> {
        Ok(self.0.borrow().clone())
    }
}
type D = Dispatcher<AuthorizedHost<Mock, Source>>;
struct Fixture {
    _d: tempfile::TempDir,
    dispatcher: D,
    now: Rc<Cell<u64>>,
    state: Rc<RefCell<State>>,
    live: Rc<RefCell<AccountObservation>>,
}
fn setup() -> Fixture {
    let d = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(d.path()).unwrap();
    let now = Rc::new(Cell::new(1));
    let state = Rc::new(RefCell::new(State::default()));
    let live = Rc::new(RefCell::new(account()));
    let pin = Pin::new(account(), 1).unwrap();
    let mock = Mock {
        now: now.clone(),
        state: state.clone(),
        live: live.clone(),
    };
    let auth = AuthorizedHost::new(mock, Source(live.clone()), pin.clone(), 1).unwrap();
    let supervisor = Supervisor::durable_terminal(
        auth,
        EpochId::parse("epoch").unwrap(),
        1,
        Journal::open(&root).unwrap(),
    )
    .unwrap();
    Fixture {
        _d: d,
        dispatcher: Dispatcher::from_supervisor(supervisor, pin).unwrap(),
        now,
        state,
        live,
    }
}
fn preview(f: &mut Fixture, e: &str) -> Ticket {
    f.now.set(2);
    f.dispatcher
        .preview(request(e), attempt("attempt"), 20, 2)
        .unwrap()
}
fn release(f: &mut Fixture, ticket: &Ticket) {
    let r = ticket.preview.review.clone();
    let mut s = f.state.borrow_mut();
    s.release = Some(ReleaseProof {
        review: r.clone(),
        process: Some(process()),
        end: End::ProcessTreeReleased,
        evidence: ev("released"),
        reconciliation: Some(ev("reconciled")),
    });
    s.surface = Some(t::Observation::Absent {
        review: r,
        evidence: ev("terminal-absent"),
    });
}
#[test]
fn rejects_disallowed_routes_and_origins_before_inspection() {
    let mut f = setup();
    for route in [Route::AgentSdk, Route::HeadlessCli, Route::BillableApi] {
        let mut r = request("request");
        r.route = route;
        assert!(matches!(
            f.dispatcher.preview(r, attempt("a"), 20, 2),
            Err(Error::Policy)
        ));
    }
    for origin in [Origin::Model, Origin::Scheduled, Origin::Remote] {
        let mut r = request("request");
        r.origin = origin;
        assert!(matches!(
            f.dispatcher.preview(r, attempt("a"), 20, 2),
            Err(Error::Policy)
        ));
    }
    assert_eq!(f.state.borrow().inspects, 0);
    assert!(f.dispatcher.can_reselect());
}
#[test]
fn rejects_foreign_account_scope_and_source_evidence() {
    let mut f = setup();
    let mut r = request("request");
    r.account.account = AccountId::parse("foreign").unwrap();
    assert!(matches!(
        f.dispatcher.preview(r, attempt("a"), 20, 2),
        Err(Error::Scope)
    ));
    let mut r = request("request");
    r.scope.conversation = ConversationId::parse("foreign").unwrap();
    assert!(matches!(
        f.dispatcher.preview(r, attempt("a"), 20, 2),
        Err(Error::Scope)
    ));
    assert!(matches!(
        f.dispatcher.preview(request("login"), attempt("a"), 20, 2),
        Err(Error::Evidence)
    ));
    assert_eq!(f.state.borrow().inspects, 0);
}
#[test]
fn single_ticket_and_distinct_confirmation_before_any_effect() {
    let mut f = setup();
    let t = preview(&mut f, "request");
    assert!(!f.dispatcher.can_reselect());
    assert!(matches!(
        f.dispatcher
            .preview(request("second"), attempt("a2"), 20, 2),
        Err(Error::Busy)
    ));
    assert_eq!(
        f.dispatcher.confirm(&t, ev("request"), 2),
        Err(Error::Evidence)
    );
    let mut wrong = t.clone();
    wrong.preview.review.serial += 1;
    assert_eq!(
        f.dispatcher.confirm(&wrong, ev("confirm"), 2),
        Err(Error::Correlation)
    );
    assert_eq!(f.state.borrow().prepare, 0);
    f.now.set(3);
    f.dispatcher.confirm(&t, ev("confirm"), 3).unwrap();
    assert_eq!(
        f.dispatcher.confirm(&t, ev("confirm"), 3),
        Err(Error::Correlation)
    );
    assert_eq!(f.state.borrow().prepare, 1);
    assert!(!f.dispatcher.status().can_accept_human_input);
}
#[test]
fn full_staged_lifecycle_requires_release_before_reselection() {
    let mut f = setup();
    let t = preview(&mut f, "request");
    f.now.set(3);
    f.dispatcher.confirm(&t, ev("confirm"), 3).unwrap();
    assert!(f.dispatcher.status().awaiting_resume);
    f.now.set(4);
    f.dispatcher.resume_prepared(&t, 4).unwrap();
    assert!(f.dispatcher.status().can_accept_human_input);
    assert_eq!(f.state.borrow().grant, 1);
    assert!(!f.dispatcher.can_reselect());
    f.now.set(5);
    f.dispatcher.stop(&t, 5).unwrap();
    assert!(!f.dispatcher.can_reselect());
    release(&mut f, &t);
    f.now.set(6);
    assert_eq!(f.dispatcher.tick(6).unwrap().phase, Phase::Idle);
    assert!(f.dispatcher.can_reselect());
    assert_eq!(f.state.borrow().stop, 1);
    assert_eq!(f.dispatcher.stop(&t, 6), Err(Error::Correlation));
}
#[test]
fn withdrawn_request_evidence_cannot_be_reused() {
    let mut f = setup();
    let t = preview(&mut f, "request");
    f.dispatcher.withdraw(&t).unwrap();
    assert!(f.dispatcher.can_reselect());
    assert!(matches!(
        f.dispatcher
            .preview(request("request"), attempt("next"), 20, 2),
        Err(Error::Evidence)
    ));
    assert_eq!(
        f.dispatcher.confirm(&t, ev("confirm"), 2),
        Err(Error::Correlation)
    );
    assert_eq!(f.state.borrow().prepare, 0);
}
#[test]
fn failed_confirmation_after_revocation_is_not_replayed() {
    let mut f = setup();
    let t = preview(&mut f, "request");
    f.live.borrow_mut().login = NativeLogin::Revoked;
    f.now.set(3);
    assert!(f.dispatcher.confirm(&t, ev("confirm"), 3).is_err());
    assert_eq!(
        f.dispatcher.confirm(&t, ev("confirm"), 3),
        Err(Error::Correlation)
    );
    assert_eq!(f.state.borrow().prepare, 0);
}
#[test]
fn revoke_during_prepare_retains_receipt_and_immediately_stops() {
    let mut f = setup();
    let t = preview(&mut f, "request");
    f.state.borrow_mut().revoke_on_prepare = true;
    f.now.set(3);
    assert!(f.dispatcher.confirm(&t, ev("confirm"), 3).is_err());
    assert_eq!(f.dispatcher.status().phase, Phase::Uncertain);
    assert!(!f.dispatcher.status().awaiting_resume);
    assert!(!f.dispatcher.status().can_accept_human_input);
    assert!(!f.dispatcher.can_reselect());
    let s = f.state.borrow();
    assert_eq!((s.prepare, s.resume, s.stop, s.revoke), (1, 0, 1, 1));
    let raw = std::fs::read_to_string(f._d.path().join("claude-manual.lifecycle")).unwrap();
    assert!(raw.contains(" spawn "));
    assert!(raw.contains(" stop "));
    assert!(!raw.contains(" resume "));
}
#[test]
fn replay_history_is_bounded_and_fails_closed() {
    let mut f = setup();
    for i in 0..1024 {
        f.dispatcher.consume(&ev(&format!("receipt-{i}"))).unwrap();
    }
    assert!(matches!(
        f.dispatcher.preview(request("new"), attempt("a"), 20, 2),
        Err(Error::Limit)
    ));
    assert_eq!(f.state.borrow().inspects, 0);
}

mod daemon_control {
    use super::super::control::{self as c, Control, Principal, Stage};
    use super::*;
    type Controller = Control<AuthorizedHost<Mock, Source>>;
    fn principal() -> Principal {
        Principal {
            owner: account().verified.account.key.owner,
            connection: ev("connection"),
        }
    }
    fn controller() -> (
        tempfile::TempDir,
        Controller,
        Rc<Cell<u64>>,
        Rc<RefCell<State>>,
    ) {
        let f = setup();
        let control =
            Control::new(f.dispatcher, EpochId::parse("daemon-epoch").unwrap(), 1).unwrap();
        (f._d, control, f.now, f.state)
    }
    fn open(c: &mut Controller, now: &Cell<u64>, p: &Principal, evidence: &str) -> c::SessionKey {
        now.set(2);
        c.open(
            p.clone(),
            account().verified.account.scope,
            attempt("attempt"),
            ev(evidence),
            20,
            2,
        )
        .unwrap()
    }
    #[test]
    fn isolated_client_and_epoch_keys() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        let mut other = p.clone();
        other.connection = ev("other-connection");
        assert_eq!(c.snapshot(&other), Err(c::Error::Busy));
        assert_eq!(
            c.confirm(&other, &key, 1, ev("confirm"), 2),
            Err(c::Error::Principal)
        );
        let mut wrong = p.clone();
        wrong.owner = OwnerId::parse("other").unwrap();
        assert_eq!(c.snapshot(&wrong), Err(c::Error::Principal));
        assert_eq!(state.borrow().prepare, 0);
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Review);
    }
    #[test]
    fn redacted_status_and_ordered_confirm_resume() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        let snapshot = c.snapshot(&p).unwrap();
        assert!(snapshot.can_confirm);
        assert!(!snapshot.human_input_observed);
        now.set(3);
        c.confirm(&p, &key, 1, ev("confirm"), 3).unwrap();
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Suspended);
        assert_eq!(c.resume_prepared(&p, &key, 1, 3), Err(c::Error::Sequence));
        now.set(4);
        c.resume_prepared(&p, &key, 2, 4).unwrap();
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Interactive);
        assert!(c.snapshot(&p).unwrap().human_input_observed);
        assert_eq!(state.borrow().resume, 1);
        let redacted = format!("{:?}", c.snapshot(&p).unwrap());
        for hidden in [
            "fixture",
            "platform",
            "native-login",
            "pid",
            "surface",
            "workspace",
        ] {
            assert!(!redacted.contains(hidden));
        }
    }
    #[test]
    fn disconnect_during_review_withdraws_without_effect() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        now.set(3);
        c.disconnected(&p, 3).unwrap();
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Idle);
        assert_eq!(
            c.confirm(&p, &key, 1, ev("confirm"), 3),
            Err(c::Error::Session)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn disconnect_after_prepare_stops_and_never_adopts() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        now.set(3);
        c.confirm(&p, &key, 1, ev("confirm"), 3).unwrap();
        now.set(4);
        c.disconnected(&p, 4).unwrap();
        let s = c.snapshot(&p).unwrap();
        assert_eq!(s.stage, Stage::Stopping);
        assert!(s.disconnected);
        assert!(!s.can_resume);
        assert_eq!(c.resume_prepared(&p, &key, 2, 4), Err(c::Error::Principal));
        let mut next = p.clone();
        next.connection = ev("reconnected");
        assert_eq!(c.snapshot(&next), Err(c::Error::Busy));
        c.poll(4).unwrap();
        assert_eq!(state.borrow().stop, 1);
        assert_eq!(state.borrow().revoke, 1);
        assert_eq!(state.borrow().resume, 0);
    }
    #[test]
    fn expired_review_is_withdrawn_and_key_never_reused() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        now.set(20);
        c.poll(20).unwrap();
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Idle);
        let next = c
            .open(
                p.clone(),
                account().verified.account.scope,
                attempt("second"),
                ev("new-request"),
                40,
                20,
            )
            .unwrap();
        assert_ne!(key, next);
        assert!(next.serial() > key.serial());
        assert_eq!(
            c.confirm(&p, &key, 1, ev("confirm"), 20),
            Err(c::Error::Session)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn disconnect_and_poll_after_release_never_reopen_old_ticket() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        now.set(3);
        c.confirm(&p, &key, 1, ev("confirm"), 3).unwrap();
        now.set(4);
        c.disconnected(&p, 4).unwrap();
        let review = match state.borrow().surface.clone().unwrap() {
            t::Observation::Bound { binding, .. } => binding.review,
            _ => panic!("fixture"),
        };
        {
            let mut s = state.borrow_mut();
            s.release = Some(ReleaseProof {
                review: review.clone(),
                process: Some(process()),
                end: End::ProcessTreeReleased,
                evidence: ev("released"),
                reconciliation: Some(ev("reconciled")),
            });
            s.surface = Some(t::Observation::Absent {
                review,
                evidence: ev("terminal-absent"),
            });
        }
        now.set(5);
        c.poll(5).unwrap();
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Idle);
        assert_eq!(c.resume_prepared(&p, &key, 2, 5), Err(c::Error::Session));
    }
    #[test]
    fn rollback_requests_cleanup_and_blocks_future_admission() {
        let (_d, mut c, now, state) = controller();
        let p = principal();
        let key = open(&mut c, &now, &p, "request");
        now.set(3);
        c.confirm(&p, &key, 1, ev("confirm"), 3).unwrap();
        assert_eq!(c.poll(2), Err(c::Error::Clock));
        assert_eq!(state.borrow().stop, 1);
        assert!(!c.snapshot(&p).unwrap().human_input_observed);
        assert_eq!(c.snapshot(&p).unwrap().stage, Stage::Uncertain);
    }
}

mod ipc_wire {
    use super::super::control::{Control, Principal, wire as w};
    use super::*;
    type Controller = Control<AuthorizedHost<Mock, Source>>;
    struct Auth {
        now: Rc<Cell<u64>>,
        count: usize,
        denied: bool,
        foreign: bool,
        expired: bool,
        replay: bool,
        wrong_epoch: bool,
        wrong_account: bool,
        wrong_review: bool,
        last_intent: Option<w::Intent>,
        defer: Rc<Cell<bool>>,
        closed: Rc<Cell<usize>>,
    }
    impl w::Authority for Auth {
        fn now_ms(&self) -> Result<u64, w::Error> {
            Ok(self.now.get())
        }
        fn authenticate_local_human(&mut self, _: &Principal) -> Result<(), w::Error> {
            if self.denied {
                Err(w::Error::Denied)
            } else {
                Ok(())
            }
        }
        fn poll_authorize(&mut self, intent: &w::Intent) -> Result<Option<w::Grant>, w::Error> {
            if self.defer.get() {
                Ok(None)
            } else {
                self.authorize(intent).map(Some)
            }
        }
        fn connection_closed(&mut self, _: &Principal) -> Result<(), w::Error> {
            self.closed.set(self.closed.get() + 1);
            Ok(())
        }
        fn authorize(&mut self, intent: &w::Intent) -> Result<w::Grant, w::Error> {
            self.count += 1;
            self.last_intent = Some(intent.clone());
            let mut bound = intent.clone();
            if self.wrong_review {
                match &mut bound.reviewed {
                    w::ReviewedTarget::Proposed(v) => v.valid_until_ms -= 1,
                    w::ReviewedTarget::Session(p) => p.review.expires_at_ms -= 1,
                }
            }
            if self.foreign {
                bound.sequence += 1;
            }
            if self.wrong_epoch {
                bound.worker_epoch = EpochId::parse("different-worker").unwrap();
            }
            if self.wrong_account {
                bound.account.account = AccountId::parse("different-account").unwrap();
            }
            let open = if matches!(&intent.action, w::Action::Open) {
                Some(w::OpenGrant {
                    attempt: attempt("wire-attempt"),
                    review_expires_at_ms: 20,
                })
            } else {
                None
            };
            Ok(w::Grant {
                intent: bound,
                evidence: ev(&format!(
                    "wire-{}",
                    if self.replay { 1 } else { self.count }
                )),
                valid_until_ms: if self.expired { self.now.get() } else { 40 },
                open,
            })
        }
    }
    fn setup_wire() -> (
        tempfile::TempDir,
        Controller,
        w::Connection,
        Auth,
        Rc<RefCell<State>>,
    ) {
        let f = setup();
        let now = f.now.clone();
        let p = Principal {
            owner: account().verified.account.key.owner,
            connection: ev("local-connection"),
        };
        let c = Control::new(f.dispatcher, EpochId::parse("wire-epoch").unwrap(), 1).unwrap();
        let connection = w::Connection::new(p, 1);
        let auth = Auth {
            now,
            count: 0,
            denied: false,
            foreign: false,
            expired: false,
            replay: false,
            wrong_epoch: false,
            wrong_account: false,
            wrong_review: false,
            last_intent: None,
            defer: Rc::new(Cell::new(false)),
            closed: Rc::new(Cell::new(0)),
        };
        (f._d, c, connection, auth, f.state)
    }
    fn message(seq: u64, action: serde_json::Value) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({"version":1,"sequence":seq,"action":action}))
            .unwrap()
    }
    fn call(
        c: &mut Controller,
        conn: &mut w::Connection,
        a: &mut Auth,
        seq: u64,
        action: serde_json::Value,
    ) -> Result<serde_json::Value, w::Error> {
        conn.handle(c, a, &message(seq, action))
            .map(|raw| serde_json::from_slice(&raw).unwrap())
    }
    fn open(c: &mut Controller, conn: &mut w::Connection, a: &mut Auth) -> serde_json::Value {
        a.now.set(2);
        let out = call(c, conn, a, 1, serde_json::json!({"op":"open"})).unwrap();
        assert_eq!(out["snapshot"]["stage"], "review");
        out["snapshot"]["session"].clone()
    }
    #[test]
    fn exact_protocol_and_no_client_authorization_fields() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        for input in [
            br#"{"version":1,"sequence":1,"action":{"op":"open","evidence":"fake"}}"#.as_slice(),
            br#"{"version":1,"sequence":1,"action":{"op":"status","prompt":"fixture"}}"#,
            br#"{"version":1,"sequence":1,"action":{"op":"open"},"now":2}"#,
            br#"{"version":1,"sequence":1,"sequence":2,"action":{"op":"status"}}"#,
            br#"{"version":1,"sequence":1,"action":{"op":"run","command":"fixture"}}"#,
            br#"{"version":1,"sequence":1,"action":{"op":"recover"}}"#,
        ] {
            assert_eq!(conn.handle(&mut c, &mut a, input), Err(w::Error::Frame));
        }
        assert_eq!(
            conn.handle(&mut c, &mut a, &vec![0; w::MAX_FRAME + 1]),
            Err(w::Error::Frame)
        );
        assert_eq!(
            conn.handle(
                &mut c,
                &mut a,
                br#"{"version":2,"sequence":1,"action":{"op":"status"}}"#
            ),
            Err(w::Error::Version)
        );
        assert_eq!(a.count, 0);
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn ordered_lifecycle_and_redacted_reply() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(3);
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                3,
                serde_json::json!({"op":"confirm","session":key})
            ),
            Err(w::Error::Sequence)
        );
        let out = call(
            &mut c,
            &mut conn,
            &mut a,
            2,
            serde_json::json!({"op":"confirm","session":key}),
        )
        .unwrap();
        assert_eq!(out["snapshot"]["stage"], "suspended");
        assert_eq!(out["snapshot"]["human_input_observed"], false);
        a.now.set(4);
        let out = call(
            &mut c,
            &mut conn,
            &mut a,
            3,
            serde_json::json!({"op":"resume","session":key}),
        )
        .unwrap();
        assert_eq!(out["snapshot"]["stage"], "interactive");
        let text = out.to_string();
        for hidden in [
            "fixture",
            "platform",
            "native-login",
            "pid",
            "surface",
            "workspace",
            "evidence",
        ] {
            assert!(!text.contains(hidden));
        }
        assert_eq!(state.borrow().resume, 1);
        assert_eq!(a.count, 3);
        a.now.set(5);
        call(
            &mut c,
            &mut conn,
            &mut a,
            4,
            serde_json::json!({"op":"stop","session":key}),
        )
        .unwrap();
        assert_eq!(state.borrow().stop, 1);
        assert_eq!(a.count, 3);
    }
    #[test]
    fn denied_and_expired_receipts_consume_message_sequence() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        a.now.set(2);
        a.foreign = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                1,
                serde_json::json!({"op":"open"})
            ),
            Err(w::Error::Denied)
        );
        a.foreign = false;
        a.expired = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                1,
                serde_json::json!({"op":"open"})
            ),
            Err(w::Error::Sequence)
        );
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"open"})
            ),
            Err(w::Error::Expired)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn stale_session_does_not_invoke_authority() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let mut key = open(&mut c, &mut conn, &mut a);
        key["epoch"] = serde_json::json!("old-worker");
        a.now.set(3);
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"confirm","session":key})
            ),
            Err(w::Error::Session)
        );
        assert_eq!(a.count, 1);
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn receipt_reuse_cannot_prepare() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(3);
        a.replay = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"confirm","session":key})
            ),
            Err(w::Error::Denied)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn authentication_loss_requests_cleanup_without_reopening() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(3);
        call(
            &mut c,
            &mut conn,
            &mut a,
            2,
            serde_json::json!({"op":"confirm","session":key}),
        )
        .unwrap();
        a.denied = true;
        a.now.set(4);
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                3,
                serde_json::json!({"op":"status"})
            ),
            Err(w::Error::Denied)
        );
        assert_eq!(state.borrow().stop, 1);
        assert_eq!(state.borrow().revoke, 1);
        a.denied = false;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                4,
                serde_json::json!({"op":"status"})
            ),
            Err(w::Error::Closed)
        );
        conn.disconnect(&mut c).unwrap();
        assert_eq!(state.borrow().stop, 1);
    }
    #[test]
    fn failed_delivery_disconnect_stops_even_after_confirm() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(3);
        call(
            &mut c,
            &mut conn,
            &mut a,
            2,
            serde_json::json!({"op":"confirm","session":key}),
        )
        .unwrap();
        conn.disconnect(&mut c).unwrap();
        assert_eq!(state.borrow().stop, 1);
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                3,
                serde_json::json!({"op":"resume","session":key})
            ),
            Err(w::Error::Closed)
        );
    }

    #[test]
    fn grant_is_bound_to_selected_account_and_worker_epoch() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        a.now.set(2);
        a.wrong_epoch = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                1,
                serde_json::json!({"op":"open"})
            ),
            Err(w::Error::Denied)
        );
        a.wrong_epoch = false;
        a.wrong_account = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"open"})
            ),
            Err(w::Error::Denied)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn broker_sees_exact_private_target_and_review() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        let opened = a.last_intent.as_ref().unwrap();
        assert!(
            matches!(&opened.reviewed,w::ReviewedTarget::Proposed(v) if v==&account().verified)
        );
        a.now.set(3);
        call(
            &mut c,
            &mut conn,
            &mut a,
            2,
            serde_json::json!({"op":"confirm","session":key}),
        )
        .unwrap();
        let confirmed = a.last_intent.as_ref().unwrap();
        assert!(
            matches!(&confirmed.reviewed,w::ReviewedTarget::Session(p) if
            p.review.verified==account().verified&&p.review.expires_at_ms==20&&p.isolation.evidence==ev("platform"))
        );
        a.now.set(4);
        call(
            &mut c,
            &mut conn,
            &mut a,
            3,
            serde_json::json!({"op":"resume","session":key}),
        )
        .unwrap();
        assert!(
            matches!(&a.last_intent.as_ref().unwrap().reviewed,w::ReviewedTarget::Session(p) if p.review.verified==account().verified)
        );
        assert_eq!(state.borrow().resume, 1);
    }
    #[test]
    fn modified_private_review_is_not_an_authorization() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(3);
        a.wrong_review = true;
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"confirm","session":key})
            ),
            Err(w::Error::Denied)
        );
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn expired_review_never_invokes_confirmation_broker() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let key = open(&mut c, &mut conn, &mut a);
        a.now.set(20);
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"confirm","session":key})
            ),
            Err(w::Error::Expired)
        );
        assert_eq!(a.count, 1);
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn status_withdraws_expired_preview_without_claiming_input() {
        let (_d, mut c, mut conn, mut a, state) = setup_wire();
        let _key = open(&mut c, &mut conn, &mut a);
        a.now.set(20);
        let out = call(
            &mut c,
            &mut conn,
            &mut a,
            2,
            serde_json::json!({"op":"status"}),
        )
        .unwrap();
        assert_eq!(out["snapshot"]["stage"], "idle");
        assert_eq!(out["snapshot"]["sampled_at_ms"], 20);
        assert_eq!(out["snapshot"]["can_confirm"], false);
        assert_eq!(state.borrow().prepare, 0);
    }
    #[test]
    fn connection_cannot_migrate_to_another_worker() {
        let (_d, mut c, mut conn, mut a, _) = setup_wire();
        let _key = open(&mut c, &mut conn, &mut a);
        let f = setup();
        let mut other =
            Control::new(f.dispatcher, EpochId::parse("another-epoch").unwrap(), 1).unwrap();
        assert_eq!(
            call(
                &mut other,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"status"})
            ),
            Err(w::Error::Session)
        );
        assert_eq!(
            call(
                &mut c,
                &mut conn,
                &mut a,
                2,
                serde_json::json!({"op":"status"})
            ),
            Err(w::Error::Closed)
        );
        assert_eq!(f.state.borrow().stop, 0);
        // Original worker still owns its preview and must be cleaned up by
        // its original transport owner, never through the new worker.
    }

    mod worker_transport {
        use super::*;
        use std::{
            collections::VecDeque,
            io::{self, Read, Write},
        };
        use w::worker::{Error, Progress, Worker};
        #[derive(Default)]
        struct Io {
            input: VecDeque<u8>,
            output: Vec<u8>,
            eof: bool,
            fail_write: bool,
            stall_write: bool,
        }
        #[derive(Clone)]
        struct Stream(Rc<RefCell<Io>>);
        impl Read for Stream {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                let mut s = self.0.borrow_mut();
                if let Some(b) = s.input.pop_front() {
                    out[0] = b;
                    Ok(1)
                } else if s.eof {
                    Ok(0)
                } else {
                    Err(io::ErrorKind::WouldBlock.into())
                }
            }
        }
        impl Write for Stream {
            fn write(&mut self, input: &[u8]) -> io::Result<usize> {
                let mut s = self.0.borrow_mut();
                if s.fail_write {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                if s.stall_write {
                    return Err(io::ErrorKind::WouldBlock.into());
                }
                s.output.push(input[0]);
                Ok(1)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        type W = Worker<AuthorizedHost<Mock, Source>, Auth, Stream>;
        fn principal(id: &str) -> Principal {
            Principal {
                owner: account().verified.account.key.owner,
                connection: ev(id),
            }
        }
        fn fixture() -> (
            tempfile::TempDir,
            W,
            Rc<Cell<u64>>,
            Rc<RefCell<State>>,
            Rc<RefCell<Io>>,
        ) {
            let (d, c, _, a, state) = setup_wire();
            let now = a.now.clone();
            let io = Rc::new(RefCell::new(Io::default()));
            let mut worker = Worker::new(c, a);
            worker
                .attach(Stream(io.clone()), principal("transport"))
                .unwrap();
            (d, worker, now, state, io)
        }
        fn deferred_fixture() -> (
            tempfile::TempDir,
            W,
            Rc<Cell<u64>>,
            Rc<RefCell<State>>,
            Rc<RefCell<Io>>,
            Rc<Cell<bool>>,
            Rc<Cell<usize>>,
        ) {
            let (d, c, _, a, state) = setup_wire();
            let now = a.now.clone();
            let defer = a.defer.clone();
            let closed = a.closed.clone();
            let io = Rc::new(RefCell::new(Io::default()));
            let mut worker = Worker::new(c, a);
            worker
                .attach(Stream(io.clone()), principal("deferred-transport"))
                .unwrap();
            (d, worker, now, state, io, defer, closed)
        }
        fn consume_input(worker: &mut W, io: &Rc<RefCell<Io>>) {
            for _ in 0..8192 {
                if io.borrow().input.is_empty() {
                    return;
                }
                worker.tick().unwrap();
            }
            panic!("fixture input not consumed");
        }
        #[test]
        fn approval_wait_does_not_execute_and_later_grant_is_single_use() {
            let (_d, mut worker, now, state, io, defer, _closed) = deferred_fixture();
            now.set(2);
            defer.set(true);
            send(&io, 1, serde_json::json!({"op":"open"}));
            consume_input(&mut worker, &io);
            for _ in 0..4 {
                assert_eq!(worker.tick().unwrap(), Progress::Pending);
            }
            assert!(io.borrow().output.is_empty());
            assert_eq!(state.borrow().prepare, 0);
            defer.set(false);
            let key = reply(&mut worker, &io)["snapshot"]["session"].clone();
            now.set(3);
            defer.set(true);
            send(&io, 2, serde_json::json!({"op":"confirm","session":key}));
            consume_input(&mut worker, &io);
            assert_eq!(worker.tick().unwrap(), Progress::Pending);
            assert_eq!(state.borrow().prepare, 0);
            defer.set(false);
            assert_eq!(reply(&mut worker, &io)["snapshot"]["stage"], "suspended");
            assert_eq!(state.borrow().prepare, 1);
        }
        #[test]
        fn deferred_confirmation_eof_cancels_without_prepare() {
            let (_d, mut worker, now, state, io, defer, closed) = deferred_fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            let key = reply(&mut worker, &io)["snapshot"]["session"].clone();
            now.set(3);
            defer.set(true);
            send(&io, 2, serde_json::json!({"op":"confirm","session":key}));
            consume_input(&mut worker, &io);
            io.borrow_mut().eof = true;
            assert_eq!(worker.tick().unwrap(), Progress::Disconnected);
            assert_eq!(closed.get(), 1);
            assert_eq!(state.borrow().prepare, 0);
            assert!(worker.quiescent());
        }
        #[test]
        fn deferred_confirmation_expiry_and_pipelining_are_fail_closed() {
            for expired in [true, false] {
                let (_d, mut worker, now, state, io, defer, closed) = deferred_fixture();
                now.set(2);
                send(&io, 1, serde_json::json!({"op":"open"}));
                let key = reply(&mut worker, &io)["snapshot"]["session"].clone();
                now.set(3);
                defer.set(true);
                send(&io, 2, serde_json::json!({"op":"confirm","session":key}));
                consume_input(&mut worker, &io);
                if expired {
                    now.set(20);
                } else {
                    io.borrow_mut().input.push_back(1);
                }
                assert!(worker.tick().is_err());
                assert_eq!(closed.get(), 1);
                assert_eq!(state.borrow().prepare, 0);
                assert!(!worker.connected());
            }
        }
        fn send(io: &Rc<RefCell<Io>>, seq: u64, action: serde_json::Value) {
            let body = message(seq, action);
            let mut s = io.borrow_mut();
            s.input.extend((body.len() as u32).to_be_bytes());
            s.input.extend(body);
        }
        fn reply(worker: &mut W, io: &Rc<RefCell<Io>>) -> serde_json::Value {
            for _ in 0..8192 {
                if worker.tick().unwrap() == Progress::ReplyDelivered {
                    let bytes = std::mem::take(&mut io.borrow_mut().output);
                    let size = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
                    assert_eq!(size, bytes.len() - 4);
                    return serde_json::from_slice(&bytes[4..]).unwrap();
                }
            }
            panic!("fixture did not deliver response");
        }
        #[test]
        fn fragmented_io_and_eof_withdraw_review() {
            let (_d, mut worker, now, state, io) = fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            assert_eq!(reply(&mut worker, &io)["snapshot"]["stage"], "review");
            io.borrow_mut().eof = true;
            assert_eq!(worker.tick().unwrap(), Progress::Disconnected);
            assert!(worker.quiescent());
            assert_eq!(state.borrow().prepare, 0);
            assert_eq!(
                worker.attach(Stream(io.clone()), principal("transport")),
                Err(Error::Denied)
            );
        }
        #[test]
        fn oversized_header_closes_before_body() {
            let (_d, mut worker, _, state, io) = fixture();
            io.borrow_mut()
                .input
                .extend(((w::MAX_FRAME + 1) as u32).to_be_bytes());
            io.borrow_mut().input.push_back(42);
            for _ in 0..3 {
                worker.tick().unwrap();
            }
            assert_eq!(worker.tick(), Err(Error::Frame));
            assert_eq!(io.borrow().input.len(), 1);
            assert!(!worker.connected());
            assert_eq!(state.borrow().prepare, 0);
        }
        #[test]
        fn partial_frame_deadline_does_not_reset() {
            let (_d, mut worker, now, _, io) = fixture();
            io.borrow_mut().input.push_back(0);
            worker.tick().unwrap();
            now.set(5000);
            io.borrow_mut().input.push_back(0);
            worker.tick().unwrap();
            now.set(5001);
            assert_eq!(worker.tick(), Err(Error::Timeout));
            assert!(!worker.connected());
        }
        #[test]
        fn failed_confirm_reply_stops_and_keeps_polling() {
            let (_d, mut worker, now, state, io) = fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            let key = reply(&mut worker, &io)["snapshot"]["session"].clone();
            now.set(3);
            send(&io, 2, serde_json::json!({"op":"confirm","session":key}));
            io.borrow_mut().fail_write = true;
            for _ in 0..4096 {
                match worker.tick() {
                    Err(Error::Transport) => break,
                    Ok(_) => {}
                    other => panic!("{other:?}"),
                }
            }
            assert!(!worker.connected());
            assert!(!worker.quiescent());
            assert_eq!(state.borrow().stop, 1);
            assert_eq!(state.borrow().resume, 0);
            assert_eq!(worker.tick().unwrap(), Progress::Idle);
        }
        #[test]
        fn shutdown_closes_and_disallows_reconnect() {
            let (_d, mut worker, now, state, io) = fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            reply(&mut worker, &io);
            worker.shutdown().unwrap();
            assert!(worker.quiescent());
            assert_eq!(
                worker.attach(Stream(io.clone()), principal("another")),
                Err(Error::Closed)
            );
            assert_eq!(worker.tick().unwrap(), Progress::Idle);
            assert_eq!(state.borrow().prepare, 0);
        }
        #[test]
        fn recovery_is_not_available_to_a_connected_peer() {
            let (_d, mut worker, _, state, _io) = fixture();
            assert_eq!(worker.recover(), Err(Error::Busy));
            assert_eq!(state.borrow().prepare, 0);
            worker.close().unwrap();
            assert_eq!(worker.recover(), Err(Error::Uncertain));
            assert!(worker.quiescent());
        }
        #[test]
        fn response_timeout_after_confirm_requests_stop() {
            let (_d, mut worker, now, state, io) = fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            let key = reply(&mut worker, &io)["snapshot"]["session"].clone();
            now.set(3);
            send(&io, 2, serde_json::json!({"op":"confirm","session":key}));
            io.borrow_mut().stall_write = true;
            for _ in 0..4096 {
                worker.tick().unwrap();
                if state.borrow().prepare == 1 {
                    break;
                }
            }
            assert_eq!(state.borrow().prepare, 1);
            // The account fixture expires at 80, so advance beyond both
            // entitlement and frame deadline; neither permits more input.
            now.set(5003);
            assert!(worker.tick().is_err());
            assert!(!worker.connected());
            assert_eq!(state.borrow().resume, 0);
            assert!(state.borrow().stop >= 1);
        }
        #[test]
        fn rollback_closes_and_latches_admission() {
            let (_d, mut worker, now, _, io) = fixture();
            now.set(2);
            send(&io, 1, serde_json::json!({"op":"open"}));
            reply(&mut worker, &io);
            now.set(1);
            assert_eq!(worker.tick(), Err(Error::Clock));
            assert!(!worker.connected());
            assert_eq!(
                worker.attach(Stream(io.clone()), principal("another")),
                Err(Error::Closed)
            );
        }
    }
}
