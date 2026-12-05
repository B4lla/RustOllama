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
    assert!(String::from_utf8_lossy(&out.stdout).contains("schema=2 wal=true runs=0 interrupted=0"));
    assert!(Command::new(exe).arg("check").arg(a.path()).output()?.status.success());
    assert!(!Command::new(exe).arg("check").arg(c.path()).output()?.status.success());
    let backup = b.path().join("snapshot.sqlite3");
    assert!(Command::new(exe).arg("lab-backup").arg(a.path()).arg(&backup).status()?.success());
    assert!(Command::new(exe).arg("lab-restore").arg(&backup).arg(c.path()).status()?.success());
    assert!(!Command::new(exe).arg("lab-restore").arg(&backup).arg(c.path()).output()?.status.success());
    assert!(!Command::new(exe).arg("invalid").output()?.status.success());
    Ok(())
}
