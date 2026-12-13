#![cfg(feature = "scheduler-lab-operator")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::durable::{
    DurableScheduler,
    dispatch::{Execution, Executor, Grant, Step, job_binding},
    messages::{MessageStore, ResolvedMessage, prompt_digest},
    sqlite::SqliteCheckpointStore,
};
use ai_agent_core::scheduler::*;
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: None,
    }
}
fn job() -> Job {
    Job {
        id: "j".into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: prompt_digest("message").unwrap(),
        target: Target::Local {
            model: "fixture".into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 10,
            latest_start_ms: 20,
        }],
        missed: Missed::Skip,
        expires_ms: 100,
        max_tokens: 100,
        max_runtime_ms: 10,
        cost: None,
        max_attempts: 1,
        retry_delay_ms: 1,
        notify_local: true,
    }
}
struct Fixture {
    calls: usize,
    outcome: Execution,
}
impl Executor for Fixture {
    async fn execute(&mut self, m: ResolvedMessage, _: u64, _: u64) -> Execution {
        self.calls += 1;
        assert_eq!(m.text(), "message");
        self.outcome
    }
}
#[tokio::test]
async fn exact_grant_only_dispatches_due_once() {
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let g = Grant {
        job: j.id.clone(),
        binding_sha256: job_binding(&s, &j).unwrap().sha256,
        valid_until_ms: 90,
        worker: "w".into(),
    };
    let mut f = Fixture {
        calls: 0,
        outcome: Execution::Completed,
    };
    let mut wrong = g.clone();
    wrong.binding_sha256 = "wrong".into();
    assert!(q.dispatch_step(&s, &wrong, &m, &mut f, 10).await.is_err());
    assert!(matches!(
        q.dispatch_step(&s, &g, &m, &mut f, 1).await.unwrap(),
        Step::Idle { .. }
    ));
    assert!(matches!(
        q.dispatch_step(&s, &g, &m, &mut f, 10).await.unwrap(),
        Step::Completed { .. }
    ));
    assert_eq!(q.state(&s, "j", 10).unwrap(), State::Succeeded);
    assert!(matches!(
        q.dispatch_step(&s, &g, &m, &mut f, 11).await.unwrap(),
        Step::Idle { .. }
    ));
    assert_eq!(f.calls, 1);
}
#[tokio::test]
async fn uncertain_dispatch_is_not_replayed_after_restore() {
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let g = Grant {
        job: j.id.clone(),
        binding_sha256: job_binding(&s, &j).unwrap().sha256,
        valid_until_ms: 90,
        worker: "w".into(),
    };
    let mut f = Fixture {
        calls: 0,
        outcome: Execution::Uncertain,
    };
    assert!(matches!(
        q.dispatch_step(&s, &g, &m, &mut f, 10).await.unwrap(),
        Step::NeedsReview { .. }
    ));
    assert_eq!(q.state(&s, "j", 10).unwrap(), State::Unknown);
    let mut q = DurableScheduler::restore(q.into_store(), s.clone(), 11)
        .await
        .unwrap();
    assert!(q.dispatch_step(&s, &g, &m, &mut f, 11).await.is_err());
    assert_eq!(f.calls, 1);
}
#[test]
fn no_provider_or_snapshot_dispatch() {
    let s = scope();
    let mut j = job();
    j.context = Context::Snapshot([4; 32]);
    assert!(job_binding(&s, &j).is_err());
    j.context = Context::Live;
    j.target = Target::Provider {
        model: "m".into(),
        account: "a".into(),
    };
    assert!(job_binding(&s, &j).is_err());
}

#[tokio::test]
async fn cancelled_child_keeps_unknown_lease_and_no_replay() {
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let g = Grant {
        job: j.id.clone(),
        binding_sha256: job_binding(&s, &j).unwrap().sha256,
        valid_until_ms: 90,
        worker: "w".into(),
    };
    let mut f = Fixture {
        calls: 0,
        outcome: Execution::CancelledUncertain,
    };
    let step = q.dispatch_step(&s, &g, &m, &mut f, 10).await.unwrap();
    let Step::NeedsReview { lease } = step else {
        panic!("expected uncertainty")
    };
    assert_eq!(q.state(&s, "j", 10).unwrap(), State::Unknown);
    assert_eq!(q.uncertain_leases(&s).unwrap(), vec![lease]);
    assert!(q.dispatch_step(&s, &g, &m, &mut f, 11).await.is_err());
    assert_eq!(f.calls, 1);
}

