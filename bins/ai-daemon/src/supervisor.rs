//! Explicit, foreground laboratory supervisor for the daemon's own fixed
//! maintenance worker. No shell, external adapters, automatic restart or IPC.
use ai_persistence::{CheckJobState, Instance};
use std::{
    io::{self, Read},
    path::Path,
    process::Stdio,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::{Child, Command}, time::timeout};

// Defensive laboratory limits, not product SLAs or configuration defaults.
const BATCH_LIMIT: usize = 128;
const RUN_LIMIT: Duration = Duration::from_secs(300);
const DRAIN_LIMIT: Duration = Duration::from_secs(10);
const REAP_LIMIT: Duration = Duration::from_secs(5);
const START: u8 = b'S';

async fn stop_and_reap(child: &mut Child) -> io::Result<()> {
    match timeout(DRAIN_LIMIT, child.wait()).await {
        Ok(result) => { result?; return Ok(()); }
        Err(_) => child.start_kill()?,
    }
    timeout(REAP_LIMIT, child.wait()).await
        .map_err(|_| io::Error::other("worker reap timed out; outcome unknown"))??;
    Ok(())
}

/// The child owns the storage lease, not the supervisor. There is no PID-file
/// based killing or automatic restart. Closing the pipe requests a drain, also
/// when the supervisor itself dies. Only a directly spawned child is signalled.
pub async fn supervise(dir: &Path) -> io::Result<()> {
    let exe = std::env::current_exe()?;
    let mut child = Command::new(exe)
        .arg("lab-maintenance-worker").arg(dir)
        .stdin(Stdio::piped()).stdout(Stdio::inherit()).stderr(Stdio::inherit())
        .kill_on_drop(true).spawn()?;
    let mut control = child.stdin.take().ok_or_else(|| io::Error::other("missing worker control pipe"))?;
    // No job is selected until the parent sends the fixed start byte.
    if let Err(error) = control.write_all(&[START]).await {
        drop(control);
        stop_and_reap(&mut child).await?;
        return Err(error);
    }
    let outcome = tokio::select! {
        status = child.wait() => Some(status),
        signal = tokio::signal::ctrl_c() => {
            drop(control);
            stop_and_reap(&mut child).await?;
            signal?;
            return Err(io::Error::other("supervisor stopped; inspect durable job status"));
        }
        _ = tokio::time::sleep(RUN_LIMIT) => None,
    };
    drop(control);
    match outcome {
        Some(status) => {
            if status?.success() { Ok(()) }
            else { Err(io::Error::other("maintenance worker failed; inspect durable job status")) }
        }
        None => {
            stop_and_reap(&mut child).await?;
            Err(io::Error::other("maintenance supervisor timed out; inspect durable job status"))
        }
    }
}

/// The only supported worker operation is the existing fixed integrity check.
/// EOF or unexpected control bytes request a stop between jobs. An already
/// claimed check is allowed to finish; forced termination leaves it unknown on
/// the next startup. Neither the pipe nor a job ID is an auth credential.
pub async fn worker(dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let stop = Arc::new(AtomicBool::new(false));
    let mut first = [0; 1];
    io::stdin().read_exact(&mut first)?;
    if first != [START] { return Err(io::Error::other("invalid worker start").into()); }
    let stop_reader = Arc::clone(&stop);
    // A separate blocking reader avoids a Tokio stdin task preventing shutdown.
    // The thread has no database handle and exits on any further byte or EOF.
    let _control_reader = std::thread::Builder::new().name("maintenance-control".into()).spawn(move || {
        let mut byte = [0; 1];
        let _ = io::stdin().read(&mut byte);
        stop_reader.store(true, Ordering::Release);
    })?;
    // A terminal interrupt can reach both processes. Request a drain in the
    // worker too, instead of reporting an active SQLite check as cancelled.
    let stop_signal = Arc::clone(&stop);
    let _signal_task = tokio::spawn(async move {
        let _ = tokio::signal::ctrl_c().await;
        stop_signal.store(true, Ordering::Release);
    });
    let mut db = Instance::open(dir).await?;
    let result = async {
        let recovered = db.recover_interrupted(super::now_ms()?).await?;
        println!("maintenance ready; recovered={} unknown_maintenance_jobs={}", recovered.interrupted, recovered.unknown_maintenance_jobs);
        let mut completed = 0;
        for _ in 0..BATCH_LIMIT {
            if stop.load(Ordering::Acquire) { break; }
            let Some(id) = db.next_check_job().await? else { break; };
            if stop.load(Ordering::Acquire) { break; }
            let state = db.run_check_job(&id).await?;
            if state != CheckJobState::Passed { return Err(ai_persistence::StoreError::JobCheckFailed); }
            completed += 1;
        }
        let pending = db.next_check_job().await?.is_some();
        let stopped = stop.load(Ordering::Acquire);
        println!("maintenance completed={completed} pending={pending} stop_requested={stopped}");
        Ok::<bool, ai_persistence::StoreError>(stopped)
    }.await;
    db.close().await;
    if result? {
        return Err(io::Error::other("maintenance stop requested; inspect durable job status").into());
    }
    Ok(())
}
