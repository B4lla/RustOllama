//! Real daemon subprocess tests, only disposable private data directories.
use ai_domain::JobId;
use ai_persistence::{CheckJobState, Instance, StoreError};
use std::{
    error::Error,
    path::Path,
    process::{Output, Stdio},
    time::Duration,
};
use tokio::{process::Command, time::timeout};

type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
async fn daemon(command: &str, dir: &Path) -> Result<Output, Box<dyn Error>> {
    Ok(timeout(
        Duration::from_secs(30),
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg(command)
            .arg(dir)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await??)
}
#[tokio::test]
async fn explicit_supervisor_drains_fixed_queue_without_retrying_terminal_jobs() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let c = JobId::parse("cancelled")?;
    db.queue_check_job(&b, 100).await?;
    db.queue_check_job(&a, 100).await?;
    db.queue_check_job(&c, 90).await?;
    db.cancel_check_job(&c, 101).await?;
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)?.contains("maintenance completed=2 pending=false"));
    let db = Instance::open(dir.path()).await?;
    let before = db
        .check_job_status(&a)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(before.state, CheckJobState::Passed);
    assert_eq!(
        db.check_job_status(&b)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Passed
    );
    assert_eq!(
        db.check_job_status(&c)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Cancelled
    );
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)?.contains("maintenance completed=0 pending=false"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_job_status(&a).await?, Some(before));
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn worker_without_start_and_supervisor_with_busy_lease_do_not_claim() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("queued")?;
    db.queue_check_job(&job, 100).await?;
    assert!(
        !daemon("lab-supervise-maintenance", dir.path())
            .await?
            .status
            .success()
    );
    db.close().await;
    assert!(
        !daemon("lab-maintenance-worker", dir.path())
            .await?
            .status
            .success()
    );
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn invalid_start_and_open_pipe_timeout_leave_queue_untouched() -> TestResult {
    use tokio::io::AsyncWriteExt;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("queued")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    for input in [Some(b'X'), None] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("lab-maintenance-worker")
            .arg(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut pipe = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("missing control pipe"))?;
        if let Some(byte) = input {
            pipe.write_all(&[byte]).await?;
        }
        // Keep the pipe open: timeout must not require EOF or a blocking read to finish.
        assert!(
            !timeout(Duration::from_secs(20), child.wait())
                .await??
                .success()
        );
        drop(pipe);
        let db = Instance::open(dir.path()).await?;
        assert_eq!(
            db.check_job_status(&job)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
        db.close().await;
    }
    Ok(())
}

