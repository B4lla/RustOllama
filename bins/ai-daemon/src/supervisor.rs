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
const START_LIMIT: Duration = Duration::from_secs(10);
const START: u8 = b'S';

// Register OS handlers before spawning the worker or waiting for the start byte.
// A SIGTERM delivered to the Unix supervisor follows the same drain path as SIGINT.
#[cfg(unix)]
struct StopSignals {
    interrupt: tokio::signal::unix::Signal,
    terminate: tokio::signal::unix::Signal,
}
#[cfg(unix)]
impl StopSignals {
    fn register() -> io::Result<Self> {
        use tokio::signal::unix::{signal, SignalKind};
        Ok(Self { interrupt: signal(SignalKind::interrupt())?, terminate: signal(SignalKind::terminate())? })
    }
    async fn wait(&mut self) {
        tokio::select! { _ = self.interrupt.recv() => {}, _ = self.terminate.recv() => {} }
    }
}
#[cfg(windows)]
struct StopSignals {
    interrupt: tokio::signal::windows::CtrlC,
    ctrl_break: tokio::signal::windows::CtrlBreak,
}
#[cfg(windows)]
impl StopSignals {
    fn register() -> io::Result<Self> {
        Ok(Self { interrupt: tokio::signal::windows::ctrl_c()?, ctrl_break: tokio::signal::windows::ctrl_break()? })
    }
    async fn wait(&mut self) {
        tokio::select! { _ = self.interrupt.recv() => {}, _ = self.ctrl_break.recv() => {} }
    }
}
#[cfg(not(any(unix, windows)))]
struct StopSignals;
#[cfg(not(any(unix, windows)))]
impl StopSignals {
    fn register() -> io::Result<Self> { Err(io::Error::other("maintenance signals unsupported")) }
    async fn wait(&mut self) {}
}

async fn stop_and_reap(child: &mut Child) -> io::Result<()> {
    match timeout(DRAIN_LIMIT, child.wait()).await {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err(_)) | Err(_) => {
            // The child may have exited between the timeout and start_kill.
            if let Err(error) = child.start_kill() {
                if child.try_wait()?.is_none() { return Err(error); }
            }
        }
    }
    timeout(REAP_LIMIT, child.wait()).await
        .map_err(|_| io::Error::other("worker reap timed out; outcome unknown"))??;
    Ok(())
}

/// The child owns the storage lease, not the supervisor. There is no PID-file
/// based killing or automatic restart. Closing the pipe requests a drain, also
/// when the supervisor itself dies. Only a directly spawned child is signalled.
pub async fn supervise(dir: &Path) -> io::Result<()> {
    let mut signals = StopSignals::register()?;
    let exe = std::env::current_exe()?;
    let mut child = Command::new(exe)
        .arg("lab-maintenance-worker").arg(dir)
        .stdin(Stdio::piped()).stdout(Stdio::inherit()).stderr(Stdio::inherit())
        .kill_on_drop(true).spawn()?;
    let Some(mut control) = child.stdin.take() else {
        stop_and_reap(&mut child).await?;
        return Err(io::Error::other("missing worker control pipe"));
    };
    // No job is selected until the parent sends the fixed start byte.
    let start = tokio::select! {
        biased;
        _ = signals.wait() => Err(io::Error::other("supervisor stopped before start")),
        result = timeout(START_LIMIT, control.write_all(&[START])) => {
            match result {
                Ok(result) => result,
                Err(_) => Err(io::Error::other("supervisor start timed out")),
            }
        }
    };
    if let Err(error) = start {
        drop(control);
        stop_and_reap(&mut child).await?;
        return Err(error);
    }
    let outcome = tokio::select! {
        biased;
        _ = signals.wait() => {
            drop(control);
            stop_and_reap(&mut child).await?;
            return Err(io::Error::other("supervisor stopped; inspect durable job status"));
        }
        _ = tokio::time::sleep(RUN_LIMIT) => None,
        status = child.wait() => Some(status),
    };
    drop(control);
    match outcome {
        Some(Ok(status)) if status.success() => Ok(()),
        Some(Ok(_)) => Err(io::Error::other("maintenance worker failed; inspect durable job status")),
        Some(Err(error)) => {
            stop_and_reap(&mut child).await?;
            Err(error)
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
    let mut signals = StopSignals::register()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    let (send_start, receive_start) = tokio::sync::oneshot::channel();
    // One blocking reader, no Tokio stdin task preventing shutdown. Start is
    // bounded by the async receiver even if the control pipe stays open.
    let _control_reader = std::thread::Builder::new().name("maintenance-control".into()).spawn(move || {
        let stdin = io::stdin();
        let mut input = stdin.lock();
        let mut byte = [0; 1];
        let start = input.read_exact(&mut byte).and_then(|()| {
            if byte == [START] { Ok(()) } else { Err(io::Error::other("invalid worker start")) }
        });
        let valid = start.is_ok();
        if send_start.send(start).is_err() || !valid { return; }
        let _ = input.read(&mut byte);
        stop_reader.store(true, Ordering::Release);
    })?;
    println!("maintenance worker waiting for start");
    tokio::select! {
        biased;
        _ = signals.wait() => return Err(io::Error::other("worker stopped before start").into()),
        result = timeout(START_LIMIT, receive_start) => {
            result.map_err(|_| io::Error::other("worker start timed out"))?
                .map_err(|_| io::Error::other("worker control unavailable"))??;
        }
    }
    let stop_signal = Arc::clone(&stop);
    let _signal_task = tokio::spawn(async move {
        signals.wait().await;
        stop_signal.store(true, Ordering::Release);
    });
    if stop.load(Ordering::Acquire) {
        return Err(io::Error::other("worker stopped before opening storage").into());
    }
    let mut db = Instance::open(dir).await?;
    let result = async {
        if stop.load(Ordering::Acquire) { return Ok(true); }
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
