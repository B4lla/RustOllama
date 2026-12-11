//! Bounded offline planning preview for a saved profile. Fixture data is
//! never an authenticated inventory, reservation, runtime flag or launch grant.
use ai_runtime_llamacpp::{
    distributed::Workload,
    placement_profile::Profile,
    placement_search::{Budget, Candidate, DeviceCost, Policy, RemoteOverhead, RouteCost},
};
use serde::{Deserialize, Serialize};
use std::io::{self, Read};

const MAX_SNAPSHOT_BYTES: usize = 2 * 1024 * 1024;
const MAX_PREVIEW_EVALUATIONS: u64 = 100_000;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Snapshot {
    workload: Workload,
    devices: Vec<DeviceCost>,
    budgets: Vec<Budget>,
    routes: Vec<RouteCost>,
    overhead: Vec<RemoteOverhead>,
    policy: Policy,
}

#[derive(Serialize)]
struct Preview {
    authority: &'static str,
    execution_enabled: bool,
    kind: &'static str,
    candidate: Candidate,
}

fn plan(profile: &Profile, snapshot: Snapshot) -> io::Result<Preview> {
    if snapshot.policy.evaluation_budget > MAX_PREVIEW_EVALUATIONS {
        return Err(io::Error::other("preview evaluation budget exceeded"));
    }
    let candidate = profile
        .plan(
            snapshot.workload,
            &snapshot.devices,
            &snapshot.budgets,
            &snapshot.routes,
            &snapshot.overhead,
            snapshot.policy,
        )
        .map_err(|_| io::Error::other("no admissible preview for supplied fixture"))?;
    let kind = if candidate.nodes == 1 {
        "local"
    } else {
        "distributed"
    };
    Ok(Preview {
        authority: "none",
        execution_enabled: false,
        kind,
        candidate,
    })
}

pub(super) fn run(profile: &Profile) -> io::Result<()> {
    let mut bytes = Vec::new();
    io::stdin()
        .lock()
        .take(MAX_SNAPSHOT_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_SNAPSHOT_BYTES {
        return Err(io::Error::other("preview snapshot too large"));
    }
    let snapshot: Snapshot = serde_json::from_slice(&bytes).map_err(io::Error::other)?;
    let preview = plan(profile, snapshot)?;
    println!(
        "{}",
        serde_json::to_string(&preview).map_err(io::Error::other)?
    );
    Ok(())
}