#[tokio::test]
async fn read_only_binding_does_not_restore_or_advance_checkpoint() {
    use ai_agent_core::scheduler::durable::dispatch::inspect_binding;
    let s = scope();
    let j = job();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let before = q.generation().unwrap();
    drop(q);
    let b = inspect_binding(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        "j",
    )
    .await
    .unwrap();
    assert_eq!(b.model, "fixture");
    assert_eq!(b.sha256, job_binding(&s, &j).unwrap().sha256);
    let mut other = s.clone();
    other.workspace = WorkspaceId::parse("other").unwrap();
    assert!(
        inspect_binding(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &other,
            "j"
        )
        .await
        .is_err()
    );
    let mut store = SqliteCheckpointStore::open(&mut conn).await.unwrap();
    assert_eq!(
        store
            .history(&s, 0, 64)
            .await
            .unwrap()
            .records
            .last()
            .unwrap()
            .generation,
        before
    );
}

struct RejectHost {
    calls: usize,
}
impl Executor for RejectHost {
    fn preflight(
        &mut self,
        _: &ai_agent_core::scheduler::durable::dispatch::JobBinding,
        _: u64,
    ) -> ai_agent_core::scheduler::durable::dispatch::Result<()> {
        Err(ai_agent_core::scheduler::durable::dispatch::DispatchError::Denied)
    }
    async fn execute(&mut self, _: ResolvedMessage, _: u64, _: u64) -> Execution {
        self.calls += 1;
        Execution::Uncertain
    }
}
#[tokio::test]
async fn host_preflight_rejects_before_claim() {
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    let g = Grant {
        job: j.id.clone(),
        binding_sha256: job_binding(&s, &j).unwrap().sha256,
        valid_until_ms: 90,
        worker: "w".into(),
    };
    let mut f = RejectHost { calls: 0 };
    assert!(q.dispatch_step(&s, &g, &m, &mut f, 10).await.is_err());
    assert_eq!(q.state(&s, "j", 10).unwrap(), State::Pending);
    assert_eq!(f.calls, 0);
    assert!(q.uncertain_leases(&s).unwrap().is_empty());
}

