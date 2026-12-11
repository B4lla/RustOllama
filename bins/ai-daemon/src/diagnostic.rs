//! Explicit Linux diagnostic process. No job execution or event contents; explicitly granted replay metadata only.
use super::operational_log::{Event, OperationalLog};
use super::stop_signals::StopSignals;
use ai_domain::lifecycle::{AdmissionGate, Decision, IDLE_GRACE, LeaseKind, Schedule};
use ai_ipc::{
    control::{ControlError, Operation, ReplayEvent, ReplayMetadata, Reply, Request, ResultCode},
    linux,
};
use ai_persistence::Instance;
use std::{
    error::Error,
    path::Path,
    time::{Duration, Instant},
};

// D18's idle target applies here only to the diagnostic listener. Product
// leases/scheduled jobs are not exposed and must not use this idle policy yet.
const IDLE: Duration = IDLE_GRACE;

async fn dispatch(db: &Instance, uid: u32, op: Operation, request: Request) -> Reply {
    let mut reply = Reply {
        operation: op as i32,
        code: ResultCode::Unavailable as i32,
        schema_version: 0,
        wal_enabled: false,
        owner_runs: 0,
        owner_interrupted: 0,
        replay: None,
    };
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
        Operation::ReplayNext => {
            if let (Ok(run), Ok(client)) = (
                ai_domain::RunId::parse(&request.run_id),
                ai_domain::ClientId::parse(&request.client_id),
            ) {
                if let Ok(Some(metadata)) = db.replay_next_local(uid, &run, &client).await {
                    reply.code = ResultCode::Ok as i32;
                    reply.replay = Some(ReplayMetadata {
                        acknowledged: metadata.acknowledged,
                        next: metadata.next.map(|event| ReplayEvent {
                            sequence: event.sequence,
                            timestamp_ms: event.timestamp_ms,
                            state: event.state,
                        }),
                    });
                }
            }
        }
        Operation::Unspecified => {}
    }
    reply
}

async fn listen(
    db: &Instance,
    listener: &linux::Listener,
    idle: Duration,
    log: &mut OperationalLog,
) -> Result<(), ControlError> {
    let mut last_rejection: Option<Instant> = None;
    let epoch = tokio::time::Instant::now();
    let mut gate = AdmissionGate::new(idle);
    gate.set_schedule(epoch.elapsed(), Schedule::Empty)
        .map_err(|_| ControlError::Unavailable)?;
    // Diagnostic listener has no admission of product jobs, chats or terminals.
    // Count only an admitted connection; do not claim inventory of other modes.
    loop {
        let now = epoch.elapsed();
        let decision = gate.evaluate(now).map_err(|_| ControlError::Unavailable)?;
        let wake = match decision {
            Decision::ShutdownEligible => return Ok(()),
            Decision::WakeAt(at) => at,
            _ => return Err(ControlError::Unavailable),
        };
        let deadline = epoch.checked_add(wake).ok_or(ControlError::Unavailable)?;
        match tokio::time::timeout_at(deadline, listener.accept()).await {
            // The timer is a wakeup, not an authorization to stop. Recheck
            // and seal admission in the serialized gate before exiting.
            Err(_) => continue,
            Ok(Err(ControlError::Identity)) => {
                // Rejected peers never renew the idle grace.
                record_rejection(log, &mut last_rejection, Event::PeerRejected);
                continue;
            }
            Ok(Err(error)) => return Err(error),
            Ok(Ok(peer)) => {
                let lease = gate
                    .admit(epoch.elapsed(), LeaseKind::Client)
                    .map_err(|_| ControlError::Unavailable)?;
                let uid = peer.uid();
                // No unbounded tasks or queues. Malformed/slow clients have no
                // effects; after the deadline the connection is dropped.
                if linux::session(peer, |op, request| dispatch(db, uid, op, request))
                    .await
                    .is_err()
                {
                    record_rejection(log, &mut last_rejection, Event::SessionRejected);
                }
                gate.release(epoch.elapsed(), &lease)
                    .map_err(|_| ControlError::Unavailable)?;
            }
        }
    }
}

fn record_rejection(log: &mut OperationalLog, last: &mut Option<Instant>, event: Event) {
    let now = Instant::now();
    if last.is_none_or(|previous| now.duration_since(previous) >= Duration::from_secs(60)) {
        *last = Some(now);
        log.record(event);
    }
}

pub async fn serve(dir: &Path) -> Result<(), Box<dyn Error>> {
    let mut signals = StopSignals::register()?;
    let dir = linux::checked_directory(dir)?;
    let mut startup = super::maintenance_clock::StartupRecovery::begin();
    let mut db = Instance::open(&dir).await?;
    let mut log = OperationalLog::new(&dir);
    log.record(Event::Starting);
    let result: Result<(), Box<dyn Error>> = async {
        // Observe an already queued stop before publishing the endpoint.
        if signals.stop_pending().await {
            log.record(Event::Stopped);
            return Ok(());
        }
        let listener = linux::Listener::bind(&dir)?;
        let report = startup.recover(&mut db).await?;
        // Do not cancel a recovery transaction midway; finish it and then
        // observe stop before admitting a client.
        if signals.stop_pending().await {
            log.record(Event::Stopped);
            return Ok(());
        }
        startup.admit(&db).await?;
        if signals.stop_pending().await {
            log.record(Event::Stopped);
            return Ok(());
        }
        println!(
            "ready (Linux diagnostic IPC only); recovered={} unknown_maintenance_jobs={}",
            report.interrupted, report.unknown_maintenance_jobs
        );
        log.record(Event::Ready);
        let stop = tokio::select! {
            biased;
            _ = signals.wait() => Event::Stopped,
            result = listen(&db, &listener, IDLE, &mut log) => { result?; Event::Idle },
        };
        log.record(stop);
        Ok(())
    }
    .await;
    if result.is_err() {
        log.record(Event::Failed);
    }
    db.close().await;
    result?;
    println!("stopped");
    Ok(())
}

