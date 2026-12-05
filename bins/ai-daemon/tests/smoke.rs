use std::{io, process::Command};

#[test]
fn offline_commands_create_backup_restore_and_refuse_overwrite() -> io::Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let c = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        for dir in [&a, &b, &c] { fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?; }
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let out = Command::new(exe).arg("init").arg(a.path()).output()?;
    assert!(out.status.success(), "init failed: {}", String::from_utf8_lossy(&out.stderr));
    let out = Command::new(exe).arg("status").arg(a.path()).output()?;
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).contains("schema=5 wal=true runs=0 interrupted=0"));
    assert!(Command::new(exe).arg("check").arg(a.path()).output()?.status.success());
    assert!(!Command::new(exe).arg("check").arg(c.path()).output()?.status.success());
    let backup = b.path().join("snapshot.sqlite3");
    assert!(Command::new(exe).arg("lab-backup").arg(a.path()).arg(&backup).status()?.success());
    assert!(Command::new(exe).arg("lab-restore").arg(&backup).arg(c.path()).status()?.success());
    assert!(!Command::new(exe).arg("lab-restore").arg(&backup).arg(c.path()).output()?.status.success());
    assert!(!Command::new(exe).arg("invalid").output()?.status.success());
    Ok(())
}

#[test]
fn policy_preferences_survive_separate_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(Command::new(exe).arg("init").arg(dir.path()).status()?.success());
    let before = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(before.status.success());
    let before = String::from_utf8_lossy(&before.stdout);
    assert!(before.contains("api_budget_eur=0 billable_api=false paid_fallback=false auto_push=false"));
    assert!(before.contains("autostart_requested=false autostart_activation=unavailable"));
    assert!(Command::new(exe).arg("set-autostart").arg(dir.path()).arg("on").status()?.success());
    assert!(!Command::new(exe).arg("set-autostart").arg(dir.path()).arg("invalid").status()?.success());
    let after = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(after.status.success());
    assert!(String::from_utf8_lossy(&after.stdout).contains("autostart_requested=true autostart_activation=unavailable"));
    assert!(!Command::new(exe).arg("backup").arg(dir.path()).arg(dir.path().join("snapshot.sqlite3")).status()?.success());
    assert!(!dir.path().join("snapshot.sqlite3").exists());
    Ok(())
}

#[test]
fn fixed_check_job_runs_across_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(Command::new(exe).arg("init").arg(dir.path()).status()?.success());
    let job = |command: &str, id: &str| Command::new(exe).arg(command).arg(dir.path()).arg(id).output();
    assert!(job("queue-check-job", "first")?.status.success());
    assert!(!job("queue-check-job", "first")?.status.success());
    assert!(job("run-check-job", "first")?.status.success());
    let result = job("check-job-status", "first")?;
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("state=passed"));
    assert!(!job("run-check-job", "first")?.status.success());
    assert!(job("queue-check-job", "second")?.status.success());
    assert!(job("cancel-check-job", "second")?.status.success());
    assert!(!job("run-check-job", "second")?.status.success());
    Ok(())
}
