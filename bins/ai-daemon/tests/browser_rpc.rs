#![cfg(all(target_os = "linux", feature = "browser-session-lab"))]
use ai_context_engine::{Binding, Budget};
use ai_daemon::browser_rpc::BrowserRpc;
use ai_domain::{ConversationId, OwnerId, ProjectId, SessionId, WorkspaceId};
use ai_ipc::{
    browser::{self, Code, Operation, Reply, Request},
    linux,
};
use ai_persistence::Instance;
use std::{fs, os::unix::fs::PermissionsExt};

async fn exchange(
    db: &Instance,
    rpc: &mut BrowserRpc,
    listener: &linux::Listener,
    dir: &std::path::Path,
    request: Request,
    now: u64,
) -> Result<Reply, Box<dyn std::error::Error>> {
    let server = async {
        let peer = listener.accept().await?;
        linux::browser_session(peer, |uid, request| rpc.dispatch(db, uid, request, now)).await
    };
    let (served, received) = tokio::join!(server, linux::browser_request(dir, request));
    served?;
    Ok(received?)
}
#[tokio::test]
async fn authenticated_browser_socket_revision_replay_and_detach()
-> Result<(), Box<dyn std::error::Error>> {
    let dir = tempfile::tempdir_in("/tmp")?;
    fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    let uid = linux::local_uid()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let session = SessionId::parse("session")?;
    let owner = OwnerId::parse("owner")?;
    let workspace = WorkspaceId::parse("workspace")?;
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    db.bind_local_owner(uid, &owner).await?;
    db.create_workspace(uid, &workspace).await?;
    db.create_project(uid, &project, &workspace).await?;
    db.create_conversation(uid, &chat, 100).await?;
    db.bind_conversation_project(uid, &chat, &project).await?;
    db.create_session(uid, &session, &chat, 101).await?;
    let listener = linux::Listener::bind_browser(dir.path())?;
    let mut rpc = BrowserRpc::new(
        Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        Budget {
            window: 4096,
            output_reserve: 512,
            margin: 128,
        },
    );
    let attach = Request {
        version: browser::VERSION,
        sequence: 1,
        operation: Operation::Attach as i32,
        session: "session".into(),
        ..Default::default()
    };
    let attached = exchange(&db, &mut rpc, &listener, dir.path(), attach, 1).await?;
    assert_eq!(attached.code, Code::Ok as i32);
    let req = |seq, revision, op: Operation| Request {
        version: browser::VERSION,
        sequence: seq,
        revision,
        operation: op as i32,
        handle: attached.handle,
        ..Default::default()
    };
    let opened = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(2, 0, Operation::OpenTab),
        2,
    )
    .await?;
    assert_eq!((opened.code, opened.revision), (Code::Ok as i32, 1));
    let replay = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(2, 1, Operation::OpenTab),
        3,
    )
    .await?;
    assert_eq!(replay.code, Code::Unavailable as i32);
    let stale = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(3, 0, Operation::OpenTab),
        4,
    )
    .await?;
    assert_eq!(stale.code, Code::Unavailable as i32);
    let tabs = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(4, 0, Operation::Tabs),
        5,
    )
    .await?;
    assert_eq!((tabs.code, tabs.revision), (Code::Ok as i32, 1));
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&tabs.data)?["tabs"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );
    let closed = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(5, 1, Operation::Close),
        6,
    )
    .await?;
    assert_eq!(closed.code, Code::Ok as i32);
    let rejected = exchange(
        &db,
        &mut rpc,
        &listener,
        dir.path(),
        req(6, 1, Operation::Tabs),
        7,
    )
    .await?;
    assert_eq!(rejected.code, Code::Unavailable as i32);
    drop(listener);
    assert!(!dir.path().join(linux::BROWSER_SOCKET_NAME).exists());
    db.close().await;
    Ok(())
}
