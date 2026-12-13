use std::{io, process::Command};

#[test]
fn offline_commands_create_backup_restore_and_refuse_overwrite() -> io::Result<()> {
    let a = tempfile::tempdir()?;
    let b = tempfile::tempdir()?;
    let c = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        for dir in [&a, &b, &c] {
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        }
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let out = Command::new(exe).arg("init").arg(a.path()).output()?;
    assert!(
        out.status.success(),
        "init failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let out = Command::new(exe).arg("status").arg(a.path()).output()?;
    assert!(out.status.success());
    assert!(
        String::from_utf8_lossy(&out.stdout).contains("schema=44 wal=true runs=0 interrupted=0")
    );
    assert!(
        Command::new(exe)
            .arg("check")
            .arg(a.path())
            .output()?
            .status
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("check")
            .arg(c.path())
            .output()?
            .status
            .success()
    );
    let preflight = Command::new(exe)
        .arg("lab-backup-preflight")
        .arg(a.path())
        .output()?;
    assert!(preflight.status.success());
    let preflight = String::from_utf8_lossy(&preflight.stdout);
    assert!(preflight.contains("cas=unknown fixture_blocked=false backup_authorized=false"));
    assert!(preflight.contains("table=maintenance_history rows=0"));
    let backup = b.path().join("snapshot.sqlite3");
    assert!(
        Command::new(exe)
            .arg("lab-backup")
            .arg(a.path())
            .arg(&backup)
            .status()?
            .success()
    );
    assert!(
        Command::new(exe)
            .arg("lab-restore")
            .arg(&backup)
            .arg(c.path())
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("lab-restore")
            .arg(&backup)
            .arg(c.path())
            .output()?
            .status
            .success()
    );
    assert!(!Command::new(exe).arg("invalid").output()?.status.success());
    Ok(())
}

#[test]
fn policy_preferences_survive_separate_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(
        Command::new(exe)
            .arg("init")
            .arg(dir.path())
            .status()?
            .success()
    );
    let before = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(before.status.success());
    let before = String::from_utf8_lossy(&before.stdout);
    assert!(
        before.contains("api_budget_eur=0 billable_api=false paid_fallback=false auto_push=false")
    );
    assert!(before.contains("autostart_requested=false autostart_activation=unavailable"));
    assert!(
        Command::new(exe)
            .arg("set-autostart")
            .arg(dir.path())
            .arg("on")
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("set-autostart")
            .arg(dir.path())
            .arg("invalid")
            .status()?
            .success()
    );
    let after = Command::new(exe).arg("policy").arg(dir.path()).output()?;
    assert!(after.status.success());
    assert!(
        String::from_utf8_lossy(&after.stdout)
            .contains("autostart_requested=true autostart_activation=unavailable")
    );
    assert!(
        !Command::new(exe)
            .arg("backup")
            .arg(dir.path())
            .arg(dir.path().join("snapshot.sqlite3"))
            .status()?
            .success()
    );
    assert!(!dir.path().join("snapshot.sqlite3").exists());
    Ok(())
}

