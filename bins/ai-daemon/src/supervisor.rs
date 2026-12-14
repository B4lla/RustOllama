//! Explicit, foreground laboratory supervisor for the daemon's own fixed
//! maintenance worker. No shell, external adapters, automatic restart or IPC.
use super::{maintenance_clock::StartupRecovery, stop_signals::StopSignals};
use ai_persistence::{CheckDispatchOutcome, CheckJobState, Instance};
use std::{
    io::{self, Read, Write},
    path::Path,
    process::Stdio,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::{Child, Command},
    time::timeout,
};

// Defensive laboratory limits, not product SLAs or configuration defaults.
const BATCH_LIMIT: usize = 128;
const RUN_LIMIT: Duration = Duration::from_secs(300);
const DRAIN_LIMIT: Duration = Duration::from_secs(10);
const REAP_LIMIT: Duration = Duration::from_secs(5);
const WINDOW_WAIT_LIMIT: Duration = Duration::from_secs(60);
const START_LIMIT: Duration = Duration::from_secs(10);
const START: u8 = b'S';
const RUN: u8 = b'R';
const WAITING: &[u8] = b"maintenance worker waiting for start\n";
const PREPARED: &[u8] = b"maintenance worker prepared\n";
const MAX_WORKER_OUTPUT: u64 = 4096;

fn acknowledge(message: &[u8]) -> io::Result<()> {
    let mut output = io::stdout().lock();
    output.write_all(message)?;
    output.flush()
}
async fn expect_ack(reader: &mut tokio::process::ChildStdout, expected: &[u8]) -> io::Result<()> {
    let mut bytes = vec![0; expected.len()];
    reader.read_exact(&mut bytes).await?;
    if bytes.as_slice() != expected {
        return Err(io::Error::other("invalid worker acknowledgement"));
    }
    Ok(())
}

// Once an attempt to write RUN begins, cancellation or an I/O failure
// cannot be used as evidence that the worker did not receive authorization.
async fn send_run(
    control: &mut (impl tokio::io::AsyncWrite + Unpin),
    run_attempted: &mut bool,
) -> io::Result<()> {
    *run_attempted = true;
    control.write_all(&[RUN]).await
}

async fn stop_and_reap(child: &mut Child) -> io::Result<()> {
    match timeout(DRAIN_LIMIT, child.wait()).await {
        Ok(Ok(_)) => return Ok(()),
        Ok(Err(_)) | Err(_) => {
            // The child may have exited between the timeout and start_kill.
            if let Err(error) = child.start_kill() {
                if child.try_wait()?.is_none() {
                    return Err(error);
                }
            }
        }
    }
    timeout(REAP_LIMIT, child.wait())
        .await
        .map_err(|_| io::Error::other("worker reap timed out; outcome unknown"))??;
    Ok(())
}

/// Best effort after an authorized worker has definitely exited. Reacquire the
/// cooperative lease once; never kill, wait for or mutate another live owner.
/// A remaining fixed claim is unknown, not attributable to a particular PID.
/// If the lease/storage is unavailable, the next normal startup recovers it.
async fn reconcile_reaped_worker(dir: &Path) {
    match Instance::open(dir).await {
        Ok(mut db) => {
            let result = db.recover_check_jobs_preserving_timestamp().await;
            db.close().await;
            match result {
                Ok(count) => {
                    eprintln!("maintenance post-exit recovery; unknown_maintenance_jobs={count}")
                }
                Err(error) => eprintln!("maintenance post-exit recovery deferred: {error}"),
            }
        }
        Err(error) => eprintln!("maintenance post-exit recovery deferred: {error}"),
    }
}

/// Explicit single fixed check, using the same clock, durable recovery and
/// error reconciliation as the supervised batch. Never execute another ID.
pub async fn run_single_check(
    dir: &Path,
    id: &ai_domain::JobId,
) -> Result<CheckJobState, ai_persistence::StoreError> {
    let mut startup = StartupRecovery::begin();
    let mut db = Instance::open(dir).await?;
    let result = async {
        startup.recover(&mut db).await?;
        startup.admit(&db).await?;
        let clock = startup.clock()?;
        db.run_check_job_guarded(id, |utc| clock.observe(utc)).await
    }
    .await;
    if startup.admitted() && result.is_err() {
        if let Err(error) = db.recover_check_jobs_preserving_timestamp().await {
            eprintln!("maintenance recovery deferred: {error}");
        }
    }
    db.close().await;
    result
}

