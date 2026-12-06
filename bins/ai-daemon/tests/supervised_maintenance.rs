//! Real daemon subprocess tests, only disposable private data directories.
use ai_domain::JobId;
use ai_persistence::{CheckJobState, Instance, StoreError};
use std::{error::Error, path::Path, process::{Output, Stdio}, time::Duration};
use tokio::{process::Command, time::timeout};

type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
async fn daemon(command: &str, dir: &Path) -> Result<Output, Box<dyn Error>> {
    Ok(timeout(Duration::from_secs(30), Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .arg(command).arg(dir).stdin(Stdio::null()).kill_on_drop(true).output()).await??)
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
    let before = db.check_job_status(&a).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(before.state, CheckJobState::Passed);
    assert_eq!(db.check_job_status(&b).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Passed);
    assert_eq!(db.check_job_status(&c).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Cancelled);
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
    assert!(!daemon("lab-supervise-maintenance", dir.path()).await?.status.success());
    db.close().await;
    assert!(!daemon("lab-maintenance-worker", dir.path()).await?.status.success());
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_job_status(&job).await?.ok_or(StoreError::Integrity)?.state, CheckJobState::Queued);
    db.close().await;
    Ok(())
}