#[test]
fn fixed_check_job_runs_across_cli_invocations() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    assert!(
        Command::new(exe)
            .arg("init")
            .arg(dir.path())
            .status()?
            .success()
    );
    let job = |command: &str, id: &str| {
        Command::new(exe)
            .arg(command)
            .arg(dir.path())
            .arg(id)
            .output()
    };
    assert!(job("queue-check-job", "first")?.status.success());
    assert!(!job("queue-check-job", "first")?.status.success());
    assert!(job("run-check-job", "first")?.status.success());
    let result = job("check-job-status", "first")?;
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("state=passed"));
    assert!(!job("run-check-job", "first")?.status.success());
    let journal = job("lab-check-job-history", "first")?;
    assert!(journal.status.success());
    let journal = String::from_utf8_lossy(&journal.stdout);
    assert_eq!(journal.lines().count(), 3);
    assert!(journal.contains("seq=1 source=queued state=queued"));
    assert!(journal.contains("seq=2 source=transition state=running"));
    assert!(journal.contains("seq=3 source=transition state=passed"));
    assert!(!job("lab-check-job-history", "missing")?.status.success());
    assert!(job("queue-check-job", "second")?.status.success());
    assert!(job("cancel-check-job", "second")?.status.success());
    assert!(!job("run-check-job", "second")?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_history_roundtrip_and_confirmation() -> io::Result<()> {
    use std::{fs, io::Write, os::unix::fs::PermissionsExt, process::Stdio};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(!call("lab-create-chat", &["chat"])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    assert!(call("lab-create-chat", &["chat"])?.status.success());
    let mut child = Command::new(exe)
        .arg("lab-append-message")
        .arg(dir.path())
        .args(["chat", "m1", "user"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("missing stdin"))?;
    stdin.write_all(b"fixture\x1b[31m")?;
    drop(stdin);
    assert!(child.wait_with_output()?.status.success());
    let read = call("lab-read-messages", &["chat", "0"])?;
    assert!(read.status.success());
    let text = String::from_utf8_lossy(&read.stdout);
    assert!(text.contains("body=fixture\\u{1b}[31m"));
    assert!(!text.contains('\x1b'));
    assert!(!call("lab-delete-chat", &["chat"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-read-messages", &["chat", "0"])?.stdout.is_empty());
    assert!(!call("lab-create-chat", &["chat"])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_session_reference_lifecycle() -> io::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    assert!(call("lab-create-chat", &["chat"])?.status.success());
    assert!(
        call("lab-create-session", &["s1", "chat"])?
            .status
            .success()
    );
    assert!(
        !call("lab-create-session", &["s1", "chat"])?
            .status
            .success()
    );
    let listed = call("lab-list-sessions", &[])?;
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("closed_ms=none logical_only=true"));
    assert!(
        !call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-close-session", &["s1"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(
        !call("lab-create-session", &["s2", "chat"])?
            .status
            .success()
    );
    assert!(call("check", &[])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_project_catalog_lifecycle() -> io::Result<()> {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = tempfile::tempdir()?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    let call = |cmd: &str, args: &[&str]| {
        Command::new(exe)
            .arg(cmd)
            .arg(dir.path())
            .args(args)
            .output()
    };
    assert!(call("init", &[])?.status.success());
    assert!(call("bind-local-owner", &["alice"])?.status.success());
    assert!(call("lab-create-workspace", &["w"])?.status.success());
    assert!(call("lab-create-project", &["p", "w"])?.status.success());
    assert!(call("lab-create-chat", &["chat"])?.status.success());
    assert!(call("lab-bind-project", &["chat", "p"])?.status.success());
    assert!(call("lab-create-session", &["s", "chat"])?.status.success());
    let result = call("lab-session-project", &["s"])?;
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("workspace=w project=p"));
    assert!(
        !call("lab-retire-project", &["p", "--confirm"])?
            .status
            .success()
    );
    assert!(call("lab-close-session", &["s"])?.status.success());
    assert!(
        call("lab-delete-chat", &["chat", "--confirm"])?
            .status
            .success()
    );
    assert!(!call("lab-retire-project", &["p"])?.status.success());
    assert!(
        call("lab-retire-project", &["p", "--confirm"])?
            .status
            .success()
    );
    assert!(
        call("lab-retire-workspace", &["w", "--confirm"])?
            .status
            .success()
    );
    let listed = call("lab-list-projects", &["w"])?;
    assert!(listed.status.success());
    assert!(String::from_utf8_lossy(&listed.stdout).contains("project=p workspace=w retired=true"));
    assert!(call("check", &[])?.status.success());
    Ok(())
}

#[cfg(target_os = "linux")]
#[test]
fn offline_restore_audit_rejects_stale_and_does_not_authorize()
-> Result<(), Box<dyn std::error::Error>> {
    use std::{fs, os::unix::fs::PermissionsExt, process::Command};
    let authority = tempfile::tempdir()?;
    let candidate = tempfile::tempdir()?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    for dir in [&authority, &candidate] {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        assert!(
            Command::new(exe)
                .arg("init")
                .arg(dir.path())
                .status()?
                .success()
        );
        assert!(
            Command::new(exe)
                .arg("bind-local-owner")
                .arg(dir.path())
                .arg("alice")
                .status()?
                .success()
        );
        assert!(
            Command::new(exe)
                .arg("lab-create-chat")
                .arg(dir.path())
                .arg("chat")
                .status()?
                .success()
        );
    }
    let audit = || {
        Command::new(exe)
            .arg("lab-audit-restore")
            .arg(authority.path())
            .arg(candidate.path())
            .output()
    };
    let clean = audit()?;
    assert!(clean.status.success());
    assert!(
        String::from_utf8(clean.stdout)?.contains("metadata_clear=true restore_authorized=false")
    );
    assert!(
        Command::new(exe)
            .arg("lab-delete-chat")
            .arg(authority.path())
            .args(["chat", "--confirm"])
            .status()?
            .success()
    );
    let stale = audit()?;
    assert!(!stale.status.success());
    assert!(String::from_utf8(stale.stdout)?.contains("missing_terminal=1"));
    assert!(
        !Command::new(exe)
            .arg("lab-audit-restore")
            .arg(authority.path())
            .arg(authority.path())
            .output()?
            .status
            .success()
    );
    Ok(())
}

#[test]
fn explicit_cancel_reason_is_readable_without_mutation() -> io::Result<()> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
    for command in ["init", "queue-check-job", "cancel-check-job"] {
        let mut child = Command::new(exe);
        child.arg(command).arg(dir.path());
        if command != "init" {
            child.arg("cancelled");
        }
        assert!(child.output()?.status.success());
    }
    let result = Command::new(exe)
        .arg("lab-check-cancel-reason")
        .arg(dir.path())
        .arg("cancelled")
        .output()?;
    assert!(result.status.success());
    assert_eq!(
        String::from_utf8_lossy(&result.stdout).trim(),
        "job=cancelled cancel_reason=operator"
    );
    Ok(())
}
