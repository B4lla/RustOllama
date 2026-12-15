#![allow(clippy::unwrap_used)]
use ai_domain::{OwnerId, WorkspaceId, ConversationId};
use ai_tool_broker::{Scope, connectors::{Manifest, Transport, Error, preferences::{Store, MIGRATION_CANDIDATE}}};
use sqlx::{Connection, SqliteConnection};

fn scope(work: &str) -> Scope {
    Scope { owner: OwnerId::parse("owner").unwrap(), workspace: WorkspaceId::parse(work).unwrap(),
        project: None, conversation: Some(ConversationId::parse("chat").unwrap()) }
}
fn manifest(name: &str, hash: u8) -> Manifest {
    Manifest { connector: name.into(), version: "v1".into(), manifest_sha256: [hash;32], transport: Transport::RemoteHttp }
}
#[tokio::test]
async fn durable_cas_scope_and_review() {
    let mut db = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(MIGRATION_CANDIDATE).execute(&mut db).await.unwrap();
    let a = Store::new(&scope("a")); let b = Store::new(&scope("b"));
    assert_eq!(a.load(&mut db).await, Err(Error::Missing));
    a.provision(&mut db).await.unwrap(); b.provision(&mut db).await.unwrap();
    let m = manifest("stripe", 1); let n = manifest("neon", 2);
    assert_eq!(a.replace(&mut db, 0, &[m.clone(),n.clone()]).await, Ok(1));
    assert_eq!(a.replace(&mut db, 0, &[]).await, Err(Error::Stale));
    assert_eq!(a.replace(&mut db, 1, &[m.clone(),m.clone()]).await, Err(Error::Duplicate));
    let saved = a.load(&mut db).await.unwrap();
    assert_eq!(saved.manifests, vec![n.clone(),m.clone()]);
    assert_eq!(saved.reviewed_preview(&[m.clone(),n.clone()]), Ok(vec![n,m.clone()]));
    assert_eq!(saved.reviewed_preview(&[manifest("stripe", 9)]), Err(Error::Denied));
    assert!(b.load(&mut db).await.unwrap().manifests.is_empty());
    assert!(sqlx::query("INSERT OR REPLACE INTO marketplace_preferences_v1 VALUES('owner','a',0,'[]')")
        .execute(&mut db).await.is_err());
    assert_eq!(a.load(&mut db).await.unwrap().revision, 1);
    assert_eq!(a.replace(&mut db, 1, &[]).await, Ok(2));
}
