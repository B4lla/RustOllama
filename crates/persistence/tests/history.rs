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
async fn named_chat_and_exact_message_retry_survive_reopen() -> TestResult {
    let dir = private_dir()?;
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let msg = MessageId::parse("m1")?;
    assert!(
        db.create_named_conversation(42, &chat, " bad ", 100)
            .await
            .is_err()
    );
    assert!(
        db.create_named_conversation(43, &chat, "Otro usuario", 100)
            .await
            .is_err()
    );
    assert!(db.list_conversations(42, None, 1).await?.is_empty());
    db.create_named_conversation(42, &chat, "Primer título", 100)
        .await?;
    assert!(
        db.create_named_conversation(42, &chat, "No sustituir", 101)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_conversations(42, None, 1).await?[0]
            .title
            .as_deref(),
        Some("Primer título")
    );
    assert!(
        db.rename_conversation(43, &chat, "Sin acceso")
            .await
            .is_err()
    );
    db.rename_conversation(42, &chat, "Notas del proyecto")
        .await?;
    assert_eq!(
        db.append_message(42, &chat, &msg, MessageRole::User, "Hola", 101)
            .await?,
        1
    );
    db.close().await;

    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.list_conversations(42, None, 1).await?[0]
            .title
            .as_deref(),
        Some("Notas del proyecto")
    );
    assert!(
        db.append_message(43, &chat, &msg, MessageRole::User, "Hola", 102)
            .await
            .is_err()
    );
    assert!(
        db.append_message(42, &chat, &msg, MessageRole::Assistant, "Hola", 102)
            .await
            .is_err()
    );
    assert!(
        db.append_message(42, &chat, &msg, MessageRole::User, "Distinto", 102)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_message(42, &chat, &msg, MessageRole::User, "Hola", 103)
            .await?,
        1
    );
    let next = MessageId::parse("m2")?;
    assert_eq!(
        db.append_message(42, &chat, &next, MessageRole::Assistant, "Adiós", 104)
            .await?,
        2
    );
    let messages = db.read_messages(42, &chat, 0, 16).await?;
    assert_eq!(messages.len(), 2);
    assert_eq!(
        (messages[0].created_ms, messages[0].body.as_str()),
        (101, "Hola")
    );
    db.delete_conversation(42, &chat, 105).await?;
    assert!(
        db.rename_conversation(42, &chat, "No resucitar")
            .await
            .is_err()
    );
    assert!(
        db.append_message(42, &chat, &msg, MessageRole::User, "Hola", 105)
            .await
            .is_err()
    );
    assert!(db.read_messages(42, &chat, 0, 1).await?.is_empty());
    assert!(db.list_conversations(42, None, 1).await?.is_empty());
    db.close().await;

    // Check deletion physically removed the SQLite rows (not a secure erasure claim).
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")))
        .await?;
    let counts: (i64, i64, i64) = sqlx::query_as(
        "SELECT (SELECT count(*) FROM conversation WHERE deleted_ms IS NOT NULL),
                (SELECT count(*) FROM conversation_title),
                (SELECT count(*) FROM conversation_message)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(counts, (1, 0, 0));
    pool.close().await;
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
async fn named_create_rolls_back_if_writing_the_title_fails() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(SqliteConnectOptions::new().filename(dir.path().join("state.sqlite3")))
        .await?;
    sqlx::raw_sql(
        "CREATE TRIGGER reject_test_title BEFORE INSERT ON conversation_title
         BEGIN SELECT RAISE(ABORT,'test failure'); END;",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    let mut db = Instance::open(dir.path()).await?;
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    assert!(
        db.create_named_conversation(42, &chat, "Pending title", 100)
            .await
            .is_err()
    );
    assert!(db.list_conversations(42, None, 16).await?.is_empty());
    db.create_conversation(42, &chat, 101).await?;
    db.close().await;
    Ok(())
}
