#![cfg(target_os = "linux")]
use ai_ipc::{
    control::{
        self, ClientHello, ControlError, Operation, Reply, Request, ResultCode, ServerHello,
    },
    linux,
};
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
};
use tokio::{io::AsyncWriteExt, net::UnixStream};

fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir_in("/tmp")?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    Ok(dir)
}
fn pong(op: Operation) -> Reply {
    Reply {
        operation: op as i32,
        code: ResultCode::Ok as i32,
        schema_version: 0,
        wal_enabled: false,
        owner_runs: 0,
        owner_interrupted: 0,
        replay: None,
    }
}

#[tokio::test]
async fn authenticated_ping_and_cleanup() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let listener = linux::Listener::bind(dir.path())?;
    let server =
        async { linux::session(listener.accept().await?, |op, _| async move { pong(op) }).await };
    let (server_result, client_result) =
        tokio::join!(server, linux::request(dir.path(), Operation::Ping));
    server_result?;
    assert_eq!(client_result?.code, ResultCode::Ok as i32);
    drop(listener);
    assert!(!dir.path().join(linux::SOCKET_NAME).exists());
    Ok(())
}

#[tokio::test]
async fn occupied_path_and_nonprivate_directory_fail_closed() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let path = dir.path().join(linux::SOCKET_NAME);
    fs::write(&path, b"preserve")?;
    assert!(linux::Listener::bind(dir.path()).is_err());
    assert_eq!(fs::read(&path)?, b"preserve");
    fs::remove_file(path)?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755))?;
    assert!(linux::Listener::bind(dir.path()).is_err());
    Ok(())
}

async fn rejected_request(dir: &Path) -> Result<(), ControlError> {
    let mut socket = UnixStream::connect(dir.join(linux::SOCKET_NAME)).await?;
    control::send(
        &mut socket,
        &ClientHello {
            major: 1,
            minor: 0,
            capabilities: vec![1],
        },
    )
    .await?;
    let _: ServerHello = control::receive(&mut socket).await?;
    control::send(
        &mut socket,
        &Request {
            operation: 2,
            ..Default::default()
        },
    )
    .await?;
    Ok(())
}

#[tokio::test]
async fn unnegotiated_operation_never_dispatches() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let listener = linux::Listener::bind(dir.path())?;
    let calls = AtomicUsize::new(0);
    let server = async {
        let calls = &calls;
        linux::session(listener.accept().await?, |op, _| async move {
            calls.fetch_add(1, Ordering::SeqCst);
            pong(op)
        })
        .await
    };
    let (result, sent) = tokio::join!(server, rejected_request(dir.path()));
    sent?;
    assert!(matches!(result, Err(ControlError::Unsupported)));
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn truncated_frame_never_dispatches() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let listener = linux::Listener::bind(dir.path())?;
    let calls = AtomicUsize::new(0);
    let server = async {
        let calls = &calls;
        linux::session(listener.accept().await?, |op, _| async move {
            calls.fetch_add(1, Ordering::SeqCst);
            pong(op)
        })
        .await
    };
    let client = async {
        let mut socket = UnixStream::connect(dir.path().join(linux::SOCKET_NAME)).await?;
        socket.write_all(&[0, 0, 0, 5, 8]).await?;
        socket.shutdown().await
    };
    let (result, sent) = tokio::join!(server, client);
    sent?;
    assert!(result.is_err());
    assert_eq!(calls.load(Ordering::SeqCst), 0);
    Ok(())
}

#[tokio::test]
async fn rejects_intermediate_symlink_and_parent_component() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let real = dir.path().join("real");
    fs::create_dir(&real)?;
    fs::set_permissions(&real, fs::Permissions::from_mode(0o700))?;
    let child = real.join("child");
    fs::create_dir(&child)?;
    fs::set_permissions(&child, fs::Permissions::from_mode(0o700))?;
    let link = dir.path().join("link");
    std::os::unix::fs::symlink(&real, &link)?;
    assert!(linux::checked_directory(&link.join("child")).is_err());
    assert!(linux::checked_directory(&child.join("..")).is_err());
    assert!(linux::checked_directory(&child).is_ok());
    Ok(())
}

#[tokio::test]
async fn explicit_recovery_removes_only_refused_private_socket() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let path = dir.path().join(linux::SOCKET_NAME);
    assert!(!linux::remove_abandoned_socket(dir.path()).await?);
    let socket = tokio::net::UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
    assert!(linux::remove_abandoned_socket(dir.path()).await.is_err());
    assert!(path.exists());
    drop(socket); // Raw listener leaves the filesystem socket behind.
    assert!(linux::remove_abandoned_socket(dir.path()).await?);
    assert!(!path.exists());
    let _listener = linux::Listener::bind(dir.path())?;
    Ok(())
}

#[tokio::test]
async fn recovery_rejects_regular_file_symlink_and_insecure_socket() -> Result<(), ControlError> {
    let dir = private_dir()?;
    let path = dir.path().join(linux::SOCKET_NAME);
    fs::write(&path, b"preserve")?;
    assert!(linux::remove_abandoned_socket(dir.path()).await.is_err());
    assert_eq!(fs::read(&path)?, b"preserve");
    fs::remove_file(&path)?;
    let target = dir.path().join("target");
    fs::write(&target, b"preserve")?;
    std::os::unix::fs::symlink(&target, &path)?;
    assert!(linux::remove_abandoned_socket(dir.path()).await.is_err());
    assert!(fs::symlink_metadata(&path)?.file_type().is_symlink());
    fs::remove_file(&path)?;
    let socket = tokio::net::UnixListener::bind(&path)?;
    fs::set_permissions(&path, fs::Permissions::from_mode(0o666))?;
    drop(socket);
    assert!(linux::remove_abandoned_socket(dir.path()).await.is_err());
    assert!(path.exists());
    Ok(())
}
