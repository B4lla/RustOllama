//! Real process termination, using only a disposable synthetic database.
use ai_domain::{CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState, Version};
use ai_persistence::{Instance, StoreError};
use std::{error::Error, fs, io, path::Path, process::{Child, Command, Stdio}, thread, time::{Duration, Instant}};

type TestResult = Result<(), Box<dyn Error>>;
const FIXTURE_ENV: &str = "RUST_AI_CRASH_FIXTURE_DIRECTORY";
struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn wait_for(child: &mut Child, mut ready: impl FnMut() -> bool) -> io::Result<()> {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if child.try_wait()?.is_some() { return Err(io::Error::other("child exited before ready")); }
        if ready() { return Ok(()); }
        if Instant::now() >= deadline { return Err(io::Error::other("child readiness timeout")); }
        thread::sleep(Duration::from_millis(25));
    }
}
fn event(sequence: u64, state: RunState) -> Result<RunEvent, Box<dyn Error>> {
    Ok(RunEvent::new(RunEventInput {
        owner: OwnerId::parse("fixture-owner")?, run: RunId::parse("fixture-run")?,
        correlation: CorrelationId::parse("fixture-correlation")?, created_ms: 100,
        timestamp_ms: 100 + sequence, sequence, version: Version::V1, origin: Origin::Local, state,
    })?)
}
// Spawned ONLY by the parent test with an explicit temp-directory argument.
// Ignored by regular cargo test so it cannot block a normal run.
#[tokio::test]
#[ignore = "subprocess fixture; parent runs it with --ignored --exact"]
async fn crash_fixture_child() -> TestResult {
    let dir = std::env::var_os(FIXTURE_ENV).ok_or_else(|| io::Error::other("missing fixture directory"))?;
    let dir = Path::new(&dir);
    let db = Instance::initialize(dir).await?;
    db.append_event(&event(1, RunState::Queued)?).await?;
    db.append_event(&event(2, RunState::RunningTool)?).await?;
    fs::write(dir.join("fixture-ready"), b"ready")?;
    // Keep the database and lease open until the parent terminates this process.
    std::future::pending::<()>().await;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn hard_kill_releases_lease_and_daemon_recovers_exactly_once() -> TestResult {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut fixture = ChildGuard(Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", "crash_fixture_child"])
        .env(FIXTURE_ENV, dir.path()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?);
    wait_for(&mut fixture.0, || dir.path().join("fixture-ready").is_file())?;
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::Busy)));
    fixture.0.kill()?;
    fixture.0.wait()?;
    // Actual daemon foreground recovery. A ready line is printed only after the
    // committed recovery transaction; read through a bounded channel wait.
    let mut daemon = ChildGuard(Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .arg("serve").arg(dir.path()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let stdout = daemon.0.stdout.take().ok_or_else(|| io::Error::other("missing stdout"))?;
    let (send, receive) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let result = io::BufReader::new(stdout).read_line(&mut line).map(|_| line);
        let _ = send.send(result);
    });
    let line = receive.recv_timeout(Duration::from_secs(15))??;
    assert!(line.contains("ready (no IPC); recovered=1"), "unexpected readiness: {line}");
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::Busy)));
    daemon.0.kill()?;
    daemon.0.wait()?;
    reader.join().map_err(|_| io::Error::other("readiness reader failed"))?;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.status().await?.interrupted_count, 1);
    assert_eq!(db.recover_interrupted(1000).await?.interrupted, 0);
    let rows = db.events_after(&OwnerId::parse("fixture-owner")?, &RunId::parse("fixture-run")?, 0, 10).await?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].event.state(), RunState::Interrupted);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn foreground_daemon_bootstraps_empty_directory() -> TestResult {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    assert!(!dir.path().join("state.sqlite3").exists());
    let mut daemon = ChildGuard(Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .arg("serve").arg(dir.path()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?);
    let stdout = daemon.0.stdout.take().ok_or_else(|| io::Error::other("missing stdout"))?;
    let (send, receive) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let _ = send.send(io::BufReader::new(stdout).read_line(&mut line).map(|_| line));
    });
    let line = receive.recv_timeout(Duration::from_secs(15))??;
    assert!(line.contains("ready (no IPC); recovered=0"), "unexpected readiness: {line}");
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::Busy)));
    daemon.0.kill()?;
    daemon.0.wait()?;
    reader.join().map_err(|_| io::Error::other("readiness reader failed"))?;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.status().await?.schema_version, ai_persistence::CURRENT_SCHEMA_VERSION);
    db.close().await;
    Ok(())
}
