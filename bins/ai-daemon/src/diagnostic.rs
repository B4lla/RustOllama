//! Explicit Linux diagnostic process. No job execution or event payloads.
use ai_ipc::{control::{ControlError, Operation, Reply, ResultCode}, linux};
use ai_persistence::Instance;
use std::{error::Error, path::Path, time::Duration};

// D18's idle target applies here only to the diagnostic listener. Product
// leases/scheduled jobs are not exposed and must not use this idle policy yet.
const IDLE: Duration = Duration::from_secs(60);

async fn dispatch(db: &Instance, uid: u32, op: Operation) -> Reply {
    let mut reply = Reply { operation: op as i32, code: ResultCode::Unavailable as i32,
        schema_version: 0, wal_enabled: false, owner_runs: 0, owner_interrupted: 0 };
    match op {
        Operation::Ping => reply.code = ResultCode::Ok as i32,
        Operation::Status => {
            if let Ok(status) = db.status().await {
                if let Ok(schema) = u32::try_from(status.schema_version) {
                    if schema > 0 {
                        reply.code = ResultCode::Ok as i32;
                        reply.schema_version = schema;
                        reply.wal_enabled = status.wal_enabled;
                    }
                }
            }
        }
        Operation::OwnerSummary => {
            if let Ok(Some(summary)) = db.local_owner_summary(uid).await {
                reply.code = ResultCode::Ok as i32;
                reply.owner_runs = summary.runs;
                reply.owner_interrupted = summary.interrupted;
            }
        }
        Operation::Unspecified => {}
    }
    reply
}

async fn listen(db: &Instance, listener: &linux::Listener, idle: Duration) -> Result<(), ControlError> {
    loop {
        match tokio::time::timeout(idle, listener.accept()).await {
            Err(_) => return Ok(()), // no connection for 60 s
            Ok(Err(ControlError::Identity)) => continue,
            Ok(Err(error)) => return Err(error),
            Ok(Ok(peer)) => {
                // No unbounded tasks or queues. Malformed/slow clients have no
                // effects; after the deadline the connection is dropped.
                let uid = peer.uid();
                let _ = linux::session(peer, |op| dispatch(db, uid, op)).await;
            }
        }
    }
}

pub async fn serve(dir: &Path) -> Result<(), Box<dyn Error>> {
    let dir = linux::checked_directory(dir)?;
    let db = Instance::open(&dir).await?;
    let result: Result<(), Box<dyn Error>> = async {
        let listener = linux::Listener::bind(&dir)?;
        let report = db.recover_interrupted(super::now_ms()?).await?;
        println!("ready (Linux diagnostic IPC only); recovered={}", report.interrupted);
        tokio::select! {
            result = listen(&db, &listener, IDLE) => result?,
            signal = tokio::signal::ctrl_c() => signal?,
        }
        Ok(())
    }.await;
    db.close().await;
    result?;
    println!("stopped");
    Ok(())
}

pub async fn client(dir: &Path, op: Operation) -> Result<(), Box<dyn Error>> {
    let reply = linux::request(dir, op).await?;
    if reply.code != ResultCode::Ok as i32 { return Err(ControlError::Unavailable.into()); }
    match op {
        Operation::Ping => println!("pong (same-UID diagnostic IPC)"),
        Operation::Status => println!("schema={} wal={} diagnostic_only=true", reply.schema_version, reply.wal_enabled),
        Operation::OwnerSummary => println!("owner_runs={} owner_interrupted={} read_only=true", reply.owner_runs, reply.owner_interrupted),
        Operation::Unspecified => return Err(ControlError::Unsupported.into()),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    async fn idle_listener_returns_and_cleans_up() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let db = Instance::initialize(dir.path()).await?;
        let listener = linux::Listener::bind(dir.path())?;
        tokio::time::timeout(Duration::from_secs(2), listen(&db, &listener, Duration::from_millis(20))).await??;
        drop(listener);
        assert!(!dir.path().join(linux::SOCKET_NAME).exists());
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn owner_summary_refuses_unbound_or_wrong_uid() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let db = Instance::initialize(dir.path()).await?;
        let uid = linux::local_uid()?;
        let other_uid = uid ^ 1;
        assert_eq!(dispatch(&db, uid, Operation::OwnerSummary).await.code, ResultCode::Unavailable as i32);
        db.bind_local_owner(uid, &ai_domain::OwnerId::parse("local-owner")?).await?;
        assert_eq!(dispatch(&db, other_uid, Operation::OwnerSummary).await.code, ResultCode::Unavailable as i32);
        let reply = dispatch(&db, uid, Operation::OwnerSummary).await;
        assert_eq!(reply.code, ResultCode::Ok as i32);
        assert_eq!(reply.owner_runs, 0);
        db.close().await;
        Ok(())
    }

}
