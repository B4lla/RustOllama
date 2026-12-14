use super::*;
use o::catalog::{AgentCatalog, AgentProfile, NodePreference, RunConfig};
use std::num::NonZeroU64;

fn profile() -> AgentProfile {
    AgentProfile {
        id: "agent".into(),
        role: d::Role::Reviewer,
        local_model: "fixture".into(),
        tools: tools(),
        node: NodePreference::Automatic,
    }
}

fn config() -> RunConfig {
    RunConfig {
        parent: parent(),
        epoch: EPOCH,
        limits: d::Limits {
            tasks: 8,
            parallel: 2,
            tokens: 80,
            deadline_ms: 100,
            result_bytes: 256,
        },
        parent_tools: tools(),
        agent_ids: vec!["agent".into()],
    }
}

fn open(catalog: &AgentCatalog, revision: u64) -> o::Coordinator {
    catalog.open_run(&scope(), revision, config()).unwrap()
}

#[test]
fn catalog_crud_does_not_change_frozen_runs() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    assert_eq!(catalog.list(&scope).unwrap(), (0, vec![]));
    assert_eq!(catalog.create(&scope, 0, profile()), Ok(1));
    let mut old = open(&catalog, 1);
    let mut updated = profile();
    updated.role = d::Role::Researcher;
    updated.local_model = "new-model".into();
    assert_eq!(catalog.update(&scope, 1, updated.clone()), Ok(2));
    assert_eq!(catalog.list(&scope).unwrap(), (2, vec![updated]));
    assert!(matches!(
        catalog.open_run(&scope, 1, config()),
        Err(o::Error::Stale)
    ));
    let mut new_config = config();
    new_config.epoch = [12; 32];
    let mut new = catalog.open_run(&scope, 2, new_config).unwrap();
    assert_eq!(catalog.remove(&scope, 2, "agent"), Ok(3));
    assert!(matches!(
        catalog.open_run(&scope, 3, config()),
        Err(o::Error::Dag(d::Error::Missing))
    ));

    submit(&mut old, vec![task("old", &[])]);
    submit(&mut new, vec![task("new", &[])]);
    let first = old.progress(&scope, &parent()).unwrap();
    let second = new.progress(&scope, &parent()).unwrap();
    assert_eq!(first.catalog_revision, Some(1));
    assert_eq!(second.catalog_revision, Some(2));
    assert_eq!(first.tasks[0].role, d::Role::Reviewer);
    assert_eq!(second.tasks[0].role, d::Role::Researcher);
    let original = candidate(1, 1, o::Location::Remote, 5);
    assert!(
        old.plan(&scope, &parent(), "old", &[original.clone()], rules())
            .unwrap()
            .selected
            .is_some()
    );
    let mut changed = original.clone();
    changed.model = d::Model::Local {
        model: "new-model".into(),
    };
    changed.id = 2;
    let plan = new
        .plan(&scope, &parent(), "new", &[original, changed], rules())
        .unwrap();
    assert_eq!(plan.selected.unwrap().id, 2);
    assert_eq!(plan.rejected[0].reason, o::Exclusion::Model);
}

