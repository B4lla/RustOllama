use super::*;
use o::catalog::{AgentCatalog, AgentProfile, NodePreference, RunConfig};
use std::num::NonZeroU64;

#[test]
fn configured_profiles_do_not_bypass_gateway_approval_or_node_pin() {
    let scope = scope();
    let mut catalog = AgentCatalog::new(scope.clone(), tools()).unwrap();
    catalog
        .create(
            &scope,
            0,
            AgentProfile {
                id: "agent".into(),
                role: d::Role::Reviewer,
                local_model: "fixture".into(),
                tools: tools(),
                node: NodePreference::Pinned(NonZeroU64::new(8).unwrap()),
            },
        )
        .unwrap();
    let coordinator = catalog
        .open_run(
            &scope,
            1,
            RunConfig {
                parent: parent(),
                epoch: EPOCH,
                limits: d::Limits {
                    tasks: 4,
                    parallel: 2,
                    tokens: 40,
                    deadline_ms: 100,
                    result_bytes: 256,
                },
                parent_tools: tools(),
                agent_ids: vec!["agent".into()],
            },
        )
        .unwrap();
    let s = session();
    let mut gateway = g::Gateway::new(coordinator, s.clone(), BTreeSet::new()).unwrap();
    let authority = live(&s);
    let list = gateway.list_local_agents(&authority, 0, 10).unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].role, d::Role::Reviewer);
    assert!(!list[0].isolated_write);

    let proposal = submission("req", vec![spec("a", &[])]);
    let mut reviewed = admission(&gateway, &s, &proposal, "exact-review");
    reviewed.user_confirmed = false;
    assert_eq!(
        gateway.submit(1, &authority, proposal.clone(), reviewed.clone()),
        Err(g::Error::Denied)
    );
    reviewed.user_confirmed = true;
    let handles = gateway.submit(1, &authority, proposal, reviewed).unwrap();
    let node = candidate(8, 8, o::Location::Remote, 8);
    let other = candidate(3, 3, o::Location::Remote, 1);
    let view = gateway
        .plan(2, &authority, &handles[0], &[node, other], rules())
        .unwrap();
    assert_eq!(view.selected.unwrap().node, 8);
    assert_eq!(
        gateway.status(2, &authority, &handles[0]).unwrap().state,
        d::State::Queued
    ); // A plan and an admitted proposal are not a physical dispatch.
}