pub async fn client(dir: &Path, op: Operation) -> Result<(), Box<dyn Error>> {
    let reply = linux::request(dir, op).await?;
    if reply.code != ResultCode::Ok as i32 {
        return Err(ControlError::Unavailable.into());
    }
    match op {
        Operation::Ping => println!("pong (same-UID diagnostic IPC)"),
        Operation::Status => println!(
            "schema={} wal={} diagnostic_only=true",
            reply.schema_version, reply.wal_enabled
        ),
        Operation::OwnerSummary => println!(
            "owner_runs={} owner_interrupted={} read_only=true",
            reply.owner_runs, reply.owner_interrupted
        ),
        Operation::ReplayNext | Operation::Unspecified => {
            return Err(ControlError::Unsupported.into());
        }
    }
    Ok(())
}

pub async fn replay(
    dir: &Path,
    run: &ai_domain::RunId,
    client: &ai_domain::ClientId,
) -> Result<(), Box<dyn Error>> {
    let reply = linux::request_message(
        dir,
        Request {
            operation: Operation::ReplayNext as i32,
            run_id: run.as_str().to_owned(),
            client_id: client.as_str().to_owned(),
        },
    )
    .await?;
    if reply.code != ResultCode::Ok as i32 {
        return Err(ControlError::Unavailable.into());
    }
    let metadata = reply.replay.ok_or(ControlError::Invalid)?;
    println!("acknowledged={}", metadata.acknowledged);
    match metadata.next {
        Some(event) => println!(
            "sequence={} timestamp_ms={} state={}",
            event.sequence, event.timestamp_ms, event.state
        ),
        None => println!("no pending event"),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::PermissionsExt};

    #[tokio::test]
    async fn repeated_rejections_share_one_rate_limit() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let mut log = OperationalLog::new(dir.path());
        let mut last = None;
        record_rejection(&mut log, &mut last, Event::PeerRejected);
        record_rejection(&mut log, &mut last, Event::SessionRejected);
        let path = dir.path().join("operational-v1.log");
        assert_eq!(fs::read_to_string(&path)?.lines().count(), 1);
        last = Instant::now().checked_sub(Duration::from_secs(60));
        record_rejection(&mut log, &mut last, Event::SessionRejected);
        assert_eq!(fs::read_to_string(&path)?.lines().count(), 2);
        Ok(())
    }

    #[tokio::test]
    async fn idle_listener_returns_and_cleans_up() -> Result<(), Box<dyn Error>> {
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let db = Instance::initialize(dir.path()).await?;
        let listener = linux::Listener::bind(dir.path())?;
        let mut log = OperationalLog::new(dir.path());
        tokio::time::timeout(
            Duration::from_secs(2),
            listen(&db, &listener, Duration::from_millis(20), &mut log),
        )
        .await??;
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
        assert_eq!(
            dispatch(&db, uid, Operation::OwnerSummary, Request::default())
                .await
                .code,
            ResultCode::Unavailable as i32
        );
        db.bind_local_owner(uid, &ai_domain::OwnerId::parse("local-owner")?)
            .await?;
        assert_eq!(
            dispatch(&db, other_uid, Operation::OwnerSummary, Request::default())
                .await
                .code,
            ResultCode::Unavailable as i32
        );
        let reply = dispatch(&db, uid, Operation::OwnerSummary, Request::default()).await;
        assert_eq!(reply.code, ResultCode::Ok as i32);
        assert_eq!(reply.owner_runs, 0);
        db.close().await;
        Ok(())
    }

    #[tokio::test]
    async fn replay_through_authenticated_listener_requires_explicit_grant()
    -> Result<(), Box<dyn Error>> {
        use ai_domain::{
            ClientId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
            Version,
        };
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let db = Instance::initialize(dir.path()).await?;
        let uid = linux::local_uid()?;
        let owner = OwnerId::parse("local-owner")?;
        let run = RunId::parse("run")?;
        let client = ClientId::parse("ui")?;
        db.bind_local_owner(uid, &owner).await?;
        db.append_event(&RunEvent::new(RunEventInput {
            run: run.clone(),
            owner,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 100,
            timestamp_ms: 101,
            origin: Origin::Local,
            state: RunState::Queued,
        })?)
        .await?;
        let listener = linux::Listener::bind(dir.path())?;
        let request = Request {
            operation: Operation::ReplayNext as i32,
            run_id: "run".into(),
            client_id: "ui".into(),
        };
        for granted in [false, true] {
            if granted {
                db.grant_replay(uid, &run, &client).await?;
            }
            let server = async {
                let peer = listener.accept().await?;
                let peer_uid = peer.uid();
                linux::session(peer, |op, request| dispatch(&db, peer_uid, op, request)).await
            };
            let (served, result) =
                tokio::join!(server, linux::request_message(dir.path(), request.clone()));
            served?;
            let reply = result?;
            if granted {
                assert_eq!(reply.code, ResultCode::Ok as i32);
                assert_eq!(
                    reply.replay.and_then(|m| m.next).map(|e| e.sequence),
                    Some(1)
                );
            } else {
                assert_eq!(reply.code, ResultCode::Unavailable as i32);
                assert!(reply.replay.is_none());
            }
        }
        drop(listener);
        db.close().await;
        Ok(())
    }
}
