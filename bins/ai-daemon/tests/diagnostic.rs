#![cfg(target_os = "linux")]
use std::{
    fs, io,
    os::unix::fs::PermissionsExt,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

struct ChildGuard(Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn live_daemon_status_uses_socket_not_offline_lock() -> io::Result<()> {
    let dir = tempfile::tempdir_in("/tmp")?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let exe = env!("CARGO_BIN_EXE_ai-daemon");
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
            .arg("local-owner")
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("bind-local-owner")
            .arg(dir.path())
            .arg("other")
            .status()?
            .success()
    );
    let mut daemon = ChildGuard(
        Command::new(exe)
            .arg("serve-ipc")
            .arg(dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if dir.path().join(ai_ipc::linux::SOCKET_NAME).exists()
            && Command::new(exe)
                .arg("ipc-ping")
                .arg(dir.path())
                .output()?
                .status
                .success()
        {
            break;
        }
        if daemon.0.try_wait()?.is_some() || Instant::now() >= until {
            return Err(io::Error::other("diagnostic daemon did not start"));
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(
        Command::new(exe)
            .arg("ipc-ping")
            .arg(dir.path())
            .status()?
            .success()
    );
    let status = Command::new(exe)
        .arg("ipc-status")
        .arg(dir.path())
        .output()?;
    assert!(status.status.success());
    assert!(String::from_utf8_lossy(&status.stdout).contains(&format!(
        "schema={} wal=true diagnostic_only=true",
        ai_persistence::CURRENT_SCHEMA_VERSION
    )));
    let summary = Command::new(exe)
        .arg("ipc-owner-summary")
        .arg(dir.path())
        .output()?;
    assert!(summary.status.success());
    assert!(
        String::from_utf8_lossy(&summary.stdout)
            .contains("owner_runs=0 owner_interrupted=0 read_only=true")
    );
    assert!(
        !Command::new(exe)
            .arg("bind-local-owner")
            .arg(dir.path())
            .arg("local-owner")
            .status()?
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("status")
            .arg(dir.path())
            .output()?
            .status
            .success()
    );
    // A cooperative live daemon holds the lease: recovery must not probe or unlink.
    assert!(
        !Command::new(exe)
            .arg("lab-recover-ipc-socket")
            .arg(dir.path())
            .arg("--confirm")
            .status()?
            .success()
    );
    // Hard crash leaves the socket. Never automatically unlink it on restart.
    daemon.0.kill()?;
    daemon.0.wait()?;
    assert!(dir.path().join(ai_ipc::linux::SOCKET_NAME).exists());
    assert!(
        !Command::new(exe)
            .arg("serve-ipc")
            .arg(dir.path())
            .output()?
            .status
            .success()
    );
    assert!(
        !Command::new(exe)
            .arg("lab-recover-ipc-socket")
            .arg(dir.path())
            .status()?
            .success()
    );
    assert!(dir.path().join(ai_ipc::linux::SOCKET_NAME).exists());
    assert!(
        Command::new(exe)
            .arg("lab-recover-ipc-socket")
            .arg(dir.path())
            .arg("--confirm")
            .status()?
            .success()
    );
    assert!(!dir.path().join(ai_ipc::linux::SOCKET_NAME).exists());
    let mut restarted = ChildGuard(
        Command::new(exe)
            .arg("serve-ipc")
            .arg(dir.path())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    );
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if dir.path().join(ai_ipc::linux::SOCKET_NAME).exists()
            && Command::new(exe)
                .arg("ipc-ping")
                .arg(dir.path())
                .output()?
                .status
                .success()
        {
            break;
        }
        if restarted.0.try_wait()?.is_some() || Instant::now() >= until {
            return Err(io::Error::other("restart failed"));
        }
        thread::sleep(Duration::from_millis(25));
    }
    // SIGTERM is a normal shutdown, not a crash; the listener and lease go away.
    assert!(
        Command::new("kill")
            .arg("-TERM")
            .arg(restarted.0.id().to_string())
            .status()?
            .success()
    );
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = restarted.0.try_wait()? {
            assert!(status.success());
            break;
        }
        if Instant::now() >= until {
            return Err(io::Error::other("SIGTERM shutdown timed out"));
        }
        thread::sleep(Duration::from_millis(25));
    }
    assert!(!dir.path().join(ai_ipc::linux::SOCKET_NAME).exists());
    assert!(
        Command::new(exe)
            .arg("status")
            .arg(dir.path())
            .status()?
            .success()
    );
    Ok(())
}