// Abort a still-pending pipe reader on every early return, including errors
// in stop/reap and output timeout. The child itself remains kill-on-drop.
struct DrainTask<T>(tokio::task::JoinHandle<T>);
impl<T> Drop for DrainTask<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// The child owns the storage lease, not the supervisor. There is no PID-file
/// based killing or automatic restart. Closing the pipe requests a drain, also
/// when the supervisor itself dies. Only a directly spawned child is signalled.
pub async fn supervise(dir: &Path, wait_window: bool) -> io::Result<()> {
    let mut signals = StopSignals::register()?;
    let exe = std::env::current_exe()?;
    let mut command = Command::new(exe);
    command.arg("lab-maintenance-worker").arg(dir);
    if wait_window {
        command.arg("--wait-window");
    }
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .kill_on_drop(true)
        .spawn()?;
    let Some(mut control) = child.stdin.take() else {
        stop_and_reap(&mut child).await?;
        return Err(io::Error::other("missing worker control pipe"));
    };
    let Some(mut output) = child.stdout.take() else {
        drop(control);
        stop_and_reap(&mut child).await?;
        return Err(io::Error::other("missing worker acknowledgement pipe"));
    };
    // One deadline for both acknowledgements, storage acquisition and the run
    // byte. S only permits opening storage; R permits recovery and fixed work.
    let mut run_attempted = false;
    let start = tokio::select! {
        biased;
        _ = signals.wait() => Err(io::Error::other("supervisor stopped before run")),
        result = timeout(START_LIMIT, async {
            expect_ack(&mut output, WAITING).await?;
            control.write_all(&[START]).await?;
            expect_ack(&mut output, PREPARED).await?;
            send_run(&mut control, &mut run_attempted).await
        }) => {
            match result {
                Ok(result) => result,
                Err(_) => Err(io::Error::other("supervisor handshake timed out")),
            }
        }
    };
    if let Err(error) = start {
        drop(control);
        stop_and_reap(&mut child).await?;
        // Never recover on a pre-RUN failure: the worker was not authorized
        // to mutate the queue. If RUN delivery is uncertain, reconcile only
        // after confirmed reap and under the existing cooperative lease.
        if run_attempted {
            reconcile_reaped_worker(dir).await;
        }
        return Err(error);
    }
    // This is the daemon's own fixed worker, not a generic subprocess logger.
    // Drain concurrently with wait and cap output even if the child misbehaves.
    let mut drain = DrainTask(tokio::spawn(async move {
        let mut bytes = Vec::new();
        output
            .take(MAX_WORKER_OUTPUT + 1)
            .read_to_end(&mut bytes)
            .await?;
        if bytes.len() as u64 > MAX_WORKER_OUTPUT {
            return Err(io::Error::other("worker output limit exceeded"));
        }
        Ok::<_, io::Error>(bytes)
    }));
    // A failed output drain is also a supervisor failure, not a reason
    // to wait out the entire run budget. Successful EOF may precede wait.
    let mut early_output = None;
    let mut stopped_after_eof = false;
    let outcome = tokio::select! {
        biased;
        _ = signals.wait() => {
            drop(control);
            stop_and_reap(&mut child).await?;
            reconcile_reaped_worker(dir).await;
            return Err(io::Error::other("supervisor stopped; inspect durable job status"));
        }
        _ = tokio::time::sleep(RUN_LIMIT) => None,
        status = child.wait() => Some(status),
        output = &mut drain.0 => {
            match output {
                Ok(Ok(bytes)) => {
                    early_output = Some(bytes);
                    tokio::select! {
                        biased;
                        _ = signals.wait() => { stopped_after_eof = true; None },
                        status = timeout(REAP_LIMIT, child.wait()) => status.ok(),
                    }
                }
                Ok(Err(error)) => Some(Err(error)),
                Err(_) => Some(Err(io::Error::other("worker output drain failed"))),
            }
        },
    };
    drop(control);
    match outcome {
        Some(Ok(status)) if status.success() => {
            let bytes = match early_output {
                Some(bytes) => bytes,
                None => timeout(REAP_LIMIT, &mut drain.0)
                    .await
                    .map_err(|_| io::Error::other("worker output drain timed out"))?
                    .map_err(|_| io::Error::other("worker output drain failed"))??,
            };
            acknowledge(WAITING)?;
            acknowledge(PREPARED)?;
            acknowledge(&bytes)
        }
        Some(Ok(_)) => {
            reconcile_reaped_worker(dir).await;
            Err(io::Error::other(
                "maintenance worker failed; inspect durable job status",
            ))
        }
        Some(Err(error)) => {
            stop_and_reap(&mut child).await?;
            reconcile_reaped_worker(dir).await;
            Err(error)
        }
        None => {
            stop_and_reap(&mut child).await?;
            reconcile_reaped_worker(dir).await;
            Err(io::Error::other(if stopped_after_eof {
                "supervisor stopped; inspect durable job status"
            } else {
                "maintenance supervisor timed out; inspect durable job status"
            }))
        }
    }
}

