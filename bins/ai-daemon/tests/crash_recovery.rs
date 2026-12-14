//! Real process termination, using only a disposable synthetic database.
use ai_domain::{
    ConversationId, CorrelationId, MessageId, Origin, OwnerId, ProjectId, RunEvent, RunEventInput,
    RunId, RunState, Version, WorkspaceId,
};
use ai_persistence::{
    Instance, Language, MessageRole, PreferenceScope, Setting, StoreError, Theme,
};
use std::{
    error::Error,
    fs, io,
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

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
        if child.try_wait()?.is_some() {
            return Err(io::Error::other("child exited before ready"));
        }
        if ready() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(io::Error::other("child readiness timeout"));
        }
        thread::sleep(Duration::from_millis(25));
    }
}
fn event(sequence: u64, state: RunState) -> Result<RunEvent, Box<dyn Error>> {
    Ok(RunEvent::new(RunEventInput {
        owner: OwnerId::parse("fixture-owner")?,
        run: RunId::parse("fixture-run")?,
        correlation: CorrelationId::parse("fixture-correlation")?,
        created_ms: 100,
        timestamp_ms: 100 + sequence,
        sequence,
        version: Version::V1,
        origin: Origin::Local,
        state,
    })?)
}
// Spawned ONLY by the parent test with an explicit temp-directory argument.
// Ignored by regular cargo test so it cannot block a normal run.
#[tokio::test]
#[ignore = "subprocess fixture; parent runs it with --ignored --exact"]
async fn crash_fixture_child() -> TestResult {
    let dir = std::env::var_os(FIXTURE_ENV)
        .ok_or_else(|| io::Error::other("missing fixture directory"))?;
    let dir = Path::new(&dir);
    let mut db = Instance::initialize(dir).await?;
    let owner = OwnerId::parse("fixture-owner")?;
    let workspace = WorkspaceId::parse("fixture-workspace")?;
    let project = ProjectId::parse("fixture-project")?;
    let chat = ConversationId::parse("fixture-chat")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_workspace(42, &workspace).await?;
    db.create_project(42, &project, &workspace).await?;
    db.rename_project(42, &project, "Fixture Project").await?;
    db.create_named_conversation(42, &chat, "Fixture Chat", 100)
        .await?;
    db.bind_conversation_project(42, &chat, &project).await?;
    db.append_message(
        42,
        &chat,
        &MessageId::parse("fixture-message")?,
        MessageRole::User,
        "persisted fixture",
        101,
    )
    .await?;
    db.set_owner_preference(42, &PreferenceScope::Global, Setting::Theme(Theme::Dark))
        .await?;
    db.set_owner_preference(
        42,
        &PreferenceScope::Project(project),
        Setting::Language(Language::Spanish),
    )
    .await?;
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
    let mut fixture = ChildGuard(
        Command::new(std::env::current_exe()?)
            .args(["--ignored", "--exact", "crash_fixture_child"])
            .env(FIXTURE_ENV, dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    wait_for(&mut fixture.0, || {
        dir.path().join("fixture-ready").is_file()
    })?;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    fixture.0.kill()?;
    fixture.0.wait()?;
    // Actual daemon foreground recovery. A ready line is printed only after the
    // committed recovery transaction; read through a bounded channel wait.
    let mut daemon = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("serve")
            .arg(dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let stdout = daemon
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let (send, receive) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let result = io::BufReader::new(stdout)
            .read_line(&mut line)
            .map(|_| line);
        let _ = send.send(result);
    });
    let line = receive.recv_timeout(Duration::from_secs(15))??;
    assert!(
        line.contains("ready (no IPC); recovered=1"),
        "unexpected readiness: {line}"
    );
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    daemon.0.kill()?;
    daemon.0.wait()?;
    reader
        .join()
        .map_err(|_| io::Error::other("readiness reader failed"))?;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.status().await?.interrupted_count, 1);
    assert_eq!(db.recover_interrupted(1000).await?.interrupted, 0);
    let rows = db
        .events_after(
            &OwnerId::parse("fixture-owner")?,
            &RunId::parse("fixture-run")?,
            0,
            10,
        )
        .await?;
    assert_eq!(rows.len(), 3);
    assert_eq!(rows[2].event.state(), RunState::Interrupted);
    let project = ProjectId::parse("fixture-project")?;
    let workspace = WorkspaceId::parse("fixture-workspace")?;
    let chat = ConversationId::parse("fixture-chat")?;
    let projects = db.list_projects(42, &workspace, None, 1).await?;
    assert_eq!(projects[0].display_name, "Fixture Project");
    let chats = db.list_conversations(42, None, 1).await?;
    assert_eq!(chats[0].title.as_deref(), Some("Fixture Chat"));
    assert_eq!(
        db.conversation_project(42, &chat)
            .await?
            .ok_or(StoreError::Integrity)?
            .project,
        project
    );
    let messages = db.read_messages(42, &chat, 0, 1).await?;
    assert_eq!(messages[0].body, "persisted fixture");
    let settings = db
        .owner_preference_snapshot(42, &PreferenceScope::Project(project))
        .await?;
    assert_eq!(
        settings.theme.ok_or(StoreError::Integrity)?.value,
        Setting::Theme(Theme::Dark)
    );
    assert_eq!(
        settings.language.ok_or(StoreError::Integrity)?.value,
        Setting::Language(Language::Spanish)
    );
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
    let mut daemon = ChildGuard(
        Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
            .arg("serve")
            .arg(dir.path())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let stdout = daemon
        .0
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("missing stdout"))?;
    let (send, receive) = std::sync::mpsc::channel();
    let reader = thread::spawn(move || {
        use std::io::BufRead;
        let mut line = String::new();
        let _ = send.send(
            io::BufReader::new(stdout)
                .read_line(&mut line)
                .map(|_| line),
        );
    });
    let line = receive.recv_timeout(Duration::from_secs(15))??;
    assert!(
        line.contains("ready (no IPC); recovered=0"),
        "unexpected readiness: {line}"
    );
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::Busy)
    ));
    daemon.0.kill()?;
    daemon.0.wait()?;
    reader
        .join()
        .map_err(|_| io::Error::other("readiness reader failed"))?;
    Instance::check(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn fixture_snapshot_receipt_checks_exact_bytes_and_dedicated_restore() -> TestResult {
    use ai_persistence::{restore_reviewed_fixture, review_fixture_snapshot};
    let private_dir = || -> io::Result<tempfile::TempDir> {
        let d = tempfile::tempdir()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700))?;
        }
        Ok(d)
    };
    let source = private_dir()?;
    let exported = private_dir()?;
    let target = private_dir()?;
    let path = exported.path().join("backup.sqlite3");
    let db = Instance::initialize(source.path()).await?;
    db.set_autostart_preference(true).await?;
    db.append_event(&event(1, RunState::Queued)?).await?;
    let receipt = db.export_fixture_snapshot(&path).await?;
    assert!(db.export_fixture_snapshot(&path).await.is_err());
    db.close().await;

    assert_eq!(review_fixture_snapshot(&path).await?, receipt);
    let before = fs::read(&path)?;
    assert_eq!(receipt.bytes, before.len() as u64);
    let mut wrong = receipt;
    wrong.sha256[0] ^= 1;
    assert!(matches!(
        restore_reviewed_fixture(&path, target.path(), wrong).await,
        Err(StoreError::SnapshotReceiptMismatch)
    ));
    assert!(!target.path().join("state.sqlite3").exists());
    wrong = receipt;
    wrong.schema -= 1;
    assert!(matches!(
        restore_reviewed_fixture(&path, target.path(), wrong).await,
        Err(StoreError::SnapshotReceiptMismatch)
    ));
    assert!(!target.path().join("state.sqlite3").exists());

    let unrelated = target.path().join("keep.txt");
    fs::write(&unrelated, b"preserve")?;
    assert!(matches!(
        restore_reviewed_fixture(&path, target.path(), receipt).await,
        Err(StoreError::UnsafePath)
    ));
    assert_eq!(fs::read(&unrelated)?, b"preserve");
    fs::remove_file(unrelated)?;
    restore_reviewed_fixture(&path, target.path(), receipt).await?;
    assert_eq!(fs::read(&path)?, before);
    assert!(
        restore_reviewed_fixture(&path, target.path(), receipt)
            .await
            .is_err()
    );
    let restored = Instance::open(target.path()).await?;
    assert_eq!(restored.status().await?.interrupted_count, 1);
    assert!(!restored.product_preferences().await?.autostart_requested);
    restored.close().await;

    let source = Instance::open(source.path()).await?;
    assert!(source.product_preferences().await?.autostart_requested);
    assert_eq!(source.status().await?.interrupted_count, 0);
    source.close().await;
    Ok(())
}

