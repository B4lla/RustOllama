//! Explicit local, suspended-only credential host command. Not the default
//! daemon and not IPC. The operator is responsible for a stable installation
//! identity and independent non-roaming OS collections outside backups.
use crate::stop_signals::StopSignals;
use ai_daemon::credential_runtime::{Runtime, Startup, Shutdown};
use ai_persistence::Instance;
use ai_provider_gateway::credential_broker::host::{Schedule, SystemClock};
use std::{io, path::Path};
use tokio::sync::watch;

pub(crate) async fn run(
    directory: &Path,
    installation: [u8; 32],
    witness: &str,
    vault: &str,
    provision: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut signals = StopSignals::register()?;
    if signals.stop_pending().await { return Ok(()); }
    // Never initialize or migrate storage implicitly from this command.
    let instance = Instance::open(directory).await?;
    let clock = SystemClock;
    let started = Runtime::linux(instance, installation, witness, vault, true,
        provision, &clock).await
        .map_err(|_| io::Error::other("credential startup blocked; inspect local authority"))?;
    let Startup::Suspended(mut runtime) = started else {
        return Err(io::Error::other("credential reconciliation required; no dispatch enabled").into());
    };
    println!("credential authority suspended; dispatch=false");
    if provision { return Ok(()); }
    let schedule = Schedule::new(1_000, 86_400_000)
        .map_err(|_| io::Error::other("credential maintenance schedule invalid"))?;
    let (sender, receiver) = watch::channel(false);
    let work = runtime.maintain_until_shutdown(&clock, schedule, receiver);
    tokio::pin!(work);
    // If a signal wins, the maintenance future is still awaited. No
    // cancellation of a journal write, no automatic reconciliation.
    let outcome = tokio::select! {
        result = &mut work => result,
        _ = signals.wait() => {
            sender.send_replace(true);
            work.await
        }
    }.map_err(|_| io::Error::other("credential maintenance blocked"))?;
    match outcome {
        Shutdown::Suspended => {
            println!("credential authority stopped; dispatch=false");
            Ok(())
        }
        Shutdown::ReconciliationRequired => Err(io::Error::other(
            "credential reconciliation required; do not enable dispatch").into()),
    }
}

#[cfg(feature = "credential-result-host")]
pub(crate) async fn remote(
    directory: &Path, installation: [u8;32], witness: &str, vault: &str,
    registry_directory: &Path, coordinator_pin: [u8;32], provision_registry: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    use ai_daemon::credential_remote_runtime::RemoteRuntime;
    use ai_node_agent::{credential_pairing::Registry, control::Limits};
    let mut signals = StopSignals::register()?;
    if signals.stop_pending().await { return Ok(()); }
    // Both directories must already exist, be private, and be disjoint.
    // Registry itself verifies lexical ancestors and holds its own lease.
    let data = std::fs::canonicalize(directory)?;
    let pairing = std::fs::canonicalize(registry_directory)?;
    if data.starts_with(&pairing) || pairing.starts_with(&data) {
        return Err(io::Error::other("identity directory must be outside application storage/backups").into());
    }
    let instance = Instance::open(directory).await?;
    let clock = SystemClock;
    // The operator must first explicitly provision the credential journals.
    // Never initialize, upgrade, or provision the authority from this path.
    let started = Runtime::linux(instance, installation, witness, vault, true,
        false, &clock).await
        .map_err(|_| io::Error::other("credential authority unavailable"))?;
    let Startup::Suspended(runtime) = started else {
        return Err(io::Error::other("credential reconciliation required").into());
    };
    if signals.stop_pending().await { return Ok(()); }
    let registry = if provision_registry {
        Registry::provision(registry_directory, installation, coordinator_pin, true)
    } else {
        Registry::recover(registry_directory, installation, coordinator_pin)
    }.map_err(|_| io::Error::other("identity registry unavailable; no fallback"))?;
    // Explicit bounded lab profile; no route or discovery service installed.
    let limits = Limits { peers: 32, pending: 16, routes_per_peer: 16,
        pairing_ttl: 30_000, heartbeat_ttl: 10_000, measurement_ttl: 30_000 };
    let mut remote = RemoteRuntime::attach(runtime, registry, limits, &clock).await
        .map_err(|_| io::Error::other("identity/authority startup blocked"))?;
    println!("credential remote runtime suspended; dispatch=false; listener=false");
    if provision_registry || signals.stop_pending().await {
        return match remote.shutdown(&clock).await {
            Ok(Shutdown::Suspended) => Ok(()),
            _ => Err(io::Error::other("credential reconciliation required").into()),
        };
    }
    let schedule = Schedule::new(1_000, 86_400_000)
        .map_err(|_| io::Error::other("credential maintenance schedule invalid"))?;
    let (sender, receiver) = watch::channel(false);
    let work = RemoteRuntime::maintain(remote.shared(), &clock, schedule, receiver);
    tokio::pin!(work);
    let outcome = tokio::select! {
        result = &mut work => result,
        _ = signals.wait() => {
            sender.send_replace(true);
            work.await
        }
    }.map_err(|_| io::Error::other("credential remote maintenance blocked"))?;
    match outcome {
        Shutdown::Suspended => {
            println!("credential remote runtime stopped; dispatch=false");
            Ok(())
        }
        Shutdown::ReconciliationRequired => Err(io::Error::other("credential reconciliation required").into()),
    }
}