/// The only supported worker operation is the existing fixed integrity check.
/// S permits opening storage, R permits recovery/claim after acknowledgement.
/// EOF or unexpected control bytes request a stop between jobs. An already
/// claimed check is allowed to finish; forced termination leaves it unknown on
/// the next startup. Neither the pipe nor a job ID is an auth credential.
pub async fn worker(dir: &Path, wait_window: bool) -> Result<(), Box<dyn std::error::Error>> {
    let mut signals = StopSignals::register()?;
    let stop = Arc::new(AtomicBool::new(false));
    let stop_reader = Arc::clone(&stop);
    let signal_notice = Arc::new(tokio::sync::Notify::new());
    let reader_notice = Arc::clone(&signal_notice);
    let (send_start, receive_start) = tokio::sync::oneshot::channel();
    let (send_run, receive_run) = tokio::sync::oneshot::channel();
    // One blocking reader, no Tokio stdin task preventing shutdown. Start is
    // bounded by the async receiver even if the control pipe stays open.
    let _control_reader = std::thread::Builder::new()
        .name("maintenance-control".into())
        .spawn(move || {
            let stdin = io::stdin();
            let mut input = stdin.lock();
            let mut byte = [0; 1];
            let start = input.read_exact(&mut byte).and_then(|()| {
                if byte == [START] {
                    Ok(())
                } else {
                    Err(io::Error::other("invalid worker start"))
                }
            });
            let valid = start.is_ok();
            if send_start.send(start).is_err() || !valid {
                return;
            }
            let run = input.read_exact(&mut byte).and_then(|()| {
                if byte == [RUN] {
                    Ok(())
                } else {
                    Err(io::Error::other("invalid worker run"))
                }
            });
            let valid = run.is_ok();
            if send_run.send(run).is_err() || !valid {
                return;
            }
            let _ = input.read(&mut byte);
            stop_reader.store(true, Ordering::Release);
            reader_notice.notify_one();
        })?;
    acknowledge(WAITING)?;
    tokio::select! {
        biased;
        _ = signals.wait() => return Err(io::Error::other("worker stopped before start").into()),
        result = timeout(START_LIMIT, receive_start) => {
            result.map_err(|_| io::Error::other("worker start timed out"))?
                .map_err(|_| io::Error::other("worker control unavailable"))??;
        }
    }
    let stop_signal = Arc::clone(&stop);
    let notice = Arc::clone(&signal_notice);
    let _signal_task = tokio::spawn(async move {
        signals.wait().await;
        stop_signal.store(true, Ordering::Release);
        notice.notify_one();
    });
    if stop.load(Ordering::Acquire) {
        return Err(io::Error::other("worker stopped before opening storage").into());
    }
    let mut startup = StartupRecovery::begin();
    let mut db = Instance::open(dir).await?;
    let result = async {
        if stop.load(Ordering::Acquire) { return Ok(true); }
        // Storage is open and leased, but no recovery or job claim has happened.
        acknowledge(PREPARED)?;
        tokio::select! {
            biased;
            _ = signal_notice.notified() => return Ok(true),
            result = timeout(START_LIMIT, receive_run) => {
                result.map_err(|_| io::Error::other("worker run authorization timed out"))?
                    .map_err(|_| io::Error::other("worker run control unavailable"))??;
            }
        }
        if stop.load(Ordering::Acquire) { return Ok(true); }
        let recovered = startup.recover(&mut db).await?;
        if stop.load(Ordering::Acquire) { return Ok(true); }
        startup.admit(&db).await?;
        if stop.load(Ordering::Acquire) { return Ok(true); }
        let clock = startup.clock()?;
        println!("maintenance ready; recovered={} unknown_maintenance_jobs={}", recovered.interrupted, recovered.unknown_maintenance_jobs);
        let mut completed = 0;
        let mut waited = false;
        let mut expired = 0u64;
        for _ in 0..BATCH_LIMIT {
            if stop.load(Ordering::Acquire) { break; }
            let mut stopped_before_expiry = false;
            let outcome = db.expire_check_queue_guarded(|utc| {
                clock.observe(utc)?;
                if stop.load(Ordering::Acquire) {
                    stopped_before_expiry = true;
                    return Err(ai_persistence::StoreError::JobTransition);
                }
                Ok(())
            }).await;
            if stopped_before_expiry { break; }
            let report = outcome?;
            expired += report.changed;
            if stop.load(Ordering::Acquire) { break; }
            // The expiry receipt is useful for bounded backlog draining, not
            // permission to claim an ID observed at an earlier time.
            if report.snapshot.expired != 0 && !report.snapshot.dispatch_pending() {
                continue;
            }
            let mut first_sample = true;
            let mut stopped_before_claim = false;
            let outcome = db.run_next_check_job_guarded(|utc| {
                clock.observe(utc)?;
                if first_sample && stop.load(Ordering::Acquire) {
                    stopped_before_claim = true;
                    return Err(ai_persistence::StoreError::JobTransition);
                }
                first_sample = false;
                Ok(())
            }).await;
            if stopped_before_claim { break; }
            match outcome? {
                CheckDispatchOutcome::Completed { state, .. } => {
                    if state != CheckJobState::Passed { return Err(ai_persistence::StoreError::JobCheckFailed); }
                    completed += 1;
                }
                CheckDispatchOutcome::Idle(queue) => {
                    if queue.expired != 0 { continue; }
                    if !wait_window || waited || queue.running != 0 { break; }
                    let Some(next) = queue.next_window_ms else { break; };
                    let now = clock.sample()?;
                    if now >= next { continue; }
                    let delay = Duration::from_millis(next - now);
                    if delay.is_zero() || delay > WINDOW_WAIT_LIMIT { break; }
                    waited = true;
                    let deadline = tokio::time::Instant::now() + delay;
                    tokio::select! {
                        biased;
                        _ = signal_notice.notified() => break,
                        _ = tokio::time::sleep_until(deadline) => {},
                    }
                    clock.verify_wake(tokio::time::Instant::now().saturating_duration_since(deadline))?;
                    clock.sample()?;
                }
            }
        }
        let queue = db.check_queue_snapshot(clock.sample()?).await?;
        let stopped = stop.load(Ordering::Acquire);
        let pending = queue.dispatch_pending();
        let expired_remaining = queue.expired != 0;
        let queued_total = queue.queued;
        println!("maintenance completed={completed} pending={pending} stop_requested={stopped}");
        println!("maintenance expired_cancelled={expired} expired_remaining={expired_remaining} queued_total={queued_total} next_window_ms={}", queue.next_window_ms.map_or_else(|| "none".to_owned(), |v| v.to_string()));
        println!("maintenance observed_ms={} unscheduled={} due={} future={} expired={} running={}",
            queue.observed_ms, queue.unscheduled, queue.due, queue.future, queue.expired, queue.running);
        Ok::<bool, ai_persistence::StoreError>(stopped)
    }.await;
    // Once startup recovery succeeded, this worker is the sole owner of
    // maintenance execution. If its batch fails, classify a durable running
    // claim immediately without trusting a potentially discontinuous clock.
    // If even this write fails, the next startup still handles the claim.
    if startup.admitted() && result.is_err() {
        match db.recover_check_jobs_preserving_timestamp().await {
            Ok(count) => eprintln!("maintenance abnormal exit; unknown_maintenance_jobs={count}"),
            Err(error) => eprintln!("maintenance recovery deferred: {error}"),
        }
    }
    db.close().await;
    if result? {
        return Err(
            io::Error::other("maintenance stop requested; inspect durable job status").into(),
        );
    }
    Ok(())
}

#[cfg(test)]
mod handshake_tests {
    use super::*;

    #[tokio::test]
    async fn run_attempt_is_recorded_even_when_pipe_write_fails() -> io::Result<()> {
        let (mut writer, reader) = tokio::io::duplex(1);
        drop(reader);
        let mut attempted = false;
        assert!(send_run(&mut writer, &mut attempted).await.is_err());
        assert!(attempted);
        Ok(())
    }

    #[tokio::test]
    async fn run_attempt_delivers_only_the_fixed_authorization_byte() -> io::Result<()> {
        let (mut writer, mut reader) = tokio::io::duplex(1);
        let mut attempted = false;
        send_run(&mut writer, &mut attempted).await?;
        assert!(attempted);
        assert_eq!(reader.read_u8().await?, RUN);
        Ok(())
    }
}
