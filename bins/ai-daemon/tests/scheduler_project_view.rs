#![cfg(all(target_os = "linux", feature = "linux-scheduler-project-view"))]

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    process::{Command, Output},
};

type TestResult = Result<(), Box<dyn std::error::Error>>;
fn private() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}
fn cli(args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_ai-daemon"))
        .args(args)
        .output()
}
fn success(args: &[&str]) -> TestResult {
    let out = cli(args)?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    Ok(())
}
fn path(p: &Path) -> Result<&str, Box<dyn std::error::Error>> {
    p.to_str().ok_or_else(|| "invalid fixture path".into())
}

#[test]
fn product_project_view_rejects_mismatched_retired_and_uninitialized_scopes() -> TestResult {
    let data = private()?;
    let schedule = private()?;
    let empty = private()?;
    let d = path(data.path())?;
    let s = path(schedule.path())?;
    let e = path(empty.path())?;
    success(&["init", d])?;
    success(&["bind-local-owner", d, "alice"])?;
    success(&["lab-create-workspace", d, "w"])?;
    success(&["lab-create-project", d, "p", "w"])?;
    success(&["lab-create-project", d, "other", "w"])?;
    success(&[
        "lab-scheduler",
        "init",
        s,
        "alice",
        "w",
        "p",
        "-",
        "1",
        "1",
        "--confirm-private",
    ])?;
    let out = cli(&["lab-project-scheduler", d, s, "p", "jobs", "-", "16"])?;
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let json: serde_json::Value = serde_json::from_slice(&out.stdout)?;
    assert_eq!(json["dispatch_authorized"], false);
    assert_eq!(json["result"]["kind"], "jobs");
    assert_eq!(json["result"]["page"]["records"], serde_json::json!([]));
    let out = cli(&["lab-project-scheduler", d, s, "p", "history", "0", "16"])?;
    assert!(out.status.success());
    let wrong = cli(&["lab-project-scheduler", d, s, "other", "jobs", "-", "16"])?;
    assert!(!wrong.status.success());
    assert!(wrong.stdout.is_empty());
    assert!(
        !cli(&["lab-project-scheduler", d, d, "p", "jobs", "-", "16"])?
            .status
            .success()
    );
    assert!(
        !cli(&["lab-project-scheduler", d, e, "p", "jobs", "-", "16"])?
            .status
            .success()
    );
    assert_eq!(fs::read_dir(empty.path())?.count(), 0);
    assert!(
        !cli(&["lab-project-scheduler", d, s, "p", "jobs", "-", "65"])?
            .status
            .success()
    );
    success(&["lab-retire-project", d, "p", "--confirm"])?;
    assert!(
        !cli(&["lab-project-scheduler", d, s, "p", "jobs", "-", "16"])?
            .status
            .success()
    );
    Ok(())
}
