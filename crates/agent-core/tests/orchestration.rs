#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::{
    delegation::{self as d, orchestration as o},
    tools::ToolKind,
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, RunId, WorkspaceId};
use ai_tool_broker::Scope;
use std::collections::BTreeSet;

const SNAP: [u8; 32] = [1; 32];
const EPOCH: [u8; 32] = [2; 32];
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: Some(ProjectId::parse("p").unwrap()),
        conversation: Some(ConversationId::parse("c").unwrap()),
    }
}
fn parent() -> RunId {
    RunId::parse("parent").unwrap()
}
fn ev(s: &str) -> EvidenceId {
    EvidenceId::parse(s).unwrap()
}
fn model() -> d::Model {
    d::Model::Local {
        model: "fixture".into(),
    }
}
fn tools() -> BTreeSet<ToolKind> {
    BTreeSet::from([ToolKind::Read])
}
fn coordinator() -> o::Coordinator {
    let dag = d::Delegation::new(
        scope(),
        parent(),
        d::Limits {
            tasks: 8,
            parallel: 3,
            tokens: 80,
            deadline_ms: 100,
            result_bytes: 256,
        },
        tools(),
        d::Access::ReadOnly,
        vec![d::Agent {
            id: "agent".into(),
            role: d::Role::Explorer,
            model: model(),
            tools: tools(),
            access: d::Access::ReadOnly,
        }],
    )
    .unwrap();
    o::Coordinator::new(dag, EPOCH).unwrap()
}
fn task(id: &str, deps: &[&str]) -> d::Task {
    d::Task {
        id: id.into(),
        agent: "agent".into(),
        goal: "inspect".into(),
        acceptance: "source".into(),
        snapshot: SNAP,
        dependencies: deps.iter().map(|s| (*s).into()).collect(),
        tools: tools(),
        access: d::Access::ReadOnly,
        tokens: 10,
        deadline_ms: 90,
    }
}
fn rules() -> o::Constraints {
    o::Constraints {
        choice: o::Choice::RemoteFirst,
        allow_local_secondary: true,
        allow_principal: false,
        policy_revision: [3; 32],
        quality_policy: [4; 32],
        context_tokens: 1024,
        max_observation_age_ms: 20,
    }
}
fn candidate(id: u64, node: u64, location: o::Location, time: u64) -> o::Candidate {
    o::Candidate {
        id,
        node,
        node_epoch: [5; 32],
        local_host: None,
        cpu_partition: None,
        worker: format!("worker-{id}"),
        location,
        backend: o::Backend::Cpu,
        model: model(),
        model_digest: [6; 32],
        runtime_digest: [7; 32],
        configuration: [8; 32],
        policy_revision: [3; 32],
        quality_policy: [4; 32],
        evidence: ev(&format!("candidate-{id}")),
        observed_ms: 0,
        context_tokens: 2048,
        quality_accepted: true,
        snapshot: SNAP,
        snapshot_available: true,
        tools: tools(),
        isolated_write: false,
        ready: true,
        resources_available: true,
        principal_protected: true,
        estimated_ms: o::Timing {
            queue: 0,
            sync: 0,
            load: 0,
            prefill: 0,
            generation: time,
            tools: 0,
            verification: 0,
            rework: 0,
        },
    }
}
fn reserve(id: &str, c: &o::Candidate, fence: u8) -> o::Reservation {
    o::Reservation {
        epoch: EPOCH,
        scope: scope(),
        parent: parent(),
        task: id.into(),
        snapshot: SNAP,
        candidate: c.id,
        candidate_evidence: c.evidence.clone(),
        node: c.node,
        node_epoch: c.node_epoch,
        cpu_partition: c.cpu_partition,
        worker: c.worker.clone(),
        backend: c.backend,
        quality_policy: c.quality_policy,
        model_digest: c.model_digest,
        runtime_digest: c.runtime_digest,
        configuration: c.configuration,
        policy_revision: c.policy_revision,
        fence: [fence; 32],
        deadline_ms: 80,
        evidence: ev(&format!("reservation-{fence}")),
    }
}
fn submit(c: &mut o::Coordinator, tasks: Vec<d::Task>) {
    c.submit_batch(&scope(), &parent(), tasks).unwrap();
}
fn start(c: &mut o::Coordinator, id: &str, node: &o::Candidate, fence: u8) -> o::Dispatch {
    c.start(
        &scope(),
        &parent(),
        id,
        std::slice::from_ref(node),
        rules(),
        reserve(id, node, fence),
        true,
    )
    .unwrap()
}
fn release(d: &o::Dispatch, suffix: &str) -> o::Release {
    o::Release {
        reservation: d.reservation.clone(),
        evidence: ev(&format!("release-{suffix}")),
        resources_released: true,
        effects_resolved: true,
    }
}
fn report(s: &str) -> o::Report {
    o::Report {
        resources: None,
        result: d::ResultRecord {
            evidence: ev(&format!("result-{s}")),
            snapshot: SNAP,
            summary: "untrusted fixture".into(),
            patch: None,
            tokens: Some(8),
        },
        artifacts: vec![o::Artifact {
            kind: o::ArtifactKind::Source,
            digest: [9; 32],
            bytes: 42,
            evidence: ev(&format!("artifact-{s}")),
        }],
    }
}
fn review(id: &str) -> o::Review {
    o::Review {
        task: id.into(),
        result_evidence: ev(&format!("result-{id}")),
        snapshot: SNAP,
        evidence: ev(&format!("review-{id}")),
        accepted: true,
    }
}
#[test]
fn batch_admission_rolls_back_all_new_tasks_and_budget() {
    let mut c = coordinator();
    submit(&mut c, vec![task("old", &[])]);
    assert!(
        c.submit_batch(
            &scope(),
            &parent(),
            vec![task("a", &["old"]), task("b", &["missing"])]
        )
        .is_err()
    );
    assert_eq!(c.reserved_tokens(), 10);
    assert!(c.state(&scope(), &parent(), "a").is_err());
    submit(&mut c, vec![task("a", &["old"]), task("b", &["a"])]);
    assert_eq!(c.reserved_tokens(), 30);
}
#[test]
fn remote_first_and_total_time_rank_without_using_principal() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let nodes = [
        candidate(1, 1, o::Location::Principal, 1),
        candidate(2, 2, o::Location::LocalSecondary, 2),
        candidate(3, 3, o::Location::Remote, 15),
        candidate(4, 4, o::Location::Remote, 10),
    ];
    let plan = c.plan(&scope(), &parent(), "a", &nodes, rules()).unwrap();
    assert_eq!(plan.selected.unwrap().id, 4);
    assert_eq!(plan.estimated_ms, Some(10));
    assert!(
        plan.rejected
            .iter()
            .any(|e| e.reason == o::Exclusion::Principal)
    );
}
#[test]
fn manual_choice_never_falls_back_to_other_node() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let nodes = [
        candidate(1, 1, o::Location::Principal, 1),
        candidate(2, 2, o::Location::Remote, 2),
    ];
    let p = c
        .plan(
            &scope(),
            &parent(),
            "a",
            &nodes,
            o::Constraints {
                choice: o::Choice::Manual(1),
                ..rules()
            },
        )
        .unwrap();
    assert!(p.selected.is_none());
    let p = c
        .plan(
            &scope(),
            &parent(),
            "a",
            &nodes,
            o::Constraints {
                choice: o::Choice::Manual(1),
                allow_principal: true,
                ..rules()
            },
        )
        .unwrap();
    assert_eq!(p.selected.unwrap().id, 1);
}
#[test]
fn unsafe_unknown_and_stale_candidates_are_excluded() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let mut nodes: Vec<_> = (1..=8)
        .map(|id| candidate(id, id, o::Location::Remote, 5))
        .collect();
    nodes[0].model = d::Model::Provider {
        model: "cloud".into(),
        account: "account".into(),
    };
    nodes[1].quality_accepted = false;
    nodes[2].snapshot = [10; 32];
    nodes[3].tools.clear();
    nodes[4].resources_available = false;
    nodes[5].observed_ms = 25;
    nodes[6].context_tokens = 1;
    nodes[7].estimated_ms.generation = 100;
    let p = c.plan(&scope(), &parent(), "a", &nodes, rules()).unwrap();
    assert!(p.selected.is_none());
    assert_eq!(p.rejected.len(), 8);
}
#[test]
fn reservation_exact_fence_and_confirmation_required() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let n = candidate(1, 1, o::Location::Remote, 5);
    let mut r = reserve("a", &n, 10);
    r.node_epoch = [9; 32];
    assert_eq!(
        c.start(
            &scope(),
            &parent(),
            "a",
            std::slice::from_ref(&n),
            rules(),
            r,
            true
        ),
        Err(o::Error::Stale)
    );
    assert_eq!(
        c.start(
            &scope(),
            &parent(),
            "a",
            std::slice::from_ref(&n),
            rules(),
            reserve("a", &n, 10),
            false
        ),
        Err(o::Error::Denied)
    );
    start(&mut c, "a", &n, 10);
    assert_eq!(c.active(&scope(), &parent()).unwrap().len(), 1);
}
#[test]
fn node_exclusivity_and_lost_worker_hold_slot_until_release() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[]), task("b", &[])]);
    let a = candidate(1, 1, o::Location::Remote, 5);
    let b = candidate(2, 1, o::Location::Remote, 5);
    let d = start(&mut c, "a", &a, 10);
    c.lost(&scope(), &parent(), &d).unwrap();
    let p = c
        .plan(&scope(), &parent(), "b", std::slice::from_ref(&b), rules())
        .unwrap();
    assert_eq!(p.rejected[0].reason, o::Exclusion::Busy);
    let mut r = release(&d, "a");
    r.resources_released = false;
    assert_eq!(
        c.confirm_stop(&scope(), &parent(), r, d::Completion::Failed),
        Err(o::Error::Evidence)
    );
    c.confirm_stop(&scope(), &parent(), release(&d, "a"), d::Completion::Failed)
        .unwrap();
    assert_eq!(
        c.start(
            &scope(),
            &parent(),
            "b",
            std::slice::from_ref(&b),
            rules(),
            reserve("b", &b, 10),
            true
        ),
        Err(o::Error::Stale)
    );
    start(&mut c, "b", &b, 11);
}
#[test]
fn fan_in_requires_review_and_same_snapshot() {
    let mut c = coordinator();
    submit(
        &mut c,
        vec![task("a", &[]), task("b", &[]), task("c", &["a", "b"])],
    );
    let a = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    let b = start(&mut c, "b", &candidate(2, 2, o::Location::Remote, 5), 11);
    c.report(&scope(), &parent(), release(&a, "a"), report("a"))
        .unwrap();
    c.report(&scope(), &parent(), release(&b, "b"), report("b"))
        .unwrap();
    assert!(
        c.aggregate(&scope(), &parent(), &["a".into(), "b".into()], SNAP)
            .is_err()
    );
    assert_eq!(
        c.plan(&scope(), &parent(), "c", &[], rules()),
        Err(o::Error::Dag(d::Error::Dependency))
    );
    c.review(&scope(), &parent(), review("a"), true).unwrap();
    c.review(&scope(), &parent(), review("b"), true).unwrap();
    let result = c
        .aggregate(&scope(), &parent(), &["a".into(), "b".into()], SNAP)
        .unwrap();
    assert_eq!(result.confirmed_tokens, 16);
    assert_eq!(result.results.len(), 2);
    assert_eq!(result.results[0].node, 1);
    assert!(result.patches.is_empty());
    assert_eq!(
        c.aggregate(&scope(), &parent(), &["a".into()], [9; 32]),
        Err(o::Error::Stale)
    );
    start(&mut c, "c", &candidate(3, 3, o::Location::Remote, 5), 12);
}
#[test]
fn wrong_release_and_artifact_duplicate_do_not_accept_result() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let d = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    let mut r = release(&d, "a");
    r.reservation.fence = [11; 32];
    assert_eq!(
        c.report(&scope(), &parent(), r, report("a")),
        Err(o::Error::Stale)
    );
    let mut result = report("a");
    result.artifacts[0].evidence = result.result.evidence.clone();
    assert_eq!(
        c.report(&scope(), &parent(), release(&d, "a"), result),
        Err(o::Error::Evidence)
    );
    assert_eq!(c.state(&scope(), &parent(), "a"), Ok(d::State::Running));
    c.report(&scope(), &parent(), release(&d, "a"), report("a"))
        .unwrap();
    assert_eq!(
        c.pending(&scope(), &parent(), "a").unwrap().artifacts.len(),
        1
    );
}
#[test]
fn read_only_cannot_return_patch_and_artifacts_are_bounded() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let d = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    let mut result = report("a");
    result.result.patch = Some([9; 32]);
    result.artifacts[0].kind = o::ArtifactKind::Patch;
    assert_eq!(
        c.report(&scope(), &parent(), release(&d, "a"), result),
        Err(o::Error::Evidence)
    );
    let mut result = report("a");
    result.artifacts[0].bytes = u64::MAX;
    assert_eq!(
        c.report(&scope(), &parent(), release(&d, "a"), result),
        Err(o::Error::Evidence)
    );
    c.confirm_stop(&scope(), &parent(), release(&d, "a"), d::Completion::Failed)
        .unwrap();
    assert_eq!(c.state(&scope(), &parent(), "a"), Ok(d::State::Failed));
}
#[test]
fn policy_drift_and_deadline_keep_cancelled_dispatch_until_release() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[]), task("b", &["a"])]);
    let d = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    assert_eq!(c.revalidate(&scope(), &parent(), &d, [3; 32], 1), Ok(()));
    assert_eq!(
        c.revalidate(&scope(), &parent(), &d, [4; 32], 2),
        Err(o::Error::Denied)
    );
    assert_eq!(
        c.state(&scope(), &parent(), "a"),
        Ok(d::State::CancelRequested)
    );
    assert_eq!(c.state(&scope(), &parent(), "b"), Ok(d::State::Blocked));
    assert_eq!(c.expire(&scope(), &parent(), 80).unwrap(), vec![d.clone()]);
    assert_eq!(
        c.report(&scope(), &parent(), release(&d, "a"), report("a")),
        Err(o::Error::Stale)
    );
    c.confirm_stop(
        &scope(),
        &parent(),
        release(&d, "a"),
        d::Completion::Cancelled,
    )
    .unwrap();
    assert!(c.active(&scope(), &parent()).unwrap().is_empty());
}
#[test]
fn cross_scope_and_unconfirmed_review_are_denied() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let d = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    c.report(&scope(), &parent(), release(&d, "a"), report("a"))
        .unwrap();
    assert_eq!(
        c.review(&scope(), &parent(), review("a"), false),
        Err(o::Error::Denied)
    );
    let mut other = scope();
    other.project = Some(ProjectId::parse("other").unwrap());
    assert_eq!(
        c.review(&other, &parent(), review("a"), true),
        Err(o::Error::Dag(d::Error::Scope))
    );
    c.review(&scope(), &parent(), review("a"), true).unwrap();
    assert!(
        c.aggregate(&scope(), &parent(), &["a".into(), "a".into()], SNAP)
            .is_err()
    );
}
#[test]
fn invalid_usage_is_not_accepted_and_physical_release_is_retained() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let d = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    let mut result = report("a");
    result.result.tokens = None;
    assert_eq!(
        c.report(&scope(), &parent(), release(&d, "a"), result),
        Err(o::Error::Dag(d::Error::Denied))
    );
    assert_eq!(c.state(&scope(), &parent(), "a"), Ok(d::State::Failed));
    assert!(c.active(&scope(), &parent()).unwrap().is_empty());
    assert!(
        c.aggregate(&scope(), &parent(), &["a".into()], SNAP)
            .is_err()
    );
}