fn controlled_live() -> ai_agent_core::scheduler::control::LiveEvidence {
    use ai_agent_core::scheduler::control::*;
    LiveEvidence {
        account_valid: true,
        broker_valid: true,
        cost: CostEvidence::LocalNoExtra,
        effect: Effect::ModelOnly,
        interactive_waiting: false,
    }
}
fn controlled_clock(wall: u64) -> ai_agent_core::scheduler::control::ClockSample {
    ai_agent_core::scheduler::control::ClockSample {
        session: "host".into(),
        monotonic_ms: wall,
        wall_ms: wall,
    }
}
fn exact_ask(r: &ai_tool_broker::Request) -> ai_tool_broker::Policy {
    use ai_tool_broker::{Decision, Policy, Rule};
    Policy::new(vec![Rule {
        scope: r.scope.clone(),
        action: r.action,
        decision: Decision::Ask,
        fingerprint: Some(r.fingerprint),
    }])
}
#[tokio::test]
async fn broker_controlled_message_requires_exact_approval_at_each_phase() {
    use ai_agent_core::scheduler::control::*;
    use ai_agent_core::scheduler::durable::broker_dispatch::CompletionEvidence;
    use ai_tool_broker::Policy;
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(
        &s,
        &j.id,
        j.revision,
        Budget {
            total_tokens: 100,
            total_runtime_ms: 10,
        },
    )
    .await
    .unwrap();
    q.add_grant_ref(
        &s,
        &j.id,
        GrantRef {
            id: "g".into(),
            due_ms: 10,
            revision: j.revision,
            policy: j.policy,
            target: j.target.clone(),
            valid_from_ms: 0,
            valid_until_ms: 90,
        },
    )
    .await
    .unwrap();
    let claim = ClaimRequest {
        job: j.id.clone(),
        due_ms: 10,
        worker: "w".into(),
        grant: "g".into(),
        clock: controlled_clock(10),
        evidence: controlled_live(),
    };
    assert!(
        q.broker_claim(&s, claim.clone(), None, &m, &Policy::default(), None)
            .await
            .is_err()
    );
    let req = q.broker_claim_request(&s, &claim).unwrap();
    let p = exact_ask(&req);
    assert!(
        q.broker_claim(&s, claim.clone(), None, &m, &p, None)
            .await
            .is_err()
    );
    let a = p.approve(&req, 9, 20).unwrap();
    let f = q
        .broker_claim(&s, claim, None, &m, &p, Some(a))
        .await
        .unwrap();
    let clock = controlled_clock(11);
    let live = controlled_live();
    let req = q.broker_start_request(&s, &f, &clock, live).unwrap();
    let p = exact_ask(&req);
    let a = p.approve(&req, 10, 20).unwrap();
    let message = q
        .broker_start(&s, &f, &clock, live, &m, &p, Some(a))
        .await
        .unwrap();
    assert_eq!(message.text(), "message");
    drop(message);
    let clock = controlled_clock(12);
    let usage = TokenUsage::Known(4);
    let req = q
        .broker_heartbeat_request(&s, &f, &clock, live, usage)
        .unwrap();
    let p = exact_ask(&req);
    let a = p.approve(&req, 11, 20).unwrap();
    q.broker_heartbeat(&s, &f, &clock, live, usage, &p, Some(a))
        .await
        .unwrap();
    let clock = controlled_clock(13);
    let evidence = CompletionEvidence {
        result_sha256: [9; 32],
        cumulative_tokens: 6,
        result_persisted: true,
        worker_released: true,
        release_evidence_sha256: None,
    };
    let req = q
        .broker_completion_request(&s, &f, &clock, live, &evidence)
        .unwrap();
    let p = exact_ask(&req);
    let a = p.approve(&req, 12, 20).unwrap();
    q.broker_complete(&s, &f, &clock, live, &evidence, &p, Some(a))
        .await
        .unwrap();
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Succeeded);
    assert!(
        q.broker_completion_request(&s, &f, &clock, live, &evidence)
            .is_err()
    );
}
#[tokio::test]
async fn broker_start_denial_quarantines_exact_fence_without_prompt() {
    use ai_agent_core::scheduler::control::*;
    use ai_tool_broker::Policy;
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(d.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(
        &s,
        &j.id,
        j.revision,
        Budget {
            total_tokens: 100,
            total_runtime_ms: 10,
        },
    )
    .await
    .unwrap();
    q.add_grant_ref(
        &s,
        &j.id,
        GrantRef {
            id: "g".into(),
            due_ms: 10,
            revision: j.revision,
            policy: j.policy,
            target: j.target.clone(),
            valid_from_ms: 0,
            valid_until_ms: 90,
        },
    )
    .await
    .unwrap();
    let claim = ClaimRequest {
        job: j.id.clone(),
        due_ms: 10,
        worker: "w".into(),
        grant: "g".into(),
        clock: controlled_clock(10),
        evidence: controlled_live(),
    };
    let req = q.broker_claim_request(&s, &claim).unwrap();
    let p = exact_ask(&req);
    let a = p.approve(&req, 9, 20).unwrap();
    let f = q
        .broker_claim(&s, claim, None, &m, &p, Some(a))
        .await
        .unwrap();
    let clock = controlled_clock(11);
    let mut denied = controlled_live();
    denied.account_valid = false;
    assert!(
        q.broker_start(&s, &f, &clock, denied, &m, &Policy::default(), None)
            .await
            .is_err()
    );
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Unknown);
    assert_eq!(q.control_info(&s, &j.id).unwrap().active, Some(f.clone()));
    let q = DurableScheduler::restore(q.into_store(), s.clone(), 12)
        .await
        .unwrap();
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Unknown);
}
#[tokio::test]
async fn broker_provider_requires_no_extra_cost_and_exact_network_scope() {
    use ai_agent_core::scheduler::control::*;
    use ai_tool_broker::Action;
    let s = scope();
    let mut j = job();
    j.target = Target::Provider {
        model: "model".into(),
        account: "account".into(),
    };
    j.cost = Some(MoneyLimit {
        currency: "EUR".into(),
        micros: 1,
    });
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(
        &s,
        &j.id,
        j.revision,
        Budget {
            total_tokens: 100,
            total_runtime_ms: 10,
        },
    )
    .await
    .unwrap();
    let mut claim = ClaimRequest {
        job: j.id.clone(),
        due_ms: 10,
        worker: "w".into(),
        grant: "g".into(),
        clock: controlled_clock(10),
        evidence: controlled_live(),
    };
    assert!(q.broker_claim_request(&s, &claim).is_err());
    claim.evidence.cost = CostEvidence::SubscriptionNoExtra;
    let request = q.broker_claim_request(&s, &claim).unwrap();
    assert_eq!(request.action, Action::Network);
    claim.worker = "different".into();
    assert_ne!(
        q.broker_claim_request(&s, &claim).unwrap().fingerprint,
        request.fingerprint
    );
    claim.evidence.cost = CostEvidence::Billable;
    assert!(q.broker_claim_request(&s, &claim).is_err());
}