#[test]
fn catalog_scope_revision_and_permissions_fail_without_mutation() {
    let scope = scope();
    let foreign = Scope {
        owner: OwnerId::parse("another-owner").unwrap(),
        ..scope.clone()
    };
    let grants = BTreeSet::from([ToolKind::Read, ToolKind::Search]);
    let mut catalog = AgentCatalog::new(scope.clone(), grants).unwrap();
    assert_eq!(catalog.create(&scope, 0, profile()), Ok(1));
    assert_eq!(
        catalog.create(&scope, 1, profile()),
        Err(d::Error::Duplicate.into())
    );
    assert_eq!(
        catalog.remove(&foreign, 1, "agent"),
        Err(d::Error::Scope.into())
    );
    assert_eq!(catalog.update(&scope, 0, profile()), Err(o::Error::Stale));
    let mut escalated = profile();
    escalated.tools.insert(ToolKind::Replace);
    assert_eq!(catalog.update(&scope, 1, escalated), Err(o::Error::Denied));
    assert_eq!(catalog.list(&scope).unwrap(), (1, vec![profile()]));
    assert!(matches!(
        catalog.list(&foreign),
        Err(o::Error::Dag(d::Error::Scope))
    ));

    let mut restricted = config();
    restricted.parent_tools.clear();
    let mut c = catalog.open_run(&scope, 1, restricted).unwrap();
    assert_eq!(
        c.submit_batch(&scope, &parent(), vec![task("read", &[])]),
        Err(o::Error::Dag(d::Error::Denied))
    );
    assert_eq!(c.reserved_tokens(), 0);

    let mut broader = config();
    broader.parent_tools.insert(ToolKind::Test);
    assert!(matches!(
        catalog.open_run(&scope, 1, broader),
        Err(o::Error::Denied)
    ));
}

#[test]
fn pinned_node_is_enforced_at_plan_and_at_reservation() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    let pinned = AgentProfile {
        node: NodePreference::Pinned(NonZeroU64::new(8).unwrap()),
        ..profile()
    };
    catalog.create(&scope, 0, pinned).unwrap();
    let mut c = open(&catalog, 1);
    submit(&mut c, vec![task("a", &[])]);
    let wrong = candidate(1, 3, o::Location::Remote, 1);
    let right = candidate(2, 8, o::Location::Remote, 10);
    let nodes = [wrong.clone(), right.clone()];
    let plan = c.plan(&scope, &parent(), "a", &nodes, rules()).unwrap();
    assert_eq!(plan.selected.unwrap().node, 8);
    assert_eq!(plan.rejected[0].reason, o::Exclusion::ManualMismatch);

    let stale = reserve("a", &wrong, 10);
    assert_eq!(
        c.start(&scope, &parent(), "a", &nodes, rules(), stale, true),
        Err(o::Error::Stale)
    );
    let manual = o::Constraints {
        choice: o::Choice::Manual(wrong.id),
        ..rules()
    };
    assert_eq!(
        c.start(
            &scope,
            &parent(),
            "a",
            &nodes,
            manual,
            reserve("a", &wrong, 10),
            true
        ),
        Err(o::Error::NoRoute)
    );
    let mut unready = right.clone();
    unready.ready = false;
    assert!(
        c.plan(&scope, &parent(), "a", &[wrong, unready], rules())
            .unwrap()
            .selected
            .is_none()
    );
    let dispatched = start(&mut c, "a", &right, 10);
    assert_eq!(dispatched.candidate.node, 8);
}

#[test]
fn supervisor_status_distinguishes_held_slot_unknown_usage_and_report() {
    let mut catalog = AgentCatalog::new(scope(), tools()).unwrap();
    catalog.create(&scope(), 0, profile()).unwrap();
    let mut c = open(&catalog, 1);
    submit(&mut c, vec![task("one", &[]), task("two", &[])]);
    assert!(
        c.progress(&scope(), &RunId::parse("other-run").unwrap())
            .is_err()
    );
    let first = start(&mut c, "one", &candidate(1, 1, o::Location::Remote, 4), 10);
    let second = start(&mut c, "two", &candidate(2, 2, o::Location::Remote, 4), 11);
    c.lost(&scope(), &parent(), &first).unwrap();
    let running = c.progress(&scope(), &parent()).unwrap();
    assert_eq!(running.tasks[0].state, d::State::Unknown);
    assert!(running.tasks[0].slot_held);
    assert_eq!(running.tasks[0].node, Some(1));
    assert_eq!(running.tasks[0].reported_tokens, None);
    assert_eq!(running.tasks[1].token_budget, 10);

    c.confirm_stop(
        &scope(),
        &parent(),
        release(&first, "one"),
        d::Completion::Failed,
    )
    .unwrap();
    c.report(&scope(), &parent(), release(&second, "two"), report("two"))
        .unwrap();
    let final_status = c.progress(&scope(), &parent()).unwrap();
    assert!(!final_status.tasks[0].slot_held);
    assert!(!final_status.tasks[1].slot_held);
    assert_eq!(final_status.tasks[0].node, Some(1));
    assert_eq!(final_status.tasks[0].reported_tokens, None);
    assert_eq!(final_status.tasks[1].state, d::State::AwaitingReview);
    assert_eq!(final_status.tasks[1].reported_tokens, Some(8));
}