#[test]
fn reservation_cannot_cross_scope_parent_or_candidate_observation() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let n = candidate(1, 1, o::Location::Remote, 5);
    for case in 0..5 {
        let mut r = reserve("a", &n, 10);
        match case {
            0 => r.parent = RunId::parse("different").unwrap(),
            1 => r.scope.project = Some(ProjectId::parse("other").unwrap()),
            2 => r.candidate_evidence = ev("old-observation"),
            3 => r.worker = "different-worker".into(),
            _ => r.quality_policy = [11; 32],
        }
        assert_eq!(
            c.start(
                &scope(),
                &parent(),
                "a",
                std::slice::from_ref(&n),
                rules(),
                r,
                true
            ),
            Err(o::Error::Stale)
        );
    }
    assert!(c.active(&scope(), &parent()).unwrap().is_empty());
    start(&mut c, "a", &n, 10);
}
#[test]
fn single_task_cancel_does_not_stop_independent_work() {
    let mut c = coordinator();
    submit(
        &mut c,
        vec![task("a", &[]), task("b", &[]), task("child", &["a"])],
    );
    let a = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    let b = start(&mut c, "b", &candidate(2, 2, o::Location::Remote, 5), 11);
    assert_eq!(c.cancel(&scope(), &parent(), "a").unwrap(), Some(a.clone()));
    assert_eq!(c.state(&scope(), &parent(), "child"), Ok(d::State::Blocked));
    assert_eq!(c.state(&scope(), &parent(), "b"), Ok(d::State::Running));
    c.report(&scope(), &parent(), release(&b, "b"), report("b"))
        .unwrap();
    c.confirm_stop(
        &scope(),
        &parent(),
        release(&a, "a"),
        d::Completion::Cancelled,
    )
    .unwrap();
    assert!(c.active(&scope(), &parent()).unwrap().is_empty());
}
#[test]
fn advance_expires_reservation_even_without_expire_call() {
    let mut c = coordinator();
    submit(&mut c, vec![task("a", &[])]);
    let a = start(&mut c, "a", &candidate(1, 1, o::Location::Remote, 5), 10);
    c.advance(80).unwrap();
    assert_eq!(
        c.state(&scope(), &parent(), "a"),
        Ok(d::State::CancelRequested)
    );
    assert_eq!(c.active(&scope(), &parent()).unwrap(), vec![a.clone()]);
    assert_eq!(
        c.report(&scope(), &parent(), release(&a, "a"), report("a")),
        Err(o::Error::Stale)
    );
    c.confirm_stop(
        &scope(),
        &parent(),
        release(&a, "a"),
        d::Completion::Cancelled,
    )
    .unwrap();
}