#[tokio::test]
async fn authenticated_worker_journal_binds_result_and_independent_release() {
    use ai_agent_core::scheduler::control::*;
    use ai_agent_core::scheduler::durable::worker_protocol::{
        WorkerEvent, WorkerJournal, WorkerProof,
    };
    use sha2::{Digest, Sha256};
    let s = scope();
    let j = job();
    let d = tempfile::tempdir().unwrap();
    let journal_dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [d.path(), journal_dir.path()] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    let m = MessageStore::open(d.path()).unwrap();
    m.publish(&s, &j, "message", true).unwrap();
    let journal = WorkerJournal::open(
        journal_dir.path(),
        &s,
        zeroize::Zeroizing::new([8; 32]),
        true,
    )
    .unwrap();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(
        &s,
        &j.id,
        j.revision,
        Budget {
            total_tokens: 100,
            total_runtime_ms: 10,
        },
    )
    .await
    .unwrap();
    q.add_grant_ref(
        &s,
        &j.id,
        GrantRef {
            id: "g".into(),
            due_ms: 10,
            revision: j.revision,
            policy: j.policy,
            target: j.target.clone(),
            valid_from_ms: 0,
            valid_until_ms: 90,
        },
    )
    .await
    .unwrap();
    let claim = ClaimRequest {
        job: j.id.clone(),
        due_ms: 10,
        worker: "w".into(),
        grant: "g".into(),
        clock: controlled_clock(10),
        evidence: controlled_live(),
    };
    let req = q.broker_claim_request(&s, &claim).unwrap();
    let p = exact_ask(&req);
    let a = p.approve(&req, 9, 20).unwrap();
    let f = q
        .broker_claim(&s, claim, None, &m, &p, Some(a))
        .await
        .unwrap();
    let mut run = q
        .worker_begin(&s, &f, &journal, zeroize::Zeroizing::new([7; 32]), 10, 90)
        .unwrap();
    let (a, b) = tokio::io::duplex(8192);
    let mut host_channel = run.host_channel(a).unwrap();
    let mut worker_channel =
        ai_agent_core::scheduler::durable::worker_transport::WorkerChannel::worker(
            b,
            run.ticket().clone(),
            zeroize::Zeroizing::new([7; 32]),
        )
        .unwrap();
    let (extra, _) = tokio::io::duplex(8192);
    assert!(run.host_channel(extra).is_err());
    assert!(
        q.worker_begin(&s, &f, &journal, zeroize::Zeroizing::new([7; 32]), 10, 90)
            .is_err()
    );
    let clock = controlled_clock(11);
    let live = controlled_live();
    let req = q.broker_start_request(&s, &f, &clock, live).unwrap();
    let p = exact_ask(&req);
    let proof = WorkerProof::sign(run.ticket(), 1, WorkerEvent::Ready, &[6; 32]).unwrap();
    let a = p.approve(&req, 10, 20).unwrap();
    assert!(
        q.worker_start(&s, &mut run, proof, &clock, live, &m, &p, Some(a))
            .await
            .is_err()
    );
    let proof = WorkerProof::sign(run.ticket(), 1, WorkerEvent::Ready, &[7; 32]).unwrap();
    worker_channel
        .send_event(proof, zeroize::Zeroizing::new(Vec::new()), 11)
        .await
        .unwrap();
    let event = host_channel.receive_event(11).await.unwrap();
    let a = p.approve(&req, 10, 20).unwrap();
    let msg = q
        .worker_start(&s, &mut run, event.proof, &clock, live, &m, &p, Some(a))
        .await
        .unwrap();
    host_channel.send_prompt(msg, 11).await.unwrap();
    let prompt = worker_channel.receive_prompt(11).await.unwrap();
    assert_eq!(prompt.text(), "message");
    drop(prompt);
    let payload = b"fixture result".to_vec();
    let digest = Sha256::digest(&payload).into();
    let proof = WorkerProof::sign(
        run.ticket(),
        2,
        WorkerEvent::Result {
            tokens: 4,
            payload_sha256: digest,
        },
        &[7; 32],
    )
    .unwrap();
    let clock = controlled_clock(12);
    worker_channel
        .send_event(proof, zeroize::Zeroizing::new(payload), 12)
        .await
        .unwrap();
    let event = host_channel.receive_event(12).await.unwrap();
    q.worker_result(&s, &mut run, event.proof, &clock, event.payload)
        .await
        .unwrap();
    assert!(
        q.worker_completion_request(&s, &run, &clock, live, [0; 32])
            .is_err()
    );
    let req = q
        .worker_completion_request(&s, &run, &clock, live, [9; 32])
        .unwrap();
    assert_ne!(
        req.fingerprint,
        q.worker_completion_request(&s, &run, &clock, live, [10; 32])
            .unwrap()
            .fingerprint
    );
    let p = exact_ask(&req);
    let a = p.approve(&req, 11, 20).unwrap();
    q.worker_complete(&s, &mut run, &clock, live, [9; 32], &p, Some(a))
        .await
        .unwrap();
    assert_eq!(q.state(&s, &j.id, 10).unwrap(), State::Succeeded);
    drop(run);
    drop(journal);
    let journal = WorkerJournal::open(
        journal_dir.path(),
        &s,
        zeroize::Zeroizing::new([8; 32]),
        false,
    )
    .unwrap();
    let r = journal.audit(&s, &f, &[7; 32]).unwrap();
    assert_eq!(r["result_authenticated"], true);
    assert_eq!(r["completion_record"], true);
    assert_eq!(r["physical_release_proven"], false);
    assert!(journal.audit(&s, &f, &[6; 32]).is_err());
    let report = journal
        .checkpoint_review(q.into_store(), &s, &f, &[7; 32])
        .await
        .unwrap();
    assert_eq!(report["disposition"], "completed_consistent");
    assert_eq!(report["replay_authorized"], false);
    let list = journal.attempts(&s).unwrap();
    assert_eq!(list["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(list["payloads_disclosed"], false);
    assert!(
        journal
            .read_completed(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                &"0".repeat(64)
            )
            .await
            .is_err()
    );
    let payload = journal
        .read_completed(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &f,
            &[7; 32],
            report["review_sha256"].as_str().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(&payload[..], b"fixture result");
    drop(payload);
    // Test-only simulation of interrupted post-CAS receipt publication.
    let attempt = r["attempt"].as_str().unwrap();
    std::fs::remove_file(
        journal_dir
            .path()
            .join(format!("attempt-{attempt}-completed.json")),
    )
    .unwrap();
    let report = journal
        .checkpoint_review(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &f,
            &[7; 32],
        )
        .await
        .unwrap();
    assert_eq!(report["disposition"], "completion_marker_missing_review");
    assert!(
        journal
            .repair_completion(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                &"0".repeat(64)
            )
            .await
            .is_err()
    );
    let repair = journal
        .repair_completion(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &f,
            &[7; 32],
            report["review_sha256"].as_str().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(repair["checkpoint_modified"], false);
    let repaired = journal
        .checkpoint_review(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &f,
            &[7; 32],
        )
        .await
        .unwrap();
    assert_eq!(repaired["disposition"], "completed_consistent");
    assert_eq!(repaired["journal"]["completion_repair"], true);
    assert_eq!(repaired["checkpoint_sha256"], report["checkpoint_sha256"]);
    let payload = journal
        .read_completed(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &f,
            &[7; 32],
            repaired["review_sha256"].as_str().unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(&payload[..], b"fixture result");
    drop(payload);
    assert!(
        journal
            .repair_completion(
                SqliteCheckpointStore::open(&mut conn).await.unwrap(),
                &s,
                &f,
                &[7; 32],
                report["review_sha256"].as_str().unwrap()
            )
            .await
            .is_err()
    );
}

#[tokio::test]
async fn local_setup_is_review_bound_and_single_attempt() {
    use ai_agent_core::scheduler::durable::local_setup::{self, LocalSetup};
    let s = scope();
    let j = job();
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    drop(q);
    let setup = LocalSetup {
        job: j.id.clone(),
        revision: j.revision,
        due_ms: 10,
        grant: "g".into(),
        valid_from_ms: 0,
        valid_until_ms: 90,
    };
    let r = local_setup::setup(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &setup,
        None,
    )
    .await
    .unwrap();
    assert!(
        local_setup::setup(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &setup,
            Some((r.generation, "bad"))
        )
        .await
        .is_err()
    );
    let applied = local_setup::setup(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &setup,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    assert_eq!(applied.budget.total_tokens, j.max_tokens);
    assert_eq!(applied.budget.total_runtime_ms, j.max_runtime_ms);
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            10,
            "g",
            90
        )
        .await
        .is_ok()
    );
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            10,
            "wrong",
            90
        )
        .await
        .is_err()
    );
    assert!(
        local_setup::setup(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &setup,
            None
        )
        .await
        .is_err()
    );
}

#[tokio::test]
async fn recurring_control_reserves_finite_budget_and_manages_without_reset() {
    use ai_agent_core::scheduler::durable::local_setup::{
        self, Manage, ManageAction, OccurrenceGrant, SeriesSetup,
    };
    let s = scope();
    let mut j = job();
    j.recurring = true;
    j.occurrences = vec![
        Occurrence {
            due_ms: 10,
            latest_start_ms: 20,
        },
        Occurrence {
            due_ms: 30,
            latest_start_ms: 40,
        },
        Occurrence {
            due_ms: 50,
            latest_start_ms: 60,
        },
    ];
    let mut conn = SqliteConnection::connect(":memory:").await.unwrap();
    let mut q = DurableScheduler::initialize(
        SqliteCheckpointStore::install(&mut conn).await.unwrap(),
        s.clone(),
        0,
        1,
    )
    .await
    .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    drop(q);
    let g = |due_ms, id: &str| OccurrenceGrant {
        due_ms,
        grant: id.into(),
        valid_from_ms: 0,
        valid_until_ms: 90,
    };
    let series = SeriesSetup {
        job: j.id.clone(),
        revision: j.revision,
        max_total_attempts: 2,
        grants: vec![g(10, "g1"), g(30, "g2")],
    };
    let r = local_setup::setup_series(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &series,
        None,
    )
    .await
    .unwrap();
    assert_eq!(r.budget.total_tokens, 2 * j.max_tokens);
    local_setup::setup_series(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &series,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    let change = |change| Manage {
        job: j.id.clone(),
        revision: j.revision,
        change,
    };
    let too_many = change(ManageAction::AddGrants {
        grants: vec![g(50, "g3")],
    });
    assert!(
        local_setup::manage(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &too_many,
            None
        )
        .await
        .is_err()
    );
    let revoke = change(ManageAction::Revoke { grant: "g2".into() });
    let r = local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &revoke,
        None,
    )
    .await
    .unwrap();
    local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &revoke,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    let r = local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &too_many,
        None,
    )
    .await
    .unwrap();
    local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &too_many,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            30,
            "g2",
            90
        )
        .await
        .is_err()
    );
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            50,
            "g3",
            90
        )
        .await
        .is_ok()
    );
    let pause = change(ManageAction::Pause);
    let r = local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &pause,
        None,
    )
    .await
    .unwrap();
    local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &pause,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            10,
            "g1",
            90
        )
        .await
        .is_err()
    );
    let resume = change(ManageAction::Resume);
    let r = local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &resume,
        None,
    )
    .await
    .unwrap();
    let applied = local_setup::manage(
        SqliteCheckpointStore::open(&mut conn).await.unwrap(),
        &s,
        &resume,
        Some((r.generation, &r.review_sha256)),
    )
    .await
    .unwrap();
    assert_eq!(applied.budget.total_tokens, 2 * j.max_tokens);
    assert_eq!(applied.epoch, 0);
    assert!(
        local_setup::inspect(
            SqliteCheckpointStore::open(&mut conn).await.unwrap(),
            &s,
            &j.id,
            10,
            "g1",
            90
        )
        .await
        .is_ok()
    );
}