#[test]
fn cli_exports_reviews_and_restores_the_same_receipt() -> TestResult {
    let source = tempfile::tempdir()?;
    let exported = tempfile::tempdir()?;
    let target = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for dir in [&source, &exported, &target] {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let file = exported.path().join("backup.sqlite3");
    assert!(
        Command::new(exe)
            .arg("bootstrap")
            .arg(source.path())
            .output()?
            .status
            .success()
    );
    let export = Command::new(exe)
        .arg("lab-backup")
        .arg(source.path())
        .arg(&file)
        .output()?;
    assert!(
        export.status.success(),
        "{}",
        String::from_utf8_lossy(&export.stderr)
    );
    let review = Command::new(exe)
        .arg("lab-review-backup")
        .arg(&file)
        .output()?;
    assert!(
        review.status.success(),
        "{}",
        String::from_utf8_lossy(&review.stderr)
    );
    let exported = String::from_utf8(export.stdout)?;
    let reviewed = String::from_utf8(review.stdout)?;
    assert_eq!(exported.lines().last(), reviewed.lines().last());
    let receipt: Vec<_> = reviewed
        .split_ascii_whitespace()
        .filter_map(|field| field.split_once('=').map(|(_, value)| value))
        .collect();
    assert_eq!(receipt.len(), 4);
    let restored = Command::new(exe)
        .arg("lab-restore-reviewed")
        .arg(&file)
        .arg(target.path())
        .args(&receipt[..3])
        .output()?;
    assert!(
        restored.status.success(),
        "{}",
        String::from_utf8_lossy(&restored.stderr)
    );
    assert!(
        Command::new(exe)
            .arg("check")
            .arg(target.path())
            .output()?
            .status
            .success()
    );
    Ok(())
}