#[path = "orchestration/catalog.rs"]
mod catalog;

#[path = "orchestration/history.rs"]
mod history;

#[test]
fn same_host_partitions_must_be_disjoint_and_reservation_bound() {
    let mut run = coordinator();
    submit(&mut run, vec![task("a", &[]), task("b", &[])]);
    let mut first = candidate(1, 1, o::Location::LocalSecondary, 5);
    first.local_host = Some([15; 32]);
    first.cpu_partition = Some(o::CpuPartition {
        logical: 0,
        package: 0,
        core: 0,
    });
    let launched = start(&mut run, "a", &first, 1);
    let mut sibling = candidate(2, 1, o::Location::LocalSecondary, 3);
    sibling.local_host = first.local_host;
    sibling.cpu_partition = Some(o::CpuPartition {
        logical: 1,
        package: 0,
        core: 0,
    });
    let whole = candidate(3, 1, o::Location::LocalSecondary, 2);
    let mut second = candidate(4, 1, o::Location::LocalSecondary, 9);
    second.local_host = first.local_host;
    second.cpu_partition = Some(o::CpuPartition {
        logical: 2,
        package: 0,
        core: 1,
    });
    let mut foreign = second.clone();
    foreign.id = 5;
    foreign.local_host = Some([22; 32]);
    let plan = run
        .plan(
            &scope(),
            &parent(),
            "b",
            &[sibling, whole, foreign, second.clone()],
            rules(),
        )
        .unwrap();
    assert_eq!(plan.selected, Some(second.clone()));
    assert!(plan.rejected.iter().all(|c| c.reason == o::Exclusion::Busy));
    let mut mismatch = reserve("b", &second, 2);
    mismatch.cpu_partition = first.cpu_partition;
    assert!(matches!(
        run.start(
            &scope(),
            &parent(),
            "b",
            std::slice::from_ref(&second),
            rules(),
            mismatch,
            true
        ),
        Err(o::Error::Stale)
    ));
    let peer = start(&mut run, "b", &second, 2);
    let a = run
        .checkpoint_dispatch(&scope(), &parent(), &launched)
        .unwrap();
    let b = run.checkpoint_dispatch(&scope(), &parent(), &peer).unwrap();
    assert!(!a.intent().conflicts_on_node(b.intent()));
    assert!(a.intent().conflicts_on_node(a.intent()));
}
