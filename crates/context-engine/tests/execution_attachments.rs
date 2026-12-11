#![cfg(feature = "execution-attachments-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::{
    Activity, Binding, Budget, Confidentiality, Ledger, Scope, attachment_context as c,
    attachment_journal as j, attachment_lifecycle as life, diff_context as d,
    execution_attachments as e,
    retrieval::{Label, content_hash},
};
use ai_domain::{ConversationId, EvidenceId, OwnerId, WorkspaceId};
use ai_terminal::{ExecResult, Outcome};
use ai_tool_broker::{Action, Request};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse("chat").unwrap(),
    }
}
fn request(s: &Scope) -> Request {
    Request {
        scope: ai_tool_broker::Scope {
            owner: s.owner.clone(),
            workspace: s.workspace.clone(),
            project: s.project.clone(),
            conversation: Some(s.conversation.clone()),
        },
        action: Action::Execute,
        fingerprint: [4; 32],
    }
}
fn result() -> ExecResult {
    ExecResult {
        spawned: true,
        outcome: Outcome::Exited,
        exit_code: Some(0),
        success: true,
        stdout: b"hello".to_vec(),
        stderr: b"warning".to_vec(),
        elapsed_ms: 1,
        direct_child_reaped: true,
    }
}
fn ev() -> EvidenceId {
    EvidenceId::parse("review").unwrap()
}
fn label(s: &str) -> Label {
    Label::parse(s).unwrap()
}
#[test]
fn terminal_result_preserves_stream_and_partial_state() {
    let s = scope();
    let req = request(&s);
    let mut r = result();
    let a = e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).unwrap();
    let b = e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stderr, true).unwrap();
    assert_ne!(a.source(), b.source());
    assert_eq!(a.prepare(0..5, 5, ev(), true).unwrap().text(), "hello");
    assert_eq!(b.prepare(0..7, 7, ev(), true).unwrap().text(), "warning");
    assert_eq!(
        a.prepare(0..5, 5, ev(), false).err(),
        Some(e::Error::Prepare(c::Error::Denied))
    );
    r.outcome = Outcome::OutputLimit;
    r.success = false;
    let a = e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).unwrap();
    assert!(a.truncated());
    assert_eq!(a.completion(), c::Completion::OutputLimit);
}
#[test]
fn invalid_terminal_result_and_wrong_scope_denied() {
    let s = scope();
    let mut req = request(&s);
    let mut r = result();
    req.scope.conversation = None;
    assert_eq!(
        e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).err(),
        Some(e::Error::Denied)
    );
    let req = request(&s);
    r.stdout = vec![0xff];
    assert_eq!(
        e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).err(),
        Some(e::Error::Invalid)
    );
    r.stdout = b"hello".to_vec();
    r.spawned = false;
    assert_eq!(
        e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).err(),
        Some(e::Error::Invalid)
    );
    r.spawned = true;
    r.direct_child_reaped = false;
    assert_eq!(
        e::Terminal::from_result(&s, 1, [1; 32], &req, &r, c::Stream::Stdout, true).err(),
        Some(e::Error::Invalid)
    );
}
const RAW: &str = "@@ -1 +1 @@\n-old\n+new\n";
const CHANGES: &[u8] = b"M\0a.rs\0";
fn identity(raw: &str) -> d::Identity {
    d::Identity {
        repository: [1; 32],
        base_snapshot: [2; 32],
        target_snapshot: [3; 32],
        comparison: d::Comparison::Working,
        old_path: Some(label("a.rs")),
        new_path: Some(label("a.rs")),
        capture: content_hash(raw.as_bytes()),
    }
}
fn hunk(raw: &str) -> d::Hunk {
    d::Hunk {
        bytes: 0..raw.len(),
        old_start: 1,
        old_count: 1,
        new_start: 1,
        new_count: 1,
    }
}
#[test]
fn git_capture_binds_name_status_and_exact_hunk_counts() {
    let s = scope();
    let id = identity(RAW);
    let g = e::Git::from_capture(&s, 1, &id, CHANGES, RAW, vec![hunk(RAW)], true).unwrap();
    let p = g.prepare(&[0], 64, 1, ev(), true).unwrap();
    assert_eq!(p[0].text(), RAW);
    assert_eq!(p[0].origin(), c::Origin::GitDiff);
    assert_eq!(p[0].item().confidentiality, Confidentiality::LocalOnly);
    assert_eq!(
        e::Git::from_capture(&s, 1, &id, b"M\0b.rs\0", RAW, vec![hunk(RAW)], true).err(),
        Some(e::Error::Stale)
    );
    assert_eq!(
        e::Git::from_capture(
            &s,
            1,
            &id,
            CHANGES,
            RAW,
            vec![d::Hunk {
                old_count: 2,
                ..hunk(RAW)
            }],
            true
        )
        .err(),
        Some(e::Error::Invalid)
    );
    let raw = "@@ -1 +1 @@\n-old\n";
    assert_eq!(
        e::Git::from_capture(&s, 1, &identity(raw), CHANGES, raw, vec![hunk(raw)], true).err(),
        Some(e::Error::Invalid)
    );
}
#[tokio::test]
async fn reviewed_git_context_obeys_durable_revocation() {
    let s = scope();
    let temp = tempfile::tempdir().unwrap();
    let conn = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(temp.path().join("j.sqlite"))
            .create_if_missing(true),
    )
    .await
    .unwrap();
    let mut log = j::Journal::create(conn, s.clone(), 8).await.unwrap();
    let g =
        e::Git::from_capture(&s, 1, &identity(RAW), CHANGES, RAW, vec![hunk(RAW)], true).unwrap();
    let mut reg = life::Registry::new(s.clone(), 8).unwrap();
    reg.register(&s, 0, g.source().clone(), true).unwrap();
    let mut l = Ledger::new(
        s.clone(),
        Binding {
            model: [1; 32],
            tokenizer: [2; 32],
            template_and_tools: [3; 32],
        },
        Budget {
            window: 1024,
            output_reserve: 128,
            margin: 32,
        },
        vec![],
    )
    .unwrap();
    let before = l.current().fingerprint();
    let parts = || g.prepare(&[0], 64, 1, ev(), true).unwrap();
    assert_eq!(
        e::attach_reviewed(
            &s,
            1,
            parts(),
            false,
            &reg,
            &mut log,
            0,
            &mut l,
            before,
            Activity::Idle,
            |_| true,
            || true
        )
        .await
        .err(),
        Some(e::Error::Denied)
    );
    let attached = e::attach_reviewed(
        &s,
        1,
        parts(),
        true,
        &reg,
        &mut log,
        0,
        &mut l,
        before,
        Activity::Idle,
        |_| true,
        || true,
    )
    .await
    .unwrap();
    assert_eq!(attached.source(), g.source());
    let now = l.current().fingerprint();
    let (rev, _) = log.revoke(&s, 0, g.source(), true).await.unwrap();
    assert_eq!(
        e::attach_reviewed(
            &s,
            1,
            parts(),
            true,
            &reg,
            &mut log,
            rev,
            &mut l,
            now,
            Activity::Idle,
            |_| true,
            || true
        )
        .await
        .err(),
        Some(e::Error::Journal(j::Error::Denied))
    );
    assert_eq!(l.current().fingerprint(), now);
}
