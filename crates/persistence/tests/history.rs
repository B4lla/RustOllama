use ai_domain::{ConversationId, MessageId, OwnerId};
use ai_persistence::{Instance, MAX_MESSAGE_BYTES, MessageRole, StoreError, restore_new};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::error::Error;
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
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
    assert_eq!(
        db.append_message(42, &chat, &first, MessageRole::User, "Hola", 101)
            .await?,
        1
    );
    assert!(
        db.append_message(42, &chat, &first, MessageRole::User, "duplicate", 102)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_message(42, &chat, &second, MessageRole::Assistant, "Adiós", 90)
            .await?,
        2
    );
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
    assert!(
        db.append_message(43, &chat, &m, MessageRole::User, "x", 100)
            .await
            .is_err()
    );
    assert!(db.delete_conversation(43, &chat, 100).await.is_err());
    assert!(db.read_messages(43, &chat, 0, 1).await?.is_empty());
    assert!(db.list_conversations(43, None, 1).await?.is_empty());
    assert!(
        db.append_message(
            42,
            &chat,
            &m,
            MessageRole::User,
            &"é".repeat(MAX_MESSAGE_BYTES / 2 + 1),
            100
        )
        .await
        .is_err()
    );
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
    db.append_message(42, &chat, &m, MessageRole::User, "fixture", 101)
        .await?;
    let copy = copies.path().join("snapshot.sqlite3");
    assert!(matches!(
        db.backup(&copy).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    db.delete_conversation(42, &chat, 90).await?;
    assert!(db.read_messages(42, &chat, 0, 1).await?.is_empty());
    assert!(db.list_conversations(42, None, 1).await?.is_empty());
    assert!(db.create_conversation(42, &chat, 120).await.is_err());
    assert!(
        db.append_message(42, &chat, &m, MessageRole::User, "retry", 120)
            .await
            .is_err()
    );
    assert!(matches!(
        db.backup(&copy).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!copy.exists());
    db.close().await;
    let target = private_dir()?;
    assert!(matches!(
        restore_new(&dir.path().join("state.sqlite3"), target.path()).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    assert!(!target.path().join("state.sqlite3").exists());
    Ok(())
}
#[tokio::test]
async fn explicit_v5_upgrade_preserves_preferences_and_jobs() -> TestResult {
    let dir = private_dir()?;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .create_if_missing(true),
        )
        .await?;
    for migration in [
        include_str!("../migrations/0001_initial.sql"),
        include_str!("../migrations/0002_product_policy.sql"),
        include_str!("../migrations/0003_local_owner.sql"),
        include_str!("../migrations/0004_replay_grants.sql"),
        include_str!("../migrations/0005_maintenance_jobs.sql"),
    ] {
        sqlx::raw_sql(migration).execute(&pool).await?;
    }
    sqlx::query("UPDATE product_preference SET autostart_requested=1")
        .execute(&pool)
        .await?;
    sqlx::query("PRAGMA user_version=5").execute(&pool).await?;
    pool.close().await;
    assert!(matches!(
        Instance::open(dir.path()).await,
        Err(StoreError::UnsupportedSchema(5))
    ));
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.status().await?.schema_version,
        ai_persistence::CURRENT_SCHEMA_VERSION
    );
    assert!(db.product_preferences().await?.autostart_requested);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn selected_message_is_exact_owner_bound_and_byte_limited() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let other = ConversationId::parse("other")?;
    db.create_conversation(42, &chat, 100).await?;
    db.create_conversation(42, &other, 100).await?;
    for (id, body) in [("first", "éé"), ("second", "different")] {
        db.append_message(
            42,
            &chat,
            &MessageId::parse(id)?,
            MessageRole::User,
            body,
            101,
        )
        .await?;
    }
    let first = db.read_selected_message(42, &chat, 1, 4).await?;
    assert_eq!(first.sequence, 1);
    assert_eq!(first.body, "éé");
    for (uid, chat, seq, limit) in [
        (42, &chat, 1, 3),
        (43, &chat, 1, 4),
        (42, &other, 1, 10),
        (42, &chat, 3, 10),
    ] {
        assert!(matches!(
            db.read_selected_message(uid, chat, seq, limit).await,
            Err(StoreError::HistoryUnavailable)
        ));
    }
    db.delete_conversation(42, &chat, 102).await?;
    assert!(matches!(
        db.read_selected_message(42, &chat, 1, 4).await,
        Err(StoreError::HistoryUnavailable)
    ));
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn named_conversations_are_atomic_owner_scoped_and_deleted_with_content() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let c = ConversationId::parse("chat")?;
    let other = ConversationId::parse("other")?;
    assert!(matches!(
        db.create_named_conversation(42, &c, "bad\nname", 1).await,
        Err(StoreError::InvalidConversationTitle)
    ));
    assert!(db.list_conversations(42, None, 16).await?.is_empty());
    assert!(
        db.create_named_conversation(43, &c, "foreign", 1)
            .await
            .is_err()
    );
    db.create_named_conversation(42, &c, "Primer chat", 1)
        .await?;
    db.create_conversation(42, &other, 2).await?;
    assert!(
        db.create_named_conversation(42, &c, "duplicate", 3)
            .await
            .is_err()
    );
    assert!(db.rename_conversation(43, &c, "foreign").await.is_err());
    db.rename_conversation(42, &c, "Conversación de IA").await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let rows = db.list_conversations(42, None, 16).await?;
    assert_eq!(rows[0].title.as_deref(), Some("Conversación de IA"));
    assert_eq!(rows[1].title, None);
    db.delete_conversation(42, &c, 4).await?;
    assert!(db.rename_conversation(42, &c, "resurrect").await.is_err());
    db.close().await;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")))
        .await?;
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM conversation_title")
        .fetch_one(&pool)
        .await?;
    assert_eq!(count, 0);
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn message_exact_retry_returns_original_sequence_without_mutation() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let c = ConversationId::parse("chat")?;
    let m = MessageId::parse("m")?;
    db.create_conversation(42, &c, 10).await?;
    assert_eq!(
        db.append_message(42, &c, &m, MessageRole::User, "same", 11)
            .await?,
        1
    );
    assert_eq!(
        db.append_message(42, &c, &m, MessageRole::User, "same", 999)
            .await?,
        1
    );
    assert!(
        db.append_message(42, &c, &m, MessageRole::Assistant, "same", 999)
            .await
            .is_err()
    );
    assert!(
        db.append_message(42, &c, &m, MessageRole::User, "changed", 999)
            .await
            .is_err()
    );
    assert!(
        db.append_message(43, &c, &m, MessageRole::User, "same", 999)
            .await
            .is_err()
    );
    let rows = db.read_messages(42, &c, 0, 16).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].created_ms, 11);
    db.delete_conversation(42, &c, 12).await?;
    assert!(
        db.append_message(42, &c, &m, MessageRole::User, "same", 999)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
