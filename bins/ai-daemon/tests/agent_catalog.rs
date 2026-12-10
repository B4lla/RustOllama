#![cfg(target_os = "linux")]

use fs2::FileExt;
use serde_json::Value;
use std::{
    error::Error,
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    process::{Command, Output, Stdio},
};

type TestResult = Result<(), Box<dyn Error>>;
const DATA: &str = "agent-catalog.v1.json";
const PROFILE: &str = r#"{"id":"reader","role":"reviewer","local_model":"fixture","tools":["read"],"node":{"pinned":8}}"#;
const EDIT: &str = r#"{"id":"reader","role":"researcher","local_model":"new-fixture","tools":["search"],"node":"automatic"}"#;

fn directory() -> io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}

fn command(dir: &Path, action: &str, owner: &str, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_ai-daemon"));
    command
        .args(["lab-agent-catalog", action])
        .arg(dir)
        .args([owner, "workspace", "project", "chat"])
        .args(args);
    command
}

fn result(
    dir: &Path,
    action: &str,
    owner: &str,
    args: &[&str],
    input: Option<&str>,
) -> io::Result<Output> {
    let mut cmd = command(dir, action, owner, args);
    if let Some(input) = input {
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        let mut writer = child
            .stdin
            .take()
            .ok_or_else(|| io::Error::other("stdin"))?;
        writer.write_all(input.as_bytes())?;
        drop(writer);
        child.wait_with_output()
    } else {
        cmd.output()
    }
}

fn good(output: Output) -> Result<String, Box<dyn Error>> {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(String::from_utf8(output.stdout)?)
}

fn show(dir: &Path) -> Result<Value, Box<dyn Error>> {
    Ok(serde_json::from_str(&good(result(
        dir,
        "show",
        "owner",
        &[],
        None,
    )?)?)?)
}

#[test]
fn catalog_crud_survives_separate_processes_and_delete_is_not_replayed() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    assert!(!result(dir, "show", "owner", &[], None)?.status.success());
    assert_eq!(
        good(result(dir, "init", "owner", &[], None)?)?.trim(),
        "revision=0"
    );
    assert_eq!(
        good(result(dir, "create", "owner", &["0"], Some(PROFILE))?)?.trim(),
        "revision=1"
    );
    assert_eq!(show(dir)?["profiles"][0]["node"]["pinned"], 8);
    assert_eq!(
        good(result(dir, "update", "owner", &["1"], Some(EDIT))?)?.trim(),
        "revision=2"
    );
    let edited = show(dir)?;
    assert_eq!(edited["revision"], 2);
    assert_eq!(edited["profiles"][0]["local_model"], "new-fixture");
    assert_eq!(edited["profiles"][0]["tools"][0], "search");
    let contents = fs::read(dir.join(DATA))?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert!(
        !result(dir, "update", "owner", &["1"], Some(PROFILE))?
            .status
            .success()
    );
    assert!(
        !result(dir, "remove", "owner", &["2", "reader"], None)?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, contents);
    good(result(
        dir,
        "remove",
        "owner",
        &["2", "reader", "--confirm"],
        None,
    )?)?;
    assert_eq!(show(dir)?["profiles"].as_array().map(Vec::len), Some(0));
    assert_eq!(show(dir)?["revision"], 3);
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    assert!(!dir.join("state.sqlite3").exists());
    Ok(())
}

#[test]
fn catalog_rejects_foreign_scope_invalid_permissions_and_corrupt_file() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    good(result(dir, "init", "owner", &[], None)?)?;
    let original = fs::read(dir.join(DATA))?;
    assert!(
        !result(dir, "show", "other-owner", &[], None)?
            .status
            .success()
    );
    let elevated = PROFILE.replace("\"read\"", "\"replace\"");
    assert!(
        !result(dir, "create", "owner", &["0"], Some(&elevated))?
            .status
            .success()
    );
    let extra_field = PROFILE.replace("\"id\"", "\"grant\":true,\"id\"");
    assert!(
        !result(dir, "create", "owner", &["0"], Some(&extra_field))?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, original);
    fs::write(dir.join(DATA), b"{\"version\":2}")?;
    assert!(!result(dir, "show", "owner", &[], None)?.status.success());
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    assert_eq!(fs::read(dir.join(DATA))?, b"{\"version\":2}");
    Ok(())
}

#[test]
fn catalog_refuses_unsafe_targets_and_preserves_cooperative_concurrency() -> TestResult {
    let dir = directory()?;
    let dir = dir.path();
    let outside = directory()?;
    let target = outside.path().join("elsewhere");
    fs::write(&target, b"sentinel")?;
    symlink(&target, dir.join(DATA))?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert_eq!(fs::read(target)?, b"sentinel");
    assert!(!dir.join("agent-catalog.lock").exists());
    fs::remove_file(dir.join(DATA))?;
    fs::write(dir.join("instance.lock"), b"keep")?;
    assert!(!result(dir, "init", "owner", &[], None)?.status.success());
    assert_eq!(fs::read(dir.join("instance.lock"))?, b"keep");
    fs::remove_file(dir.join("instance.lock"))?;
    good(result(dir, "init", "owner", &[], None)?)?;

    let lock = File::options()
        .read(true)
        .write(true)
        .open(dir.join("agent-catalog.lock"))?;
    FileExt::try_lock_exclusive(&lock)?;
    assert!(
        !result(dir, "create", "owner", &["0"], Some(PROFILE))?
            .status
            .success()
    );
    FileExt::unlock(&lock)?;
    assert_eq!(show(dir)?["revision"], 0);
    good(result(dir, "create", "owner", &["0"], Some(PROFILE))?)?;
    assert_eq!(show(dir)?["revision"], 1);
    Ok(())
}
