#![cfg(feature = "skill-studio-storage")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_agent_core::skills::{
    Activation, Error, SkillMode,
    library::{
        commands::Definition,
        store::{Store, StoreError},
    },
    studio::{Package, review_package},
};
use ai_domain::{ConversationId, OwnerId, ProjectId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions, SqliteSynchronous},
};

const SOURCE: &str = "---\nname: fixture\ndescription: Review tests\n---\n# Review\n";
const EDIT: &str = "---\nname: fixture\ndescription: Review code\n---\n# Edit\n";
fn scope(project: bool, chat: bool) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("workspace").unwrap(),
        project: project.then(|| ProjectId::parse("project").unwrap()),
        conversation: chat.then(|| ConversationId::parse("chat").unwrap()),
    }
}
fn reviewed(source: &str) -> String {
    review_package(&Package {
        directory_name: "fixture",
        origin: "local",
        source,
        resources: &[],
    })
    .unwrap()
    .review_sha256
}
fn member(s: &Scope) -> bool {
    s.owner == scope(false, false).owner && s.workspace == scope(false, false).workspace
}
fn definition(hash: &str) -> Definition {
    Definition {
        name: "review".into(),
        aliases: vec!["rv".into()],
        description: "Review".into(),
        skill: "fixture".into(),
        review_sha256: hash.into(),
    }
}
async fn pool(path: &std::path::Path) -> SqlitePool {
    SqlitePoolOptions::new()
        .max_connections(2)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(path)
                .create_if_missing(true)
                .synchronous(SqliteSynchronous::Full),
        )
        .await
        .unwrap()
}
#[tokio::test]
async fn durable_crud_assignment_and_command_reopen() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("skills.sqlite");
    let db = pool(&path).await;
    let (store, initial) = Store::install(db.clone(), scope(false, false), member)
        .await
        .unwrap();
    let hash = reviewed(SOURCE);
    let chat = scope(true, true);
    let (saved, ()) = store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)?;
            e.assign(&scope(true, false), "fixture", &hash, SkillMode::Manual)?;
            e.put_command(definition(&hash))
        })
        .await
        .unwrap();
    assert_eq!(saved.version().generation(), 1);
    drop(store);
    db.close().await;
    let db = pool(&path).await;
    let (store, recovered) = Store::open(db.clone(), scope(false, false), member)
        .await
        .unwrap();
    assert_eq!(saved.version(), recovered.version());
    let invocation = recovered
        .commands()
        .invoke(recovered.library(), &chat, "/rv literal")
        .unwrap();
    assert_eq!(
        recovered
            .library()
            .materialize(&chat, &invocation.selection, Activation::Manual),
        Ok("# Review\n")
    );
    let (next, ()) = store
        .update(recovered.version(), member, |e| {
            e.assign(&chat, "fixture", &hash, SkillMode::Off)
        })
        .await
        .unwrap();
    assert!(
        next.commands()
            .available(next.library(), &chat)
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn atomic_batch_rolls_back_on_error_and_cas_rejects_stale_writer() {
    let temp = tempfile::tempdir().unwrap();
    let db = pool(&temp.path().join("skills.sqlite")).await;
    let (store, initial) = Store::install(db.clone(), scope(false, false), member)
        .await
        .unwrap();
    let (other, stale) = Store::open(db, scope(false, false), member).await.unwrap();
    let hash = reviewed(SOURCE);
    let failed = store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)?;
            Err::<(), _>(Error::Invalid)
        })
        .await;
    assert!(matches!(failed, Err(StoreError::Skill(Error::Invalid))));
    assert_eq!(
        store
            .load(member)
            .await
            .unwrap()
            .library()
            .reviews()
            .count(),
        0
    );
    store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)
        })
        .await
        .unwrap();
    assert!(matches!(
        other.update(stale.version(), member, |_| Ok(())).await,
        Err(StoreError::Conflict)
    ));
}
#[tokio::test]
async fn deletion_and_identical_reimport_never_revive_commands() {
    let temp = tempfile::tempdir().unwrap();
    let db = pool(&temp.path().join("skills.sqlite")).await;
    let (store, initial) = Store::install(db, scope(false, false), member)
        .await
        .unwrap();
    let hash = reviewed(SOURCE);
    let chat = scope(true, true);
    let (saved, ()) = store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)?;
            e.assign(&chat, "fixture", &hash, SkillMode::Manual)?;
            e.put_command(definition(&hash))
        })
        .await
        .unwrap();
    let (next, ()) = store
        .update(saved.version(), member, |e| {
            e.delete("fixture", &hash)?;
            e.create("fixture", "local", SOURCE, &hash)?;
            e.assign(&chat, "fixture", &hash, SkillMode::Manual)
        })
        .await
        .unwrap();
    assert!(
        next.commands()
            .available(next.library(), &chat)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .load(member)
            .await
            .unwrap()
            .commands()
            .available(next.library(), &chat)
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn edit_and_export_roundtrip_revokes_links() {
    let temp = tempfile::tempdir().unwrap();
    let db = pool(&temp.path().join("skills.sqlite")).await;
    let (store, initial) = Store::install(db, scope(false, false), member)
        .await
        .unwrap();
    let hash = reviewed(SOURCE);
    let chat = scope(true, true);
    let (saved, ()) = store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)?;
            e.assign(&chat, "fixture", &hash, SkillMode::Auto)?;
            e.put_command(definition(&hash))
        })
        .await
        .unwrap();
    let mut package = saved
        .library()
        .export(saved.library().revision(), "fixture", &hash)
        .unwrap();
    package.source = EDIT.into();
    let edited = reviewed(EDIT);
    let (next, ()) = store
        .update(saved.version(), member, |e| {
            e.edit(&hash, &package, &edited)
        })
        .await
        .unwrap();
    assert_eq!(
        next.library().effective_mode(&chat, "fixture"),
        Ok(SkillMode::Off)
    );
    let (next, ()) = store
        .update(next.version(), member, |e| {
            e.assign(&chat, "fixture", &edited, SkillMode::Auto)
        })
        .await
        .unwrap();
    assert!(
        next.commands()
            .available(next.library(), &chat)
            .unwrap()
            .is_empty()
    );
}
#[tokio::test]
async fn membership_and_integrity_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let db = pool(&temp.path().join("skills.sqlite")).await;
    let (store, initial) = Store::install(db.clone(), scope(false, false), member)
        .await
        .unwrap();
    let hash = reviewed(SOURCE);
    store
        .update(initial.version(), member, |e| {
            e.create("fixture", "local", SOURCE, &hash)?;
            e.assign(&scope(true, true), "fixture", &hash, SkillMode::Auto)
        })
        .await
        .unwrap();
    assert!(matches!(
        store.load(|s| s.conversation.is_none()).await,
        Err(StoreError::Skill(Error::Unavailable))
    ));
    sqlx::query("UPDATE skill_state SET command_bytes = X'7B7D'")
        .execute(&db)
        .await
        .unwrap();
    assert!(matches!(
        store.load(member).await,
        Err(StoreError::Integrity)
    ));
}
#[tokio::test]
async fn install_is_explicit_and_workspace_rows_are_isolated() {
    let temp = tempfile::tempdir().unwrap();
    let db = pool(&temp.path().join("skills.sqlite")).await;
    Store::install(db.clone(), scope(false, false), member)
        .await
        .unwrap();
    assert!(matches!(
        Store::install(db.clone(), scope(false, false), member).await,
        Err(StoreError::AlreadyExists)
    ));
    let mut other = scope(false, false);
    other.workspace = WorkspaceId::parse("another").unwrap();
    assert!(matches!(
        Store::open(db.clone(), other.clone(), |_| true).await,
        Err(StoreError::Missing)
    ));
    let (store, empty) = Store::install(db, other, |_| true).await.unwrap();
    assert_eq!(empty.library().reviews().count(), 0);
    assert!(matches!(
        store.load(member).await,
        Err(StoreError::Skill(Error::Unavailable))
    ));
}