#[test]
fn catalog_caps_and_duplicate_selection_preserve_last_good_revision() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    let invalid = AgentProfile {
        local_model: "not\na model".into(),
        ..profile()
    };
    assert_eq!(catalog.create(&scope, 0, invalid), Err(o::Error::Invalid));
    assert_eq!(catalog.create(&scope, 0, profile()), Ok(1));
    for n in 1_u64..128 {
        let extra = AgentProfile {
            id: format!("agent-{n}"),
            ..profile()
        };
        assert_eq!(catalog.create(&scope, n, extra), Ok(n + 1));
    }
    let overflow = AgentProfile {
        id: "another".into(),
        ..profile()
    };
    assert_eq!(catalog.create(&scope, 128, overflow), Err(o::Error::Limit));
    assert_eq!(catalog.list(&scope).unwrap().0, 128);

    let mut duplicate = config();
    duplicate.agent_ids.push("agent".into());
    assert!(matches!(
        catalog.open_run(&scope, 128, duplicate),
        Err(o::Error::Dag(d::Error::Duplicate))
    ));
}

#[test]
fn codec_restores_configuration_not_run_state_and_never_grants_tools() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    let pinned = AgentProfile {
        node: NodePreference::Pinned(NonZeroU64::new(8).unwrap()),
        ..profile()
    };
    catalog.create(&scope, 0, pinned).unwrap();
    let mut live = open(&catalog, 1);
    submit(&mut live, vec![task("queued", &[])]);
    let bytes = catalog.encode(&scope).unwrap();
    let decoded = AgentCatalog::decode(scope.clone(), tools(), &bytes).unwrap();
    assert_eq!(decoded.encode(&scope).unwrap(), bytes);
    assert_eq!(decoded.list(&scope).unwrap(), catalog.list(&scope).unwrap());

    let mut fresh_config = config();
    fresh_config.epoch = [12; 32];
    let fresh = decoded.open_run(&scope, 1, fresh_config).unwrap();
    assert!(fresh.progress(&scope, &parent()).unwrap().tasks.is_empty());
    assert_eq!(fresh.reserved_tokens(), 0);
    assert!(matches!(
        AgentCatalog::decode(scope.clone(), BTreeSet::new(), &bytes),
        Err(o::Error::Denied)
    ));

    let other = Scope {
        workspace: WorkspaceId::parse("different").unwrap(),
        ..scope.clone()
    };
    assert!(matches!(
        AgentCatalog::decode(other, tools(), &bytes),
        Err(o::Error::Dag(d::Error::Scope))
    ));
    let mut malformed: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    malformed["version"] = 2.into();
    assert!(matches!(
        AgentCatalog::decode(
            scope.clone(),
            tools(),
            &serde_json::to_vec(&malformed).unwrap()
        ),
        Err(o::Error::Invalid)
    ));
    let mut duplicate: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    let existing = duplicate["profiles"][0].clone();
    duplicate["profiles"].as_array_mut().unwrap().push(existing);
    duplicate["revision"] = 2.into();
    assert!(matches!(
        AgentCatalog::decode(scope, tools(), &serde_json::to_vec(&duplicate).unwrap()),
        Err(o::Error::Dag(d::Error::Duplicate))
    ));
}

