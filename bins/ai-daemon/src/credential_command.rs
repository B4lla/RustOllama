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
