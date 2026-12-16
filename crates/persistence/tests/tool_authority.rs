use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
    SessionId, Version,
};
use ai_persistence::{
    DeclaredDecision, Instance, PolicyDecision, PreferenceScope, StoreError, ToolAction,
    ToolDecision, ToolIntent, ToolJournalState, ToolPolicyRule,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const HASH: [u8; 32] = [7; 32];
async fn fixture() -> Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let session = SessionId::parse("session")?;
    let chat = ConversationId::parse("chat")?;
    db.bind_local_owner(UID, &owner).await?;
    db.create_conversation(UID, &chat, 100).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.create_session(UID, &SessionId::parse("other")?, &chat, 101)
        .await?;
    db.append_session_start(
        UID,
        &session,
        &RunEvent::new(RunEventInput {
            owner,
            run: RunId::parse("run")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 102,
            timestamp_ms: 103,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    Ok((dir, db))
}
fn intent(id: &str) -> Result<ToolIntent, Box<dyn Error>> {
    Ok(ToolIntent {
        call_id: id.into(),
        run: RunId::parse("run")?,
        session: SessionId::parse("session")?,
        idempotency_key: format!("key-{id}"),
        tool_id: "tool".into(),
        action: ToolAction::Write,
        schema_hash: HASH,
        args_hash: HASH,
        target_hash: HASH,
        policy_hash: HASH,
        workspace_revision: None,
        account_epoch: None,
        created_ms: 110,
        deadline_ms: 200,
    })
}
fn decision(id: &str, decision: DeclaredDecision) -> ToolDecision {
    ToolDecision {
        approval_id: id.into(),
        actor_ref: "actor".into(),
        decision,
        issued_ms: 120,
        expires_ms: 150,
    }
}
#[tokio::test]
async fn sealed_policy_atomic_versions_and_exact_scope() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let r = ToolPolicyRule {
        id: "r".into(),
        action: ToolAction::Write,
        decision: PolicyDecision::Ask,
        target_hash: Some(HASH),
    };
    assert!(
        db.record_tool_policy(UID, &scope, 0, HASH, &[r.clone(), r.clone()], 110)
            .await
            .is_err()
    );
    assert!(db.read_tool_policy(UID, &scope, None).await?.is_none());
    assert_eq!(
        db.record_tool_policy(UID, &scope, 0, HASH, &[r.clone()], 110)
            .await?,
        1
    );
    assert!(
        db.record_tool_policy(UID, &scope, 0, HASH, &[], 111)
            .await
            .is_err()
    );
    assert_eq!(
        db.record_tool_policy(UID, &scope, 1, [8; 32], &[], 120)
            .await?,
        2
    );
    assert!(db.read_tool_policy(UID + 1, &scope, None).await.is_err());
    assert!(
        db.read_tool_policy(
            UID,
            &PreferenceScope::Session(SessionId::parse("session")?),
            None
        )
        .await?
        .is_none()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_tool_policy(UID, &scope, Some(1))
            .await?
            .ok_or(StoreError::Integrity)?
            .rules,
        vec![r]
    );
    assert_eq!(
        db.read_tool_policy(UID, &scope, None)
            .await?
            .ok_or(StoreError::Integrity)?
            .revision,
        2
    );
    let first = db.list_tool_policy_revisions(UID, &scope, 0, 1).await?;
    assert_eq!(first.next, Some(1));
    assert_eq!(
        db.list_tool_policy_revisions(UID, &scope, 1, 1)
            .await?
            .records[0]
            .revision,
        2
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn intent_exact_replay_and_review_binding() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let a = intent("a")?;
    assert!(db.record_tool_intent(UID, &a).await?);
    assert!(!db.record_tool_intent(UID, &a).await?);
    let mut changed = a.clone();
    changed.args_hash = [8; 32];
    assert!(db.record_tool_intent(UID, &changed).await.is_err());
    assert!(
        db.record_tool_decision(
            UID,
            &changed,
            &decision("review", DeclaredDecision::Approved)
        )
        .await
        .is_err()
    );
    let mut wrong = a.clone();
    wrong.session = SessionId::parse("other")?;
    assert!(db.record_tool_intent(UID, &wrong).await.is_err());
    assert!(
        db.record_tool_decision(UID, &a, &decision("review", DeclaredDecision::Approved))
            .await
            .is_ok()
    );
    assert!(
        db.record_tool_decision(UID, &a, &decision("again", DeclaredDecision::Approved))
            .await
            .is_err()
    );
    let list = db.list_tool_intents(UID, &a.session, None, 10).await?;
    assert_eq!(list.records[0].state, ToolJournalState::Pending);
    assert_eq!(list.records[0].decision, Some(DeclaredDecision::Approved));
    assert!(
        db.list_tool_audit(UID, &a.session, &a.call_id)
            .await?
            .is_empty()
    );
    assert!(db.cancel_tool_intent(UID, &a, 119).await.is_err());
    db.cancel_tool_intent(UID, &a, 121).await?;
    assert!(db.cancel_tool_intent(UID, &a, 122).await.is_err());
    assert_eq!(
        db.list_tool_audit(UID, &a.session, &a.call_id).await?[0].state,
        ToolJournalState::Cancelled
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn denial_atomic_expiry_pagination_and_scope() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let a = intent("a")?;
    let b = intent("b")?;
    let c = intent("c")?;
    for d in [&a, &b, &c] {
        assert!(db.record_tool_intent(UID, d).await?);
    }
    let mut bad = decision("invalid", DeclaredDecision::Denied);
    bad.expires_ms = 201;
    assert!(db.record_tool_decision(UID, &a, &bad).await.is_err());
    db.record_tool_decision(UID, &a, &decision("deny", DeclaredDecision::Denied))
        .await?;
    db.record_tool_decision(UID, &b, &decision("approve", DeclaredDecision::Approved))
        .await?;
    assert!(
        db.list_tool_audit(UID, &SessionId::parse("other")?, &a.call_id)
            .await
            .is_err()
    );
    assert!(
        db.recover_tool_journal(UID + 1, &a.session, 150, 1)
            .await
            .is_err()
    );
    assert_eq!(
        db.recover_tool_journal(UID, &a.session, 149, 1)
            .await?
            .closed_pending,
        0
    );
    assert_eq!(
        db.recover_tool_journal(UID, &a.session, 150, 1)
            .await?
            .closed_pending,
        1
    );
    assert_eq!(
        db.recover_tool_journal(UID, &a.session, 200, 1)
            .await?
            .closed_pending,
        1
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let first = db.list_tool_intents(UID, &a.session, None, 1).await?;
    assert_eq!(first.records[0].state, ToolJournalState::Denied);
    let rest = db
        .list_tool_intents(UID, &a.session, first.next.as_deref(), 10)
        .await?;
    assert_eq!(rest.records.len(), 2);
    assert!(
        rest.records
            .iter()
            .all(|r| r.state == ToolJournalState::Cancelled)
    );
    assert_eq!(
        db.list_tool_audit(UID, &a.session, "a").await?[0].state,
        ToolJournalState::Denied
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn recovery_quarantines_existing_dispatch_without_replay() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let a = intent("a")?;
    let b = intent("b")?;
    db.record_tool_intent(UID, &a).await?;
    db.record_tool_intent(UID, &b).await?;
    db.record_tool_decision(UID, &a, &decision("approve", DeclaredDecision::Approved))
        .await?;
    db.close().await;
    // Explicit SQL fixture only. No public dispatch API exists.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query(
        "INSERT INTO tool_call_event VALUES('alice','a',1,'dispatch_intent',130,'approve',NULL)",
    )
    .execute(&pool)
    .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.recover_tool_journal(UID, &a.session, 129, 1)
            .await
            .is_err()
    );
    let one = db.recover_tool_journal(UID, &a.session, 200, 1).await?;
    assert_eq!(
        (one.quarantined, one.closed_pending, one.more),
        (1, 0, true)
    );
    assert!(db.cancel_tool_intent(UID, &a, 201).await.is_err());
    let two = db.recover_tool_journal(UID, &a.session, 200, 1).await?;
    assert_eq!(
        (two.quarantined, two.closed_pending, two.more),
        (0, 1, false)
    );
    let events = db.list_tool_audit(UID, &a.session, "a").await?;
    assert_eq!(events.len(), 2);
    assert_eq!(events[0].state, ToolJournalState::DispatchIntent);
    assert_eq!(events[1].state, ToolJournalState::Unknown);
    assert!(!events[1].has_evidence);
    assert_eq!(
        db.recover_tool_journal(UID, &a.session, 200, 128)
            .await?
            .quarantined,
        0
    );
    db.close().await;
    Ok(())
}
