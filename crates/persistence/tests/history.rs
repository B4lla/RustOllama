use ai_domain::{ConversationId, MessageId, OwnerId};
use ai_persistence::{Instance, MessageRole, StoreError, MAX_MESSAGE_BYTES, restore_new};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)] {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
#[tokio::test]
async fn history_persists_and_paginates_without_duplicates() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let chat = ConversationId::parse("chat")?;
    let first = MessageId::parse("m1")?;
    let second = MessageId::parse("m2")?;
    assert!(db.create_conversation(42, &chat, 100).await.is_err());
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    db.create_conversation(42, &chat, 100).await?;
    assert_eq!(db.append_message(42, &chat, &first, MessageRole::User, "Hola", 101).await?, 1);
    assert!(db.append_message(42, &chat, &first, MessageRole::User, "duplicate", 102).await.is_err());
    assert_eq!(db.append_message(42, &chat, &second, MessageRole::Assistant, "Adiós", 90).await?, 2);
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let page = db.read_messages(42, &chat, 0, 1).await?;
    assert_eq!(page.len(), 1);
    assert_eq!(page[0].body, "Hola");
    let next = db.read_messages(42, &chat, page[0].sequence, 1).await?;
    assert_eq!(next.len(), 1);
    assert_eq!(next[0].sequence, 2);
    assert_eq!(next[0].created_ms, 101);
    assert!(db.read_messages(42, &chat, 2, 1).await?.is_empty());
    assert!(db.list_conversations(42, Some(&chat), 1).await?.is_empty());
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}
#[tokio::test]
async fn wrong_uid_cannot_access_and_caps_apply() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let m = MessageId::parse("m")?;
    db.create_conversation(42, &chat, 100).await?;
    assert!(db.create_conversation(43, &chat, 100).await.is_err());
    assert!(db.append_message(43, &chat, &m, MessageRole::User, "x", 100).await.is_err());
    assert!(db.delete_conversation(43, &chat, 100).await.is_err());
    assert!(db.read_messages(43, &chat, 0, 1).await?.is_empty());
    assert!(db.list_conversations(43, None, 1).await?.is_empty());
    assert!(db.append_message(42, &chat, &m, MessageRole::User, &"é".repeat(MAX_MESSAGE_BYTES/2+1), 100).await.is_err());
    assert!(db.read_messages(42, &chat, 0, 17).await.is_err());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn deletion_keeps_tombstone_and_blocks_unencrypted_snapshots() -> TestResult {
    let dir = private_dir()?;
    let copies = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let m = MessageId::parse("m")?;
    db.create_conversation(42, &chat, 100).await?;
    db.append_message(42, &chat, &m, MessageRole::User, "fixture", 101).await?;
    let copy = copies.path().join("snapshot.sqlite3");
    assert!(matches!(db.backup(&copy).await, Err(StoreError::HistorySnapshotBlocked)));
    db.delete_conversation(42, &chat, 90).await?;
    assert!(db.read_messages(42, &chat, 0, 1).await?.is_empty());
    assert!(db.list_conversations(42, None, 1).await?.is_empty());
    assert!(db.create_conversation(42, &chat, 120).await.is_err());
    assert!(db.append_message(42, &chat, &m, MessageRole::User, "retry", 120).await.is_err());
    assert!(matches!(db.backup(&copy).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!copy.exists());
    db.close().await;
    let target = private_dir()?;
    assert!(matches!(restore_new(&dir.path().join("state.sqlite3"), target.path()).await, Err(StoreError::HistorySnapshotBlocked)));
    assert!(!target.path().join("state.sqlite3").exists());
    Ok(())
}
#[tokio::test]
async fn explicit_v5_upgrade_preserves_preferences_and_jobs() -> TestResult {
    let dir = private_dir()?;
    let pool = SqlitePoolOptions::new().max_connections(1).connect_with(
        SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")).create_if_missing(true),
    ).await?;
    for migration in [include_str!("../migrations/0001_initial.sql"), include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"), include_str!("../migrations/0004_replay_grants.sql"),
        include_str!("../migrations/0005_maintenance_jobs.sql")] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("UPDATE product_preference SET autostart_requested=1").execute(&pool).await?;
    sqlx::query("PRAGMA user_version=5").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::UnsupportedSchema(5))));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.status().await?.schema_version, 12);
    assert!(db.product_preferences().await?.autostart_requested);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn reviewed_batch_is_atomic_scoped_and_persists_after_reopen() -> TestResult {
    use ai_domain::SessionId;
    use ai_persistence::ImportMessage;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("native")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_session(42, &session, &chat, 100).await?;
    let rows = [
        ImportMessage { id: MessageId::parse("codex-a")?, role: MessageRole::User, body: "Hola".into(), created_ms: 101 },
        ImportMessage { id: MessageId::parse("codex-b")?, role: MessageRole::Assistant, body: "Respuesta".into(), created_ms: 102 },
    ];
    assert!(db.import_reviewed_messages(43, &owner, &chat, &session, 0, &rows).await.is_err());
    assert!(db.import_reviewed_messages(42, &OwnerId::parse("foreign")?, &chat, &session, 0, &rows).await.is_err());
    assert!(db.import_reviewed_messages(42, &owner, &chat, &SessionId::parse("foreign")?, 0, &rows).await.is_err());
    assert_eq!(db.import_reviewed_messages(42, &owner, &chat, &session, 0, &rows).await?, 2);
    assert!(db.import_reviewed_messages(42, &owner, &chat, &session, 0, &rows).await.is_err());
    let partial = [
        ImportMessage { id: MessageId::parse("codex-new")?, role: MessageRole::User, body: "new".into(), created_ms: 103 },
        ImportMessage { id: MessageId::parse("codex-b")?, role: MessageRole::Assistant, body: "conflict".into(), created_ms: 104 },
    ];
    assert!(db.import_reviewed_messages(42, &owner, &chat, &session, 2, &partial).await.is_err());
    db.close_session(42, &session, 200).await?;
    assert!(db.import_reviewed_messages(42, &owner, &chat, &session, 2, &partial[..1]).await.is_err());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let saved = db.read_messages(42, &chat, 0, 16).await?;
    assert_eq!(saved.len(), 2);
    assert_eq!(saved[0].body, "Hola");
    assert_eq!(saved[1].body, "Respuesta");
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn provider_completion_and_messages_commit_together_and_reject_wrong_owner_or_replay() -> TestResult {
    use ai_domain::{CorrelationId, Origin, RunEvent, RunEventInput, RunId, RunState, SessionId, Version};
    use ai_persistence::ImportMessage;
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let chat = ConversationId::parse("chat")?;
    let other_chat = ConversationId::parse("other")?;
    let session = SessionId::parse("native")?;
    let run = RunId::parse("run")?;
    let correlation = CorrelationId::parse("corr")?;
    db.bind_local_owner(42, &owner).await?;
    assert!(db.local_owner_matches(42, &owner).await?);
    assert!(!db.local_owner_matches(43, &owner).await?);
    assert!(!db.local_owner_matches(42, &OwnerId::parse("bob")?).await?);
    db.create_conversation(42, &chat, 100).await?;
    db.create_conversation(42, &other_chat, 100).await?;
    db.create_session(42, &session, &chat, 100).await?;
    let event = |sequence, state, timestamp_ms| RunEvent::new(RunEventInput {
        run: run.clone(), owner: owner.clone(), correlation: correlation.clone(),
        version: Version::V1, sequence, created_ms: 100, timestamp_ms,
        origin: Origin::ExternalProvider, state,
    });
    let queued = event(1, RunState::Queued, 100)?;
    db.append_session_start(42, &session, &queued).await?;
    assert!(db.provider_run_ready(42, &owner, &run, &session, &chat).await?);
    assert!(!db.provider_run_ready(42, &owner, &run, &session, &other_chat).await?);
    db.append_event(&event(2, RunState::Preparing, 101)?).await?;
    assert!(!db.provider_run_ready(42, &owner, &run, &session, &chat).await?);
    let prior = MessageId::parse("existing")?;
    db.append_message(42, &chat, &prior, MessageRole::User, "prompt", 101).await?;
    let done = event(3, RunState::Completed, 102)?;
    let bad = [
        ImportMessage { id: MessageId::parse("fresh")?, role: MessageRole::Assistant, body: "first".into(), created_ms: 102 },
        ImportMessage { id: prior, role: MessageRole::Assistant, body: "duplicate".into(), created_ms: 102 },
    ];
    assert!(db.complete_provider_run(42, &session, &chat, &done, &bad).await.is_err());
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 2);
    assert_eq!(db.read_messages(42, &chat, 0, 16).await?.len(), 1);
    let good = [ImportMessage { id: MessageId::parse("fresh")?, role: MessageRole::Assistant, body: "answer".into(), created_ms: 102 }];
    assert!(db.complete_provider_run(43, &session, &chat, &done, &good).await.is_err());
    assert!(db.complete_provider_run(42, &session, &other_chat, &done, &good).await.is_err());
    db.complete_provider_run(42, &session, &chat, &done, &good).await?;
    assert!(db.complete_provider_run(42, &session, &chat, &done, &good).await.is_err());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let history = db.read_messages(42, &chat, 0, 16).await?;
    assert_eq!(history.len(), 2);
    assert_eq!(history[1].body, "answer");
    assert_eq!(db.events_after(&owner, &run, 0, 10).await?.len(), 3);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn provider_prompt_and_queued_binding_are_atomic_and_immutable() -> TestResult {
    use ai_domain::{CorrelationId, Origin, RunEvent, RunEventInput, RunId, RunState, SessionId, Version};
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let chat = ConversationId::parse("chat")?;
    let other = ConversationId::parse("other")?;
    let session = SessionId::parse("native")?;
    let run = RunId::parse("provider-run")?;
    db.bind_local_owner(42, &owner).await?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_conversation(42, &other, 100).await?;
    db.create_session(42, &session, &chat, 100).await?;
    let queued = RunEvent::new(RunEventInput { run: run.clone(), owner: owner.clone(),
        correlation: CorrelationId::parse("corr")?, version: Version::V1, sequence: 1,
        created_ms: 101, timestamp_ms: 101, origin: Origin::ExternalProvider, state: RunState::Queued })?;
    assert!(db.append_provider_start(42, &session, &other, &queued, "prompt").await.is_err());
    assert!(db.append_provider_start(43, &session, &chat, &queued, "prompt").await.is_err());
    assert!(db.events_after(&owner, &run, 0, 10).await?.is_empty());
    assert!(db.read_messages(42, &chat, 0, 16).await?.is_empty());
    db.append_provider_start(42, &session, &chat, &queued, "prompt").await?;
    assert!(db.provider_prompt_matches(42, &owner, &run, &session, &chat, "prompt").await?);
    assert!(!db.provider_prompt_matches(42, &owner, &run, &session, &chat, "changed").await?);
    assert!(!db.provider_prompt_matches(43, &owner, &run, &session, &chat, "prompt").await?);
    assert!(db.append_provider_start(42, &session, &chat, &queued, "changed").await.is_err());
    assert_eq!(db.read_messages(42, &chat, 0, 16).await?.len(), 1);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn checked_provider_start_rejects_changed_transcript_without_partial_run()->TestResult{
    use ai_domain::{CorrelationId,Origin,RunEvent,RunEventInput,RunId,RunState,SessionId,Version};
    use ai_persistence::ProviderPrincipal;
    let dir=private_dir()?;
    let mut db=Instance::initialize(dir.path()).await?;
    let owner=OwnerId::parse("alice")?;let chat=ConversationId::parse("chat")?;
    let session=SessionId::parse("session")?;let run=RunId::parse("next")?;
    db.bind_local_owner(42,&owner).await?;
    db.create_conversation(42,&chat,100).await?;db.create_session(42,&session,&chat,100).await?;
    db.append_message(42,&chat,&MessageId::parse("prior")?,MessageRole::User,"prior",101).await?;
    let old=db.provider_transcript(ProviderPrincipal::Linux(42),&owner,&chat).await?;
    assert_eq!(old.tail,1);assert_eq!(old.fingerprints.len(),1);
    assert!(db.provider_transcript(ProviderPrincipal::Linux(43),&owner,&chat).await.is_err());
    db.append_message(42,&chat,&MessageId::parse("answer")?,MessageRole::Assistant,"answer",102).await?;
    let queued=RunEvent::new(RunEventInput{run:run.clone(),owner:owner.clone(),
        correlation:CorrelationId::parse("corr")?,version:Version::V1,sequence:1,
        created_ms:103,timestamp_ms:103,origin:Origin::ExternalProvider,state:RunState::Queued})?;
    assert!(db.append_provider_start_checked(ProviderPrincipal::Linux(42),&session,&chat,&queued,"next",&old).await.is_err());
    assert!(db.events_after(&owner,&run,0,10).await?.is_empty());
    assert_eq!(db.read_messages(42,&chat,0,16).await?.len(),2);
    let mut fresh=db.provider_transcript(ProviderPrincipal::Linux(42),&owner,&chat).await?;
    fresh.fingerprints.swap(0,1);
    assert!(db.append_provider_start_checked(ProviderPrincipal::Linux(42),&session,&chat,&queued,"next",&fresh).await.is_err());
    fresh.fingerprints.swap(0,1);
    db.append_provider_start_checked(ProviderPrincipal::Linux(42),&session,&chat,&queued,"next",&fresh).await?;
    assert_eq!(db.events_after(&owner,&run,0,10).await?.len(),1);
    assert_eq!(db.read_messages(42,&chat,0,16).await?.len(),3);
    db.close().await;Ok(())
}

#[tokio::test]
async fn checked_provider_completion_never_appends_over_changed_prefix()->TestResult{
    use ai_domain::{CorrelationId,Origin,RunEvent,RunEventInput,RunId,RunState,SessionId,Version};
    use ai_persistence::{ImportMessage,ProviderPrincipal};
    let dir=private_dir()?;
    let mut db=Instance::initialize(dir.path()).await?;
    let owner=OwnerId::parse("alice")?;let chat=ConversationId::parse("chat")?;
    let session=SessionId::parse("session")?;let run=RunId::parse("run")?;
    db.bind_local_owner(42,&owner).await?;
    db.create_conversation(42,&chat,100).await?;db.create_session(42,&session,&chat,100).await?;
    let event=|sequence,state,timestamp_ms|RunEvent::new(RunEventInput{
        run:run.clone(),owner:owner.clone(),correlation:CorrelationId::parse("corr").unwrap(),
        version:Version::V1,sequence,created_ms:101,timestamp_ms,origin:Origin::ExternalProvider,state});
    db.append_provider_start(42,&session,&chat,&event(1,RunState::Queued,101)?,"prompt").await?;
    let prefix=db.provider_queued_transcript(ProviderPrincipal::Linux(42),&owner,&run,&session,&chat,"prompt")
        .await?.expect("queued prefix");
    db.append_event(&event(2,RunState::Preparing,102)?).await?;
    let messages=[ImportMessage{id:MessageId::parse("reply")?,role:MessageRole::Assistant,body:"answer".into(),created_ms:104}];
    let done=event(3,RunState::Completed,104)?;
    let mut wrong=ai_persistence::ProviderTranscript{tail:prefix.tail,fingerprints:prefix.fingerprints.clone()};
    wrong.fingerprints[0]=[99;32];
    assert!(db.complete_provider_run_checked(ProviderPrincipal::Linux(42),&session,&chat,&done,&messages,&wrong).await.is_err());
    assert_eq!(db.events_after(&owner,&run,0,10).await?.len(),2);
    db.append_message(42,&chat,&MessageId::parse("other")?,MessageRole::User,"prompt",103).await?;
    assert!(db.complete_provider_run_checked(ProviderPrincipal::Linux(42),&session,&chat,&done,&messages,&prefix).await.is_err());
    let current=db.provider_transcript(ProviderPrincipal::Linux(42),&owner,&chat).await?;
    // Even an accurate current snapshot cannot authorize completing
    // this run against a different prompt at the tail.
    assert!(db.complete_provider_run_checked(ProviderPrincipal::Linux(42),&session,&chat,&done,&messages,&current).await.is_err());
    assert_eq!(db.events_after(&owner,&run,0,10).await?.len(),2);
    assert_eq!(db.read_messages(42,&chat,0,16).await?.len(),2);
    db.close().await;Ok(())
}