#[test]
fn same_role_never_inherits_another_profiles_permissions() {
    let scope = scope();
    let both = BTreeSet::from([ToolKind::Read, ToolKind::Search]);
    let mut catalog = AgentCatalog::new(scope.clone(), both.clone()).unwrap();
    assert_eq!(catalog.create(&scope, 0, profile()), Ok(1));
    let mut scout = profile();
    scout.id = "scout".into();
    scout.tools = BTreeSet::from([ToolKind::Search]);
    assert_eq!(catalog.create(&scope, 1, scout), Ok(2));

    let mut spec = config();
    spec.agent_ids.push("scout".into());
    spec.parent_tools = both;
    let mut run = catalog.open_run(&scope, 2, spec).unwrap();
    let read = task("read", &[]);
    let mut wrong = read.clone();
    wrong.id = "wrong-profile".into();
    wrong.agent = "scout".into();
    assert!(matches!(
        run.submit_batch(&scope, &parent(), vec![read.clone(), wrong]),
        Err(o::Error::Dag(d::Error::Denied))
    ));
    assert_eq!(run.reserved_tokens(), 0);

    let mut search = task("search", &[]);
    search.agent = "scout".into();
    search.tools = BTreeSet::from([ToolKind::Search]);
    run.submit_batch(&scope, &parent(), vec![read, search.clone()])
        .unwrap();
    let reader = candidate(1, 1, o::Location::Remote, 5);
    let mut searcher = reader.clone();
    searcher.id = 2;
    searcher.tools = search.tools.clone();
    let plan = run
        .plan(&scope, &parent(), "search", &[reader, searcher], rules())
        .unwrap();
    assert_eq!(plan.selected.unwrap().id, 2);
    assert_eq!(plan.rejected[0].reason, o::Exclusion::Permissions);

    let mut narrower = config();
    narrower.agent_ids.push("scout".into());
    let mut run = catalog.open_run(&scope, 2, narrower).unwrap();
    assert!(matches!(
        run.submit_batch(&scope, &parent(), vec![search]),
        Err(o::Error::Dag(d::Error::Denied))
    ));
}

#[test]
fn explicit_local_host_pin_never_falls_back_to_another_cpu_or_remote_route() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    let mut pinned = profile();
    pinned.node = NodePreference::LocalCpu { host: [19; 32] };
    catalog.create(&scope, 0, pinned).unwrap();
    let mut run = open(&catalog, 1);
    submit(&mut run, vec![task("work", &[])]);
    let mut wrong = candidate(1, 1, o::Location::LocalSecondary, 1);
    wrong.local_host = Some([20; 32]);
    let unknown = candidate(2, 1, o::Location::LocalSecondary, 2);
    let mut remote = candidate(3, 1, o::Location::Remote, 1);
    remote.local_host = Some([19; 32]);
    let mut accelerator = candidate(4, 1, o::Location::LocalSecondary, 1);
    accelerator.local_host = Some([19; 32]);
    accelerator.backend = o::Backend::Vulkan;
    let mut exact = candidate(5, 1, o::Location::LocalSecondary, 7);
    exact.local_host = Some([19; 32]);
    let plan = run
        .plan(
            &scope,
            &parent(),
            "work",
            &[wrong.clone(), unknown, remote, accelerator, exact.clone()],
            rules(),
        )
        .unwrap();
    assert_eq!(plan.selected, Some(exact.clone()));
    assert_eq!(plan.rejected.len(), 4);
    assert!(
        plan.rejected
            .iter()
            .all(|r| r.reason == o::Exclusion::ManualMismatch)
    );
    assert!(matches!(
        run.start(
            &scope,
            &parent(),
            "work",
            &[wrong],
            rules(),
            reserve("work", &exact, 8),
            true
        ),
        Err(o::Error::NoRoute)
    ));
    assert!(run.active(&scope, &parent()).unwrap().is_empty());
    assert_eq!(start(&mut run, "work", &exact, 8).candidate, exact);
}