#[cfg(target_os = "linux")]
#[tokio::test]
async fn sigterm_before_start_exits_without_claim_or_recovery() -> TestResult {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("queued")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let mut child = Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .arg("lab-maintenance-worker")
        .arg(dir.path())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    let pipe = child
        .stdin
        .take()
        .ok_or_else(|| std::io::Error::other("missing control pipe"))?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| std::io::Error::other("missing stdout"))?;
    let mut lines = BufReader::new(stdout).lines();
    let line = timeout(Duration::from_secs(5), lines.next_line()).await??;
    assert_eq!(
        line.as_deref(),
        Some("maintenance worker waiting for start")
    );
    // Only the just-spawned test child is targeted, never a PID from a file.
    let pid = child
        .id()
        .ok_or_else(|| std::io::Error::other("child exited"))?;
    assert!(
        timeout(
            Duration::from_secs(3),
            Command::new("/bin/kill")
                .arg("-TERM")
                .arg(pid.to_string())
                .status()
        )
        .await??
        .success()
    );
    let status = timeout(Duration::from_secs(5), child.wait()).await??;
    drop(pipe);
    // Non-success is expected, but graceful handling must produce an exit code.
    assert_eq!(status.code(), Some(1));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn offline_inventory_cli_does_not_consume_or_recover_queue() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("queued")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let summary = daemon("lab-check-job-summary", dir.path()).await?;
    assert!(summary.status.success());
    assert!(
        String::from_utf8(summary.stdout)?
            .contains("queued=1 running=0 passed=0 failed=0 cancelled=0 unknown=0")
    );
    let listing = daemon("lab-list-check-jobs", dir.path()).await?;
    assert!(listing.status.success());
    let listing = String::from_utf8(listing.stdout)?;
    assert!(listing.contains("job=queued state=queued"));
    assert!(listing.contains("end_of_page=true"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn prepared_worker_without_run_byte_never_recovers_or_claims() -> TestResult {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("queued")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    for run in [Some(b'X'), None] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("lab-maintenance-worker")
            .arg(dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()?;
        let mut control = child
            .stdin
            .take()
            .ok_or_else(|| std::io::Error::other("missing control"))?;
        let output = child
            .stdout
            .take()
            .ok_or_else(|| std::io::Error::other("missing output"))?;
        let mut lines = BufReader::new(output).lines();
        assert_eq!(
            timeout(Duration::from_secs(5), lines.next_line())
                .await??
                .as_deref(),
            Some("maintenance worker waiting for start")
        );
        control.write_all(b"S").await?;
        assert_eq!(
            timeout(Duration::from_secs(10), lines.next_line())
                .await??
                .as_deref(),
            Some("maintenance worker prepared")
        );
        assert!(matches!(
            Instance::open(dir.path()).await,
            Err(StoreError::Busy)
        ));
        if let Some(byte) = run {
            control.write_all(&[byte]).await?;
        }
        assert!(
            !timeout(Duration::from_secs(20), child.wait())
                .await??
                .success()
        );
        drop(control);
        let db = Instance::open(dir.path()).await?;
        assert_eq!(
            db.check_job_status(&job)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
        db.close().await;
    }
    Ok(())
}

#[tokio::test]
async fn explicit_scheduled_batch_waits_for_near_window_and_never_replays_expired() -> TestResult {
    use ai_persistence::CheckWindow;
    use std::time::{SystemTime, UNIX_EPOCH};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let now = u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis())?;
    let past = JobId::parse("expired")?;
    let near = JobId::parse("near")?;
    let far = JobId::parse("far")?;
    db.schedule_check_job(
        &past,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.schedule_check_job(
        &near,
        now,
        CheckWindow {
            not_before_ms: now + 2500,
            expires_ms: now + 60_000,
        },
    )
    .await?;
    db.schedule_check_job(
        &far,
        now,
        CheckWindow {
            not_before_ms: now + 600_000,
            expires_ms: now + 660_000,
        },
    )
    .await?;
    db.close().await;
    let output = daemon("lab-supervise-scheduled-maintenance", dir.path()).await?;
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout)?;
    assert!(output.contains("maintenance completed=1"));
    assert!(output.contains("expired_cancelled=1"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&past)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Cancelled
    );
    assert_eq!(
        db.check_job_status(&near)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Passed
    );
    assert_eq!(
        db.check_job_status(&far)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_only_backlog_drains_multiple_batches_and_cli_is_observational() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    for n in 0..129 {
        db.schedule_check_job(
            &JobId::parse(&format!("expired-{n:03}"))?,
            100,
            CheckWindow {
                not_before_ms: 200,
                expires_ms: 300,
            },
        )
        .await?;
    }
    db.close().await;
    let view = daemon("lab-check-queue", dir.path()).await?;
    assert!(view.status.success());
    assert!(String::from_utf8(view.stdout)?.contains(
        "queued=129 running=0 unscheduled=0 due=0 future=0 expired=129 dispatch_pending=false"
    ));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.summarize_check_jobs().await?.queued, 129);
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(output.status.success());
    let output = String::from_utf8(output.stdout)?;
    assert!(output.contains("maintenance completed=0 pending=false"));
    assert!(output.contains("expired_cancelled=129 expired_remaining=false queued_total=0"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.summarize_check_jobs().await?.cancelled, 129);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn pending_cli_and_candidate_exclude_cancelled_without_claiming() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let pending = JobId::parse("pending")?;
    let cancelled = JobId::parse("cancelled")?;
    db.queue_check_job(&pending, 100).await?;
    db.queue_check_job(&cancelled, 50).await?;
    db.cancel_check_job(&cancelled, 150).await?;
    db.close().await;
    let output = daemon("lab-check-queue", dir.path()).await?;
    assert!(output.status.success());
    assert!(String::from_utf8(output.stdout)?.contains("candidate_job=pending"));
    let output = daemon("lab-list-pending-check-jobs", dir.path()).await?;
    assert!(output.status.success());
    let listing = String::from_utf8(output.stdout)?;
    assert!(listing.contains("job=pending state=queued"));
    assert!(!listing.contains("job=cancelled"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&pending)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn batch_cli_admission_cancellation_and_detail_inventory() -> TestResult {
    async fn call(
        dir: &std::path::Path,
        command: &str,
        args: &[&str],
    ) -> Result<std::process::Output, Box<dyn std::error::Error>> {
        Ok(timeout(
            Duration::from_secs(20),
            Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
                .arg(command)
                .arg(dir)
                .args(args)
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await??)
    }
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    db.close().await;
    assert!(
        call(dir.path(), "lab-queue-check-batch", &["a", "b"])
            .await?
            .status
            .success()
    );
    assert!(
        !call(dir.path(), "lab-queue-check-batch", &["c", "a"])
            .await?
            .status
            .success()
    );
    assert!(
        !call(dir.path(), "lab-cancel-check-batch", &["a", "b"])
            .await?
            .status
            .success()
    );
    assert!(
        !call(
            dir.path(),
            "lab-cancel-check-batch",
            &["--confirm", "a", "missing"]
        )
        .await?
        .status
        .success()
    );
    let output = call(dir.path(), "lab-check-details", &["pending"]).await?;
    assert!(output.status.success());
    let listing = String::from_utf8(output.stdout)?;
    assert!(listing.contains("job=a state=queued") && listing.contains("job=b state=queued"));
    assert!(!listing.contains("job=c"));
    assert!(
        call(
            dir.path(),
            "lab-cancel-check-batch",
            &["--confirm", "a", "b"]
        )
        .await?
        .status
        .success()
    );
    let output = call(dir.path(), "lab-check-details", &["pending"]).await?;
    assert!(output.status.success());
    assert!(!String::from_utf8(output.stdout)?.contains("state=queued"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.summarize_check_jobs().await?.cancelled, 2);
    assert_eq!(db.summarize_check_jobs().await?.queued, 0);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn supervisor_rejects_future_projection_without_expiring_old_windows() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let expired = JobId::parse("expired")?;
    let future = JobId::parse("future-projection")?;
    db.schedule_check_job(
        &expired,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.queue_check_job(&future, i64::MAX as u64).await?;
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(!output.status.success());
    let db = Instance::open(dir.path()).await?;
    for id in [&expired, &future] {
        assert_eq!(
            db.check_job_status(id)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
        assert_eq!(
            db.check_job_history(id)
                .await?
                .ok_or(StoreError::Integrity)?
                .len(),
            1
        );
    }
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn supervisor_reopens_interrupted_claim_without_retry() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let interrupted = JobId::parse("interrupted")?;
    let next = JobId::parse("next")?;
    db.queue_check_job(&interrupted, 100).await?;
    db.queue_check_job(&next, 101).await?;
    let mut observations = 0;
    assert!(matches!(
        db.run_check_job_guarded(&interrupted, |_| {
            observations += 1;
            if observations == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(output.status.success());
    let report = String::from_utf8(output.stdout)?;
    assert!(report.contains("unknown_maintenance_jobs=1"));
    assert!(report.contains("maintenance completed=1 pending=false"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&interrupted)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_job_status(&next)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Passed
    );
    let history = db.check_job_history(&interrupted).await?;
    db.close().await;
    assert!(
        daemon("lab-supervise-maintenance", dir.path())
            .await?
            .status
            .success()
    );
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_job_history(&interrupted).await?, history);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn offline_expiry_and_direct_claim_reject_future_projection() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let expired = JobId::parse("expired")?;
    let ready = JobId::parse("ready")?;
    db.schedule_check_job(
        &expired,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.queue_check_job(&ready, 100).await?;
    db.queue_check_job(&JobId::parse("future-floor")?, i64::MAX as u64)
        .await?;
    db.close().await;
    assert!(
        !daemon("lab-expire-check-windows", dir.path())
            .await?
            .status
            .success()
    );
    let output = timeout(
        Duration::from_secs(20),
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("run-check-job")
            .arg(dir.path())
            .arg("ready")
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await??;
    assert!(!output.status.success());
    let db = Instance::open(dir.path()).await?;
    for id in [&expired, &ready] {
        assert_eq!(
            db.check_job_status(id)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            CheckJobState::Queued
        );
        assert_eq!(
            db.check_job_history(id)
                .await?
                .ok_or(StoreError::Integrity)?
                .len(),
            1
        );
    }
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn blocked_supervisor_recovers_unknown_claim_but_does_not_dispatch() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let running = JobId::parse("interrupted")?;
    let future = JobId::parse("future")?;
    db.queue_check_job(&running, 100).await?;
    let mut samples = 0;
    assert!(matches!(
        db.run_check_job_guarded(&running, |_| {
            samples += 1;
            if samples == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    let prior = db
        .check_job_status(&running)
        .await?
        .ok_or(StoreError::Integrity)?;
    db.queue_check_job(&future, i64::MAX as u64).await?;
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(!output.status.success());
    assert!(String::from_utf8(output.stderr)?.contains("clock blocked"));
    let db = Instance::open(dir.path()).await?;
    let status = db
        .check_job_status(&running)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(status.state, CheckJobState::Unknown);
    assert_eq!(status.updated_ms, prior.updated_ms);
    assert_eq!(
        db.check_job_status(&future)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn normal_daemon_refuses_readiness_when_durable_clock_floor_is_future() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let job = JobId::parse("future")?;
    db.queue_check_job(&job, i64::MAX as u64).await?;
    db.close().await;
    let output = daemon("serve", dir.path()).await?;
    assert!(!output.status.success());
    assert!(!String::from_utf8(output.stdout)?.contains("ready"));
    assert!(String::from_utf8(output.stderr)?.contains("clock blocked"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn two_supervisors_never_duplicate_a_durable_check() -> TestResult {
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let id = JobId::parse("one-attempt")?;
    db.queue_check_job(&id, 100).await?;
    db.close().await;
    let (a, b) = tokio::join!(
        daemon("lab-supervise-maintenance", dir.path()),
        daemon("lab-supervise-maintenance", dir.path()),
    );
    let (a, b) = (a?, b?);
    assert!(a.status.success() || b.status.success());
    let db = Instance::open(dir.path()).await?;
    let state = db
        .check_job_status(&id)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(state.state, CheckJobState::Passed);
    let events = db
        .check_job_history(&id)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(
        events
            .iter()
            .filter(|event| event.state == CheckJobState::Running)
            .count(),
        1
    );
    assert_eq!(events.len(), 3);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn manual_execution_recovers_interrupted_without_replay() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let interrupted = JobId::parse("interrupted")?;
    let next = JobId::parse("next")?;
    db.queue_check_job(&interrupted, 100).await?;
    db.queue_check_job(&next, 101).await?;
    let mut samples = 0;
    assert!(matches!(
        db.run_check_job_guarded(&interrupted, |_| {
            samples += 1;
            if samples == 1 {
                Ok(())
            } else {
                Err(StoreError::MaintenanceClock)
            }
        })
        .await,
        Err(StoreError::MaintenanceClock)
    ));
    db.close().await;
    let run = |id: &str| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_ai-daemon"));
        command
            .arg("run-check-job")
            .arg(dir.path())
            .arg(id)
            .stdin(Stdio::null())
            .kill_on_drop(true);
        command
    };
    let rejected = timeout(Duration::from_secs(30), run(interrupted.as_str()).output()).await??;
    assert!(!rejected.status.success());
    let passed = timeout(Duration::from_secs(30), run(next.as_str()).output()).await??;
    assert!(passed.status.success());
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&interrupted)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Unknown
    );
    assert_eq!(
        db.check_job_status(&next)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Passed
    );
    assert_eq!(
        db.check_job_history(&interrupted)
            .await?
            .ok_or(StoreError::Integrity)?
            .len(),
        3
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn manual_expiry_rejects_future_floor() -> TestResult {
    use ai_persistence::CheckWindow;
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let id = JobId::parse("expired")?;
    db.schedule_check_job(
        &id,
        100,
        CheckWindow {
            not_before_ms: 200,
            expires_ms: 300,
        },
    )
    .await?;
    db.queue_check_job(&JobId::parse("future")?, i64::MAX as u64)
        .await?;
    db.close().await;
    let output = daemon("lab-expire-check-windows", dir.path()).await?;
    assert!(!output.status.success());
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.check_job_status(&id)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn supervised_startup_refuses_future_run_floor_and_preserves_queued() -> TestResult {
    use ai_domain::{
        CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version,
    };
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("owner")?;
    let run = RunId::parse("future-run")?;
    let at = i64::MAX as u64;
    db.append_event(&RunEvent::new(RunEventInput {
        run: run.clone(),
        owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: at,
        timestamp_ms: at,
        origin: Origin::Local,
        state: RunState::Queued,
    })?)
    .await?;
    let job = JobId::parse("queued-check")?;
    db.queue_check_job(&job, 100).await?;
    db.close().await;
    let output = daemon("lab-supervise-maintenance", dir.path()).await?;
    assert!(!output.status.success());
    assert!(!String::from_utf8(output.stdout)?.contains("maintenance ready"));
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 1);
    assert_eq!(
        db.check_job_status(&job)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CheckJobState::Queued
    );
    db.close().await;
    Ok(())
}
