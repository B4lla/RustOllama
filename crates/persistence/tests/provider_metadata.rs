use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
    SessionId, Version, WorkspaceId,
};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    for w in ["w", "other"] {
        db.create_workspace(UID, &WorkspaceId::parse(w)?).await?;
    }
    db.create_conversation(UID, &ConversationId::parse("chat")?, 100)
        .await?;
    for s in ["s", "other"] {
        db.create_session(
            UID,
            &SessionId::parse(s)?,
            &ConversationId::parse("chat")?,
            101,
        )
        .await?;
    }
    add_run(&mut db, "run", 102).await?;
    Ok((dir, db))
}
async fn add_run(db: &mut Instance, id: &str, at: u64) -> TestResult {
    let event = RunEvent::new(RunEventInput {
        owner: OwnerId::parse("alice")?,
        run: RunId::parse(id)?,
        correlation: CorrelationId::parse("corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: at,
        timestamp_ms: at,
        origin: Origin::Local,
        state: RunState::Queued,
    })?;
    db.append_session_start(UID, &SessionId::parse("s")?, &event)
        .await?;
    Ok(())
}
fn provider(id: &str, billing: BillingKind) -> ProviderAccountDraft {
    ProviderAccountDraft {
        id: id.into(),
        provider: ProviderKind::Codex,
        billing,
        vault_ref: Some("vault-ref".into()),
    }
}
fn capability() -> CapabilityDraft {
    CapabilityDraft {
        adapter_version: "adapter".into(),
        hash: H,
        expires_ms: Some(200),
    }
}
#[tokio::test]
async fn provider_paid_block_stale_capability_and_epoch_revocation() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let paid = db
        .record_provider_account(UID, &provider("paid", BillingKind::Api), 0, 105)
        .await?;
    db.append_provider_capability(UID, &paid, 0, &capability(), 106)
        .await?;
    assert!(
        db.bind_provider_session(UID, &s, &paid, 1, "thread", 107)
            .await
            .is_err()
    );
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.append_provider_capability(UID, &k, 1, &capability(), 107)
        .await?;
    assert!(
        db.bind_provider_session(UID, &s, &k, 1, "thread", 108)
            .await
            .is_err()
    );
    db.bind_provider_session(UID, &s, &k, 2, "thread", 108)
        .await?;
    let r = RunId::parse("run")?;
    assert!(
        db.bind_provider_turn(UID, &s, &r, &k, 1, "turn", 109)
            .await
            .is_err()
    );
    db.bind_provider_turn(UID, &s, &r, &k, 2, "turn", 109)
        .await?;
    db.revoke_provider_account(UID, &k, 110).await?;
    add_run(&mut db, "later", 111).await?;
    assert!(
        db.bind_provider_turn(UID, &s, &RunId::parse("later")?, &k, 2, "turn2", 112)
            .await
            .is_err()
    );
    let newer = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 1, 112)
        .await?;
    assert_eq!(newer.epoch, 2);
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(
        db.current_provider_capability(UID, &k, 113)
            .await?
            .is_none()
    );
    assert_eq!(
        db.read_provider_binding(UID, &s)
            .await?
            .ok_or(StoreError::Integrity)?
            .account,
        k
    );
    let first = db.list_provider_accounts(UID, None, 1).await?;
    assert!(first.next.is_some());
    assert_eq!(
        db.list_provider_accounts(UID, first.next.as_ref(), 10)
            .await?
            .records
            .len(),
        2
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn usage_unknown_is_not_zero_and_exact_session() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &s, &k, 1, "thread", 107)
        .await?;
    db.bind_provider_turn(UID, &s, &r, &k, 1, "turn", 108)
        .await?;
    let mut d = UsageDraft {
        metric: UsageMetric::Input,
        observation: TokenObservation::Unknown,
        evidence_ref: "evidence".into(),
    };
    assert_eq!(db.append_provider_usage(UID, &s, &r, 0, &d, 109).await?, 1);
    d.observation = TokenObservation::Measured(0);
    assert!(
        db.append_provider_usage(UID, &s, &r, 0, &d, 110)
            .await
            .is_err()
    );
    assert!(
        db.append_provider_usage(UID, &SessionId::parse("other")?, &r, 1, &d, 110)
            .await
            .is_err()
    );
    assert_eq!(db.append_provider_usage(UID, &s, &r, 1, &d, 110).await?, 2);
    let first = db.list_provider_usage(UID, &s, &r, 0, 1).await?;
    assert_eq!(first.records[0].observation, TokenObservation::Unknown);
    assert_eq!(
        db.list_provider_usage(UID, &s, &r, first.next.ok_or(StoreError::Integrity)?, 1)
            .await?
            .records[0]
            .observation,
        TokenObservation::Measured(0)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn provider_session_receipt_recovers_without_rebinding() -> TestResult {
    use ProviderSessionState::*;
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let other = SessionId::parse("other")?;
    let account = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &account, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &s, &account, 1, "thread_main", 107)
        .await?;
    assert!(
        db.bind_provider_session(UID, &other, &account, 1, "thread_main", 108)
            .await
            .is_err()
    );
    db.bind_provider_session(UID, &other, &account, 1, "thread_other", 108)
        .await?;
    db.close().await;

    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.inspect_provider_session(UID + 1, &s, 109)
            .await?
            .is_none()
    );
    assert!(
        db.list_saved_provider_sessions(UID + 1, None, 1, 109)
            .await?
            .records
            .is_empty()
    );
    assert!(
        db.list_saved_provider_sessions(UID, None, 0, 109)
            .await
            .is_err()
    );
    let first = db.list_saved_provider_sessions(UID, None, 1, 109).await?;
    assert_eq!(first.records[0].session, other);
    let next = db
        .list_saved_provider_sessions(UID, first.next.as_ref(), 1, 109)
        .await?;
    assert_eq!(next.records[0].session, s);
    assert!(next.next.is_none());
    for (time, state) in [
        (106, NotYetObserved),
        (109, Saved),
        (200, CapabilityExpired),
    ] {
        assert_eq!(
            db.inspect_provider_session(UID, &s, time)
                .await?
                .ok_or(StoreError::Integrity)?
                .state,
            state
        );
    }
    assert!(
        db.bind_provider_session(UID, &s, &account, 1, "thread_main", 106)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_session(UID, &s, &account, 1, "different_thread", 109)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_session(UID + 1, &s, &account, 1, "thread_main", 109)
            .await
            .is_err()
    );
    db.bind_provider_session(UID, &s, &account, 1, "thread_main", 109)
        .await?;
    assert_eq!(
        db.inspect_provider_session(UID, &s, 110)
            .await?
            .ok_or(StoreError::Integrity)?
            .binding
            .created_ms,
        107
    );
    db.close_session(UID, &other, 110).await?;
    assert_eq!(
        db.inspect_provider_session(UID, &other, 111)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        SessionClosed
    );
    assert!(
        db.bind_provider_session(UID, &other, &account, 1, "thread_other", 111)
            .await
            .is_err()
    );
    db.append_provider_capability(UID, &account, 1, &capability(), 111)
        .await?;
    assert_eq!(
        db.inspect_provider_session(UID, &s, 112)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CapabilityChanged
    );
    assert!(
        db.bind_provider_session(UID, &s, &account, 1, "thread_main", 112)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_session(UID, &s, &account, 2, "thread_main", 112)
            .await
            .is_err()
    );
    db.revoke_provider_account(UID, &account, 113).await?;
    let replacement = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 1, 114)
        .await?;
    db.append_provider_capability(UID, &replacement, 0, &capability(), 115)
        .await?;
    let record = db
        .inspect_provider_session(UID, &s, 116)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(record.state, AccountRevoked);
    assert_eq!(record.binding.account, account);
    assert!(
        db.bind_provider_session(UID, &s, &replacement, 1, "thread_main", 116)
            .await
            .is_err()
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn exact_account_and_registration_readback() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let draft = provider("new-account", BillingKind::Subscription);
    let account = db.record_provider_account(UID, &draft, 0, 105).await?;
    assert_eq!(
        db.provider_account(UID, &account)
            .await?
            .ok_or(StoreError::Integrity)?
            .key,
        account
    );
    assert!(
        db.matches_provider_registration(UID, &account, &draft, 105)
            .await?
    );
    assert!(
        !db.matches_provider_registration(UID, &account, &draft, 106)
            .await?
    );
    let mut different = draft.clone();
    different.vault_ref = Some("other-ref".into());
    assert!(
        !db.matches_provider_registration(UID, &account, &different, 105)
            .await?
    );
    assert!(db.provider_account(UID + 1, &account).await.is_err());
    assert!(
        db.matches_provider_registration(UID + 1, &account, &draft, 105)
            .await
            .is_err()
    );
    db.revoke_provider_account(UID, &account, 110).await?;
    assert!(
        !db.matches_provider_registration(UID, &account, &draft, 105)
            .await?
    );
    assert_eq!(
        db.provider_account(UID, &account)
            .await?
            .ok_or(StoreError::Integrity)?
            .revoked_ms,
        Some(110)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn switch_target_must_be_unused_and_owner_scoped() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let old = SessionId::parse("s")?;
    let fresh = SessionId::parse("other")?;
    assert!(!db.unused_provider_session(UID, &old).await?);
    assert!(db.unused_provider_session(UID, &fresh).await?);
    assert!(db.unused_provider_session(UID + 1, &fresh).await.is_err());
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &fresh, &k, 1, "native", 107)
        .await?;
    assert!(!db.unused_provider_session(UID, &fresh).await?);
    let closed = SessionId::parse("closed")?;
    db.create_session(UID, &closed, &ConversationId::parse("chat")?, 108)
        .await?;
    db.close_session(UID, &closed, 109).await?;
    assert!(matches!(
        db.unused_provider_session(UID, &closed).await,
        Ok(false) | Err(StoreError::InvalidScope)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn turn_receipt_exact_scope_account_and_capability() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let session = SessionId::parse("s")?;
    let run = RunId::parse("run")?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &session, &k, 1, "native", 107)
        .await?;
    assert!(
        !db.matches_provider_turn(UID, &session, &run, &k, 1, "turn")
            .await?
    );
    db.bind_provider_turn(UID, &session, &run, &k, 1, "turn", 108)
        .await?;
    assert!(
        db.matches_provider_turn(UID, &session, &run, &k, 1, "turn")
            .await?
    );
    assert!(
        !db.matches_provider_turn(UID, &session, &run, &k, 1, "other-turn")
            .await?
    );
    assert!(
        !db.matches_provider_turn(UID, &session, &run, &k, 2, "turn")
            .await?
    );
    assert!(
        !db.matches_provider_turn(UID, &SessionId::parse("other")?, &run, &k, 1, "turn")
            .await?
    );
    assert!(
        db.matches_provider_turn(UID + 1, &session, &run, &k, 1, "turn")
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn reviewed_history_batch_is_atomic_scoped_and_exactly_replayable() -> TestResult {
    use ai_domain::{MessageId, ProjectId};
    let (_dir, mut db) = fixture().await?;
    let chat = ConversationId::parse("import-chat")?;
    let workspace = WorkspaceId::parse("w")?;
    let project = ProjectId::parse("p")?;
    db.create_project(UID, &project, &workspace).await?;
    db.create_conversation(UID, &chat, 103).await?;
    db.bind_conversation_project(UID, &chat, &project).await?;
    let session = SessionId::parse("import-session")?;
    db.create_session(UID, &session, &chat, 104).await?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &session, &k, 1, "native", 107)
        .await?;
    let first = MessageId::parse("first")?;
    let second = MessageId::parse("second")?;
    let third = MessageId::parse("third")?;
    let batch = [
        HistoryDraft {
            id: &first,
            role: MessageRole::User,
            body: "Hola",
        },
        HistoryDraft {
            id: &second,
            role: MessageRole::Assistant,
            body: "Respuesta",
        },
    ];
    assert!(
        db.append_provider_history(UID + 1, &session, &chat, &k, 1, "native", &batch, 108)
            .await
            .is_err()
    );
    assert!(
        db.append_provider_history(UID, &session, &chat, &k, 1, "different", &batch, 108)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_provider_history(UID, &session, &chat, &k, 1, "native", &batch, 108)
            .await?,
        vec![1, 2]
    );
    assert_eq!(
        db.append_provider_history(UID, &session, &chat, &k, 1, "native", &batch, 109)
            .await?,
        vec![1, 2]
    );
    let conflict = [
        HistoryDraft {
            id: &third,
            role: MessageRole::Assistant,
            body: "new",
        },
        HistoryDraft {
            id: &second,
            role: MessageRole::Assistant,
            body: "changed",
        },
    ];
    assert!(
        db.append_provider_history(UID, &session, &chat, &k, 1, "native", &conflict, 110)
            .await
            .is_err()
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 2);
    db.revoke_provider_account(UID, &k, 111).await?;
    assert!(
        db.append_provider_history(UID, &session, &chat, &k, 1, "native", &batch, 112)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn completed_assistant_text_requires_exact_turn_receipt() -> TestResult {
    use ai_domain::{MessageId, ProjectId};
    let (_dir, mut db) = fixture().await?;
    let chat = ConversationId::parse("turn-chat")?;
    let project = ProjectId::parse("turn-project")?;
    db.create_project(UID, &project, &WorkspaceId::parse("w")?)
        .await?;
    db.create_conversation(UID, &chat, 103).await?;
    db.bind_conversation_project(UID, &chat, &project).await?;
    let session = SessionId::parse("turn-session")?;
    db.create_session(UID, &session, &chat, 104).await?;
    let run = RunId::parse("turn-run")?;
    db.append_session_start(
        UID,
        &session,
        &RunEvent::new(RunEventInput {
            owner: OwnerId::parse("alice")?,
            run: run.clone(),
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 105,
            timestamp_ms: 105,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 106)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 107)
        .await?;
    db.bind_provider_session(UID, &session, &k, 1, "native", 108)
        .await?;
    let id = MessageId::parse("response")?;
    let response = [HistoryDraft {
        id: &id,
        role: MessageRole::Assistant,
        body: "Respuesta",
    }];
    assert!(
        db.append_provider_turn_text(
            UID, &session, &chat, &k, 1, "native", &run, "turn", &response, 109
        )
        .await
        .is_err()
    );
    db.bind_provider_turn(UID, &session, &run, &k, 1, "turn", 110)
        .await?;
    assert!(
        db.append_provider_turn_text(
            UID, &session, &chat, &k, 1, "native", &run, "foreign", &response, 111
        )
        .await
        .is_err()
    );
    let user = [HistoryDraft {
        id: &id,
        role: MessageRole::User,
        body: "not assistant",
    }];
    assert!(
        db.append_provider_turn_text(
            UID, &session, &chat, &k, 1, "native", &run, "turn", &user, 111
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.append_provider_turn_text(
            UID, &session, &chat, &k, 1, "native", &run, "turn", &response, 111
        )
        .await?,
        vec![1]
    );
    assert_eq!(
        db.append_provider_turn_text(
            UID, &session, &chat, &k, 1, "native", &run, "turn", &response, 112
        )
        .await?,
        vec![1]
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 1);
    db.append_event_if_current(
        &RunEvent::new(RunEventInput {
            owner: OwnerId::parse("alice")?,
            run: run.clone(),
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 2,
            created_ms: 105,
            timestamp_ms: 113,
            origin: Origin::Local,
            state: RunState::Model,
        })?,
        1,
        RunState::Queued,
    )
    .await?;
    let final_id = MessageId::parse("final-response")?;
    let final_text = [HistoryDraft {
        id: &final_id,
        role: MessageRole::Assistant,
        body: "Final",
    }];
    let mut terminal = ProviderTerminalDraft {
        expected_sequence: 1,
        state: RunState::Completed,
        native_observed_ms: 114,
        expires_ms: 130,
    };
    assert!(
        db.append_provider_terminal(
            UID,
            &session,
            &chat,
            &k,
            1,
            "native",
            &run,
            "turn",
            &final_text,
            terminal,
            || 115
        )
        .await
        .is_err()
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 1);
    terminal.expected_sequence = 2;
    assert!(
        db.append_provider_terminal(
            UID,
            &session,
            &chat,
            &k,
            1,
            "native",
            &run,
            "foreign",
            &final_text,
            terminal,
            || 115
        )
        .await
        .is_err()
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 1);
    let mut samples = 0;
    assert!(
        db.append_provider_terminal(
            UID,
            &session,
            &chat,
            &k,
            1,
            "native",
            &run,
            "turn",
            &final_text,
            terminal,
            || {
                samples += 1;
                if samples >= 3 { 130 } else { 115 }
            }
        )
        .await
        .is_err()
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 1);
    assert_eq!(
        db.append_provider_terminal(
            UID,
            &session,
            &chat,
            &k,
            1,
            "native",
            &run,
            "turn",
            &final_text,
            terminal,
            || 116
        )
        .await?,
        vec![2]
    );
    assert!(
        db.append_provider_terminal(
            UID,
            &session,
            &chat,
            &k,
            1,
            "native",
            &run,
            "turn",
            &final_text,
            terminal,
            || 117
        )
        .await
        .is_err()
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 2);
    let maintenance = RunId::parse("maintenance")?;
    let start = RunEvent::new(RunEventInput {
        owner: OwnerId::parse("alice")?,
        run: maintenance.clone(),
        correlation: CorrelationId::parse("maintenance-corr")?,
        version: Version::V1,
        sequence: 1,
        created_ms: 118,
        timestamp_ms: 118,
        origin: Origin::Local,
        state: RunState::Queued,
    })?;
    db.append_session_start(UID, &session, &start).await?;
    db.append_event_if_current(
        &RunEvent::new(RunEventInput {
            owner: OwnerId::parse("alice")?,
            run: maintenance.clone(),
            correlation: CorrelationId::parse("maintenance-corr")?,
            version: Version::V1,
            sequence: 2,
            created_ms: 118,
            timestamp_ms: 119,
            origin: Origin::Local,
            state: RunState::Model,
        })?,
        1,
        RunState::Queued,
    )
    .await?;
    let mut m = ProviderMaintenance {
        session: &session,
        account: &k,
        capability_revision: 1,
        native: "native",
        previous: &run,
        run: &maintenance,
        expected_sequence: 1,
    };
    assert!(db.review_provider_maintenance(UID, &m, 120).await.is_err());
    m.expected_sequence = 2;
    db.review_provider_maintenance(UID, &m, 120).await?;
    let mut receipt = ProviderCompactionReceipt {
        outcome: ProviderCompactionOutcome::CompletedUnmeasured,
        before: Some(0),
        after: None,
        checkpoint_before: [1; 32],
        checkpoint_after: [2; 32],
        runtime_generation: 2,
        observed_ms: 120,
    };
    assert!(
        db.complete_provider_maintenance(UID, &m, &receipt, 121, || 121)
            .await
            .is_err()
    );
    receipt.checkpoint_after = [1; 32];
    assert!(
        db.complete_provider_maintenance(UID, &m, &receipt, 130, || 122)
            .await
            .is_err()
    );
    receipt.checkpoint_after = [2; 32];
    let mut samples = 0;
    assert!(
        db.complete_provider_maintenance(UID, &m, &receipt, 130, || {
            samples += 1;
            if samples >= 3 { 130 } else { 122 }
        })
        .await
        .is_err()
    );
    assert_eq!(
        db.provider_compaction_receipt(UID, &session, &maintenance)
            .await?,
        None
    );
    db.complete_provider_maintenance(UID, &m, &receipt, 130, || 122)
        .await?;
    assert_eq!(
        db.provider_compaction_receipt(UID, &session, &maintenance)
            .await?,
        Some(receipt.clone())
    );
    assert_eq!(
        db.provider_compaction_receipt(UID + 1, &session, &maintenance)
            .await?,
        None
    );
    assert_eq!(
        db.provider_compaction_receipt(UID, &session, &run).await?,
        None
    );
    assert!(
        db.complete_provider_maintenance(UID, &m, &receipt, 130, || 123)
            .await
            .is_err()
    );
    assert_eq!(
        db.events_after(&OwnerId::parse("alice")?, &maintenance, 2, 1)
            .await?[0]
            .event
            .state(),
        RunState::Completed
    );
    assert_eq!(db.read_messages(UID, &chat, 0, 16).await?.len(), 2);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn stale_session_capability_cannot_admit_new_turn_even_with_latest_revision() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    assert_eq!(
        db.provider_account(UID, &k)
            .await?
            .ok_or(StoreError::Integrity)?
            .provider,
        ProviderKind::Codex
    );
    assert!(
        db.provider_account(
            UID,
            &ProviderAccountKey {
                id: k.id.clone(),
                epoch: 2
            }
        )
        .await?
        .is_none()
    );
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &s, &k, 1, "thread", 107)
        .await?;
    db.append_provider_capability(UID, &k, 1, &capability(), 108)
        .await?;
    assert!(
        db.bind_provider_turn(UID, &s, &r, &k, 1, "turn", 109)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_turn(UID, &s, &r, &k, 2, "turn", 109)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn usage_batch_is_atomic_exactly_replayable_and_not_aggregated() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    let k = db
        .record_provider_account(UID, &provider("sub", BillingKind::Subscription), 0, 105)
        .await?;
    db.append_provider_capability(UID, &k, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &s, &k, 1, "thread", 107)
        .await?;
    db.bind_provider_turn(UID, &s, &r, &k, 1, "turn", 108)
        .await?;
    let batch = [
        UsageDraft {
            metric: UsageMetric::Input,
            observation: TokenObservation::Measured(0),
            evidence_ref: "one".into(),
        },
        UsageDraft {
            metric: UsageMetric::Output,
            observation: TokenObservation::Unknown,
            evidence_ref: "one".into(),
        },
    ];
    let mut invalid = batch.clone();
    invalid[1].observation = TokenObservation::Measured(u64::MAX);
    assert!(
        db.append_provider_usage_batch(UID, &s, &r, 0, &invalid, 109)
            .await
            .is_err()
    );
    assert!(
        db.list_provider_usage(UID, &s, &r, 0, 16)
            .await?
            .records
            .is_empty()
    );
    assert_eq!(
        db.append_provider_usage_batch(UID, &s, &r, 0, &batch, 109)
            .await?,
        2
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.append_provider_usage_batch(UID, &s, &r, 0, &batch, 109)
            .await?,
        2
    );
    assert!(
        db.append_provider_usage_batch(UID, &s, &r, 2, &batch, 110)
            .await
            .is_err()
    );
    assert!(
        db.append_provider_usage_batch(UID, &s, &r, 0, &batch, 110)
            .await
            .is_err()
    );
    assert!(
        db.append_provider_usage_batch(UID, &SessionId::parse("other")?, &r, 0, &batch, 109)
            .await
            .is_err()
    );
    let rows = db.list_provider_usage(UID, &s, &r, 0, 16).await?.records;
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].observation, TokenObservation::Measured(0));
    assert_eq!(rows[1].observation, TokenObservation::Unknown);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn native_account_binding_replays_exactly_but_cannot_resurrect() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let proof = [9; 32];
    let k = db
        .record_native_provider_account(UID, "codex-a", ProviderKind::Codex, 0, proof, 105)
        .await?;
    assert_eq!(
        db.record_native_provider_account(UID, "codex-a", ProviderKind::Codex, 0, proof, 106)
            .await?,
        k
    );
    assert!(
        db.match_native_provider_account(UID, &k, ProviderKind::Claude, proof)
            .await?
            .is_none()
    );
    assert!(
        db.match_native_provider_account(UID, &k, ProviderKind::Codex, [8; 32])
            .await?
            .is_none()
    );
    assert!(
        db.record_native_provider_account(UID, "other", ProviderKind::Codex, 0, proof, 106)
            .await
            .is_err()
    );
    let mut generic = provider("manual", BillingKind::Subscription);
    generic.vault_ref = Some(format!("native-{}", "09".repeat(32)));
    assert!(
        db.record_provider_account(UID, &generic, 0, 106)
            .await
            .is_err()
    );
    db.revoke_provider_account(UID, &k, 107).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.match_native_provider_account(UID, &k, ProviderKind::Codex, proof)
            .await?
            .ok_or(StoreError::Integrity)?
            .revoked_ms,
        Some(107)
    );
    assert!(
        db.record_native_provider_account(UID, "codex-a", ProviderKind::Codex, 0, proof, 108)
            .await
            .is_err()
    );
    assert!(
        db.record_native_provider_account(UID, "codex-a", ProviderKind::Codex, 1, proof, 108)
            .await
            .is_err()
    );
    assert!(
        db.record_native_provider_account(UID, "codex-a", ProviderKind::Claude, 1, [8; 32], 108)
            .await
            .is_err()
    );
    let next = db
        .record_native_provider_account(UID, "codex-a", ProviderKind::Codex, 1, [8; 32], 108)
        .await?;
    assert_eq!(next.epoch, 2);
    assert!(!db.is_latest_provider_epoch(UID, &k).await?);
    assert!(db.is_latest_provider_epoch(UID, &next).await?);
    assert!(
        !db.is_latest_provider_epoch(
            UID,
            &ProviderAccountKey {
                id: "missing".into(),
                epoch: 1
            }
        )
        .await?
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn native_account_publication_uses_shared_instance_without_second_lease() -> TestResult {
    let (dir, db) = fixture().await?;
    let db = std::sync::Arc::new(db);
    let read = db.clone();
    let proof = [17; 32];
    let account = db
        .record_native_provider_account(UID, "shared-native", ProviderKind::Codex, 0, proof, 105)
        .await?;
    let row = read
        .match_native_provider_account(UID, &account, ProviderKind::Codex, proof)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(row.revoked_ms, None);
    assert!(Instance::open(dir.path()).await.is_err());
    read.revoke_provider_account(UID, &account, 106).await?;
    assert_eq!(
        db.provider_account(UID, &account)
            .await?
            .ok_or(StoreError::Integrity)?
            .revoked_ms,
        Some(106)
    );
    drop(read);
    let db = std::sync::Arc::try_unwrap(db).map_err(|_| StoreError::Integrity)?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn native_registration_directory_blocks_fixture_backup_even_before_epoch_exists() -> TestResult
{
    let (dir, db) = fixture().await?;
    std::fs::create_dir(dir.path().join(ai_persistence::NATIVE_REGISTRY_DIR))?;
    let target = tempfile::tempdir()?;
    assert!(
        db.backup(&target.path().join("fixture.sqlite"))
            .await
            .is_err()
    );
    db.close().await;
    assert!(
        Instance::backup_preflight(dir.path())
            .await?
            .fixture_blocked
    );
    Ok(())
}

#[tokio::test]
async fn latest_provider_catalog_filters_after_resolving_epoch_and_pages() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let claude = |id: &str| ProviderAccountDraft {
        id: id.into(),
        provider: ProviderKind::Claude,
        billing: BillingKind::Subscription,
        vault_ref: Some("legacy-ref".into()),
    };
    let old = db
        .record_provider_account(UID, &claude("a"), 0, 105)
        .await?;
    db.revoke_provider_account(UID, &old, 106).await?;
    let newest = db
        .record_provider_account(UID, &claude("a"), 1, 107)
        .await?;
    let retired = db
        .record_provider_account(UID, &claude("b"), 0, 108)
        .await?;
    db.revoke_provider_account(UID, &retired, 109).await?;
    let changed = db
        .record_provider_account(UID, &claude("c"), 0, 110)
        .await?;
    db.revoke_provider_account(UID, &changed, 111).await?;
    db.record_provider_account(UID, &provider("c", BillingKind::Subscription), 1, 112)
        .await?;
    let first = db
        .list_latest_provider_accounts(UID, ProviderKind::Claude, None, 1)
        .await?;
    assert_eq!(first.records.len(), 1);
    assert_eq!(first.records[0].key, newest);
    let cursor = first.next.ok_or(StoreError::Integrity)?;
    let next = db
        .list_latest_provider_accounts(UID, ProviderKind::Claude, Some(&cursor.id), 1)
        .await?;
    assert_eq!(next.records.len(), 1);
    assert_eq!(next.records[0].key, retired);
    assert_eq!(next.records[0].revoked_ms, Some(109));
    assert!(next.next.is_none());
    let all = db.list_current_provider_accounts(UID, None, None, 10).await?;
    assert_eq!(all.records.len(), 3);
    assert_eq!(all.records[0].key, newest);
    assert_eq!(all.records[1].key, retired);
    assert_eq!(all.records[2].key.id, "c");
    assert_eq!(all.records[2].key.epoch, 2);
    assert_ne!(all.records[2].provider, ProviderKind::Claude);
    assert!(all.next.is_none());
    let tail = db.list_current_provider_accounts(UID, None, Some("a"), 1).await?;
    assert_eq!(tail.records[0].key, retired);
    assert!(tail.next.is_some());
    assert!(
        db.list_latest_provider_accounts(UID, ProviderKind::Claude, None, 0)
            .await
            .is_err()
    );
    assert!(
        db.list_latest_provider_accounts(UID, ProviderKind::Claude, Some("../bad"), 1)
            .await
            .is_err()
    );
    assert!(
        db.list_latest_provider_accounts(UID + 1, ProviderKind::Claude, None, 10)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn replacement_preserves_historical_usage_but_never_rebinds_old_session() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let session = SessionId::parse("s")?;
    let other = SessionId::parse("other")?;
    let run = RunId::parse("run")?;
    let old = db
        .record_native_provider_account(UID, "native", ProviderKind::Codex, 0, [21; 32], 105)
        .await?;
    db.append_provider_capability(UID, &old, 0, &capability(), 106)
        .await?;
    db.bind_provider_session(UID, &session, &old, 1, "old-thread", 107)
        .await?;
    db.bind_provider_turn(UID, &session, &run, &old, 1, "old-turn", 108)
        .await?;
    assert!(
        db.record_native_provider_account(UID, "native", ProviderKind::Codex, 1, [22; 32], 109)
            .await
            .is_err()
    );
    db.revoke_provider_account(UID, &old, 110).await?;
    let new = db
        .record_native_provider_account(UID, "native", ProviderKind::Codex, 1, [22; 32], 111)
        .await?;
    db.append_provider_capability(UID, &new, 0, &capability(), 112)
        .await?;
    assert!(!db.is_latest_provider_epoch(UID, &old).await?);
    assert!(
        db.current_provider_capability(UID, &old, 113)
            .await?
            .is_none()
    );
    assert!(
        db.bind_provider_session(UID, &other, &old, 1, "stale-thread", 113)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_session(UID, &session, &new, 1, "new-thread", 113)
            .await
            .is_err()
    );
    db.bind_provider_session(UID, &other, &new, 1, "new-thread", 113)
        .await?;
    add_run(&mut db, "later-run", 114).await?;
    let later = RunId::parse("later-run")?;
    assert!(
        db.bind_provider_turn(UID, &session, &later, &old, 1, "later-turn", 115)
            .await
            .is_err()
    );
    assert!(
        db.bind_provider_turn(UID, &session, &later, &new, 1, "later-turn", 115)
            .await
            .is_err()
    );
    let d = UsageDraft {
        metric: UsageMetric::Input,
        observation: TokenObservation::Measured(5),
        evidence_ref: "late-evidence".into(),
    };
    assert_eq!(
        db.append_provider_usage_batch(UID, &session, &run, 0, &[d], 116)
            .await?,
        1
    );
    assert_eq!(
        db.inspect_provider_session(UID, &session, 117)
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        ProviderSessionState::AccountRevoked
    );
    assert_eq!(
        db.read_provider_binding(UID, &session)
            .await?
            .ok_or(StoreError::Integrity)?
            .account,
        old
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn first_native_codex_run_is_atomic_and_never_replayed()->TestResult{
    let (_dir,mut db)=fixture().await?;
    let project=ai_domain::ProjectId::parse("p")?;
    db.create_project(UID,&project,&WorkspaceId::parse("w")?).await?;
    db.bind_conversation_project(UID,&ConversationId::parse("chat")?,&project).await?;
    let s=SessionId::parse("other")?;
    let scope=db.browser_session_scope(UID,&s).await?.ok_or(StoreError::InvalidScope)?;
    let account=db.record_native_provider_account(UID,"codex-native",ProviderKind::Codex,0,[8;32],105).await?;
    db.append_provider_capability(UID,&account,0,&capability(),106).await?;
    let run=RunId::parse("first-native")?;
    let corr=CorrelationId::parse("first-corr")?;
    assert!(db.create_first_codex_model_run(UID,&scope,&run,&corr,&account,1,[9;32],150,||Ok(107)).await.is_err());
    assert!(db.unused_provider_session(UID,&s).await?);
    let mut samples=[107,151].into_iter();
    assert!(db.create_first_codex_model_run(UID,&scope,&run,&corr,&account,1,H,150,||samples.next().ok_or(StoreError::InvalidEvent)).await.is_err());
    assert!(db.unused_provider_session(UID,&s).await?);
    db.create_first_codex_model_run(UID,&scope,&run,&corr,&account,1,H,150,||Ok(108)).await?;
    assert!(db.first_unbound_model_run(UID,&s,&run).await?);
    let events=db.events_after(&scope.owner,&run,0,10).await?;
    assert_eq!(events.iter().map(|e|e.event.state()).collect::<Vec<_>>(),vec![RunState::Queued,RunState::Preparing,RunState::Model]);
    assert!(db.create_first_codex_model_run(UID,&scope,&run,&corr,&account,1,H,150,||Ok(109)).await.is_err());
    assert!(db.create_first_codex_model_run(UID,&scope,&RunId::parse("another")?,&corr,&account,1,H,150,||Ok(109)).await.is_err());
    assert!(db.bind_first_codex_session(UID,&scope,&RunId::parse("another")?,&account,1,H,"native-thread",150,||110).await.is_err());
    let mut samples=[110,150].into_iter();
    assert!(db.bind_first_codex_session(UID,&scope,&run,&account,1,H,"native-thread",150,||samples.next().unwrap_or(150)).await.is_err());
    assert!(db.first_unbound_model_run(UID,&s,&run).await?);
    db.bind_first_codex_session(UID,&scope,&run,&account,1,H,"native-thread",150,||110).await?;
    assert!(!db.first_unbound_model_run(UID,&s,&run).await?);
    assert!(db.bind_first_codex_session(UID,&scope,&run,&account,1,H,"native-thread",150,||111).await.is_err());

    let successor=RunId::parse("next-native")?;
    let next_corr=CorrelationId::parse("next-corr")?;
    assert!(db.create_successor_codex_model_run(UID,&scope,&run,"native-thread",&successor,&next_corr,&account,1,H,150,||Ok(111)).await.is_err());
    assert_eq!(db.model_run_sequence(UID,&s,&run).await?,Some(3));
    db.bind_provider_turn(UID,&s,&run,&account,1,"native-turn",111).await?;
    let terminal=ProviderTerminalDraft{expected_sequence:3,state:RunState::Completed,native_observed_ms:112,expires_ms:150};
    db.append_provider_terminal(UID,&s,&scope.conversation,&account,1,"native-thread",&run,"native-turn",&[],terminal,||113).await?;
    assert_eq!(db.model_run_sequence(UID,&s,&run).await?,None);
    assert!(db.create_successor_codex_model_run(UID,&scope,&run,"wrong-thread",&successor,&next_corr,&account,1,H,150,||Ok(114)).await.is_err());
    // The deferred maintenance proposal has no durable run if the
    // canonical admission deadline expires inside the transaction.
    let mut samples=[114,150].into_iter();
    assert!(db.create_successor_codex_model_run(UID,&scope,&run,"native-thread",&successor,&next_corr,
        &account,1,H,150,||samples.next().ok_or(StoreError::InvalidEvent)).await.is_err());
    assert!(db.run_session(UID,&successor).await?.is_none());
    db.create_successor_codex_model_run(UID,&scope,&run,"native-thread",&successor,&next_corr,&account,1,H,150,||Ok(114)).await?;
    assert_eq!(db.model_run_sequence(UID,&s,&successor).await?,Some(3));
    assert!(db.create_successor_codex_model_run(UID,&scope,&run,"native-thread",&RunId::parse("duplicate-next")?,&next_corr,&account,1,H,150,||Ok(115)).await.is_err());
    // A maintenance run is not a native chat turn. Only its exact
    // immutable receipt/checkpoint may authorize a successor.
    let m=ProviderMaintenance{session:&s,account:&account,capability_revision:1,
        native:"native-thread",previous:&run,run:&successor,expected_sequence:3};
    let receipt=ProviderCompactionReceipt{outcome:ProviderCompactionOutcome::CompletedUnmeasured,
        before:None,after:None,checkpoint_before:[1;32],checkpoint_after:[2;32],
        runtime_generation:2,observed_ms:115};
    db.complete_provider_maintenance(UID,&m,&receipt,150,||116).await?;
    let after=RunId::parse("after-compaction")?;
    assert!(db.create_successor_codex_model_run(UID,&scope,&successor,"native-thread",
        &after,&next_corr,&account,1,H,150,||Ok(117)).await.is_err());
    for (checkpoint,generation) in [([9;32],2),([2;32],3)]{
        assert!(db.create_post_compaction_codex_model_run(UID,&scope,&successor,"native-thread",
            checkpoint,generation,&after,&next_corr,&account,1,H,150,||Ok(117)).await.is_err());
    }
    assert!(db.create_post_compaction_codex_model_run(UID,&scope,&successor,"wrong-thread",
        [2;32],2,&after,&next_corr,&account,1,H,150,||Ok(117)).await.is_err());
    db.create_post_compaction_codex_model_run(UID,&scope,&successor,"native-thread",
        [2;32],2,&after,&next_corr,&account,1,H,150,||Ok(117)).await?;
    assert_eq!(db.model_run_sequence(UID,&s,&after).await?,Some(3));
    assert!(db.create_post_compaction_codex_model_run(UID,&scope,&successor,"native-thread",
        [2;32],2,&RunId::parse("parallel-after")?,&next_corr,&account,1,H,150,||Ok(118)).await.is_err());
    db.revoke_provider_account(UID,&account,119).await?;
    assert!(db.append_provider_capability(UID,&account,1,&capability(),120).await.is_err());
    db.close().await;
    Ok(())
}
