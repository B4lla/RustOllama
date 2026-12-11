#![cfg(feature = "journal-lab")]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use ai_context_engine::retrieval::{Label, SourceRef, content_hash};
use ai_context_engine::{Scope, attachment_journal as j, attachment_lifecycle as life};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use sqlx::{Connection, SqliteConnection, sqlite::SqliteConnectOptions};
fn scope(name: &str) -> Scope {
    Scope {
        owner: OwnerId::parse("owner").unwrap(),
        workspace: WorkspaceId::parse("ws").unwrap(),
        project: None,
        conversation: ConversationId::parse(name).unwrap(),
    }
}
fn source(name: &str, text: &str) -> SourceRef {
    SourceRef {
        label: Label::parse(name).unwrap(),
        hash: content_hash(text.as_bytes()),
    }
}
async fn connect(dir: &tempfile::TempDir, create: bool) -> SqliteConnection {
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(dir.path().join("withdrawal.sqlite"))
            .create_if_missing(create),
    )
    .await
    .unwrap()
}
#[tokio::test]
async fn reopen_recovers_pending_and_never_resurrects_old_hashes() {
    let dir = tempfile::tempdir().unwrap();
    let s = scope("chat");
    let a = source("a.txt", "old");
    let b = source("a.txt", "new");
    let mut x = j::Journal::create(connect(&dir, true).await, s.clone(), 8)
        .await
        .unwrap();
    let (r, t) = x.revoke(&s, 0, &a, true).await.unwrap();
    assert_eq!(r, 1);
    assert_eq!(x.check_source(&s, r, &a, true).await, Err(j::Error::Denied));
    assert_eq!(
        x.check_source(&s, r, &b, true).await,
        Err(j::Error::Pending)
    );
    let r = x
        .acknowledge(&s, r, &t, j::Step::Index, [1; 32])
        .await
        .unwrap();
    x.close().await.unwrap();
    let mut x = j::Journal::open(connect(&dir, false).await, s.clone(), 8, r)
        .await
        .unwrap();
    assert_eq!(x.pending(&s, r).await.unwrap(), vec![t.clone()]);
    assert_eq!(x.progress(&s, r, &t).await.unwrap().index, Some([1; 32]));
    let r = x
        .acknowledge(&s, r, &t, j::Step::Context, [2; 32])
        .await
        .unwrap();
    let r = x
        .acknowledge(&s, r, &t, j::Step::CasReference, [3; 32])
        .await
        .unwrap();
    assert!(x.progress(&s, r, &t).await.unwrap().complete());
    assert!(x.pending(&s, r).await.unwrap().is_empty());
    assert_eq!(x.check_source(&s, r, &b, true).await, Ok(()));
    let (r, t2) = x.revoke(&s, r, &b, true).await.unwrap();
    assert_ne!(t.sequence(), t2.sequence());
    assert_eq!(x.check_source(&s, r, &a, true).await, Err(j::Error::Denied));
    x.close().await.unwrap();
}
#[tokio::test]
async fn wrong_scope_old_backup_and_in_memory_database_fail_closed() {
    let dir = tempfile::tempdir().unwrap();
    let s = scope("chat");
    let other = scope("other");
    let x = j::Journal::create(connect(&dir, true).await, s.clone(), 8)
        .await
        .unwrap();
    x.close().await.unwrap();
    assert_eq!(
        j::Journal::open(connect(&dir, false).await, other, 8, 0)
            .await
            .err(),
        Some(j::Error::Denied)
    );
    assert_eq!(
        j::Journal::open(connect(&dir, false).await, s.clone(), 8, 1)
            .await
            .err(),
        Some(j::Error::Stale)
    );
    assert_eq!(
        j::Journal::create(connect(&dir, false).await, s.clone(), 8)
            .await
            .err(),
        Some(j::Error::Invalid)
    );
    let mem = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    assert_eq!(
        j::Journal::create(mem, s, 8).await.err(),
        Some(j::Error::Integrity)
    );
}
#[tokio::test]
async fn exact_step_receipts_are_idempotent_and_revision_bound() {
    let dir = tempfile::tempdir().unwrap();
    let s = scope("chat");
    let a = source("a.txt", "a");
    let mut x = j::Journal::create(connect(&dir, true).await, s.clone(), 8)
        .await
        .unwrap();
    assert_eq!(
        x.revoke(&s, 0, &a, false).await.err(),
        Some(j::Error::Denied)
    );
    let (r, t) = x.revoke(&s, 0, &a, true).await.unwrap();
    assert_eq!(x.revoke(&s, r, &a, true).await.unwrap(), (r, t.clone()));
    assert_eq!(
        x.acknowledge(&s, r, &t, j::Step::Index, [0; 32]).await,
        Err(j::Error::Invalid)
    );
    let r = x
        .acknowledge(&s, r, &t, j::Step::Index, [1; 32])
        .await
        .unwrap();
    assert_eq!(
        x.acknowledge(&s, r, &t, j::Step::Index, [1; 32]).await,
        Ok(r)
    );
    assert_eq!(
        x.acknowledge(&s, r, &t, j::Step::Index, [2; 32]).await,
        Err(j::Error::Stale)
    );
    assert_eq!(
        x.acknowledge(&s, r - 1, &t, j::Step::Context, [2; 32])
            .await,
        Err(j::Error::Stale)
    );
    assert_eq!(
        x.pending(&scope("other"), r).await.err(),
        Some(j::Error::Denied)
    );
    assert_eq!(x.revision(&s).await, Ok(r));
}
#[tokio::test]
async fn full_journal_and_revoked_lease_deny_admission_without_evicting() {
    let dir = tempfile::tempdir().unwrap();
    let s = scope("chat");
    let a = source("a.txt", "a");
    let b = source("b.txt", "b");
    let mut reg = life::Registry::new(s.clone(), 4).unwrap();
    reg.register(&s, 0, a.clone(), true).unwrap();
    let lease = reg.lease(&s, &a).unwrap();
    let mut x = j::Journal::create(connect(&dir, true).await, s.clone(), 1)
        .await
        .unwrap();
    assert_eq!(
        x.check_lease(&s, 0, &reg, &lease, false).await,
        Err(j::Error::Denied)
    );
    assert_eq!(x.check_lease(&s, 0, &reg, &lease, true).await, Ok(()));
    let (r, t) = x.revoke(&s, 0, &a, true).await.unwrap();
    // Old in-memory lease cannot bypass durable denial through this gate.
    assert_eq!(
        x.check_lease(&s, r, &reg, &lease, true).await,
        Err(j::Error::Denied)
    );
    assert_eq!(
        x.check_source(&s, r, &b, true).await,
        Err(j::Error::Capacity)
    );
    assert_eq!(
        x.revoke(&s, r, &b, true).await.err(),
        Some(j::Error::Capacity)
    );
    let r = x
        .acknowledge(&s, r, &t, j::Step::Index, [1; 32])
        .await
        .unwrap();
    let r = x
        .acknowledge(&s, r, &t, j::Step::Context, [2; 32])
        .await
        .unwrap();
    let r = x
        .acknowledge(&s, r, &t, j::Step::CasReference, [3; 32])
        .await
        .unwrap();
    assert_eq!(x.check_source(&s, r, &a, true).await, Err(j::Error::Denied));
    assert_eq!(
        x.check_source(&s, r, &b, true).await,
        Err(j::Error::Capacity)
    );
}
#[cfg(feature = "fts-lab")]
#[tokio::test]
async fn interrupted_index_cleanup_can_resume_without_touching_new_hash() {
    use ai_context_engine::{
        persistent_retrieval as p,
        retrieval::{Admission, Chunking, Limits},
    };
    let dir = tempfile::tempdir().unwrap();
    let s = scope("chat");
    let a = source("a.txt", "old");
    let b = source("a.txt", "new");
    let mut x = j::Journal::create(connect(&dir, true).await, s.clone(), 8)
        .await
        .unwrap();
    let mut i = p::IndexDb::create(
        SqliteConnection::connect("sqlite::memory:").await.unwrap(),
        s.clone(),
        Limits {
            source_bytes: 128,
            index_bytes: 512,
            chunk_bytes: 64,
            chunk_lines: 2,
            sources: 8,
            chunks: 16,
        },
    )
    .await
    .unwrap();
    let old = p::Reference::direct(a.clone());
    let g = p::Grant {
        scope: &s,
        reference: &old,
        admission: Admission::ApprovedLocalText,
    };
    i.replace(&g, 0, None, "old", Chunking::WholeLines, || false)
        .await
        .unwrap();
    let (r, t) = x.revoke(&s, 0, &a, true).await.unwrap();
    // Simulate process stopping between independent DB commits.
    assert_eq!(i.withdraw_original(&s, 1, &a).await, Ok((2, 1)));
    assert_eq!(x.pending(&s, r).await.unwrap(), vec![t.clone()]);
    assert_eq!(
        x.cleanup_index(&s, r, &t, &mut i, 1, [1; 32]).await,
        Err(j::Error::Index)
    );
    let (r, ir, count) = x
        .cleanup_index(&s, r, &t, &mut i, 2, [1; 32])
        .await
        .unwrap();
    assert_eq!((ir, count), (2, 0));
    let r = x
        .acknowledge(&s, r, &t, j::Step::Context, [2; 32])
        .await
        .unwrap();
    let r = x
        .acknowledge(&s, r, &t, j::Step::CasReference, [3; 32])
        .await
        .unwrap();
    assert_eq!(x.check_source(&s, r, &b, true).await, Ok(()));
    let new = p::Reference::direct(b);
    let g = p::Grant {
        scope: &s,
        reference: &new,
        admission: Admission::ApprovedLocalText,
    };
    i.replace(&g, 2, None, "new", Chunking::WholeLines, || false)
        .await
        .unwrap();
    assert_eq!(
        x.cleanup_index(&s, r, &t, &mut i, 3, [1; 32]).await,
        Ok((r, 3, 0))
    );
    assert_eq!(i.inventory(&s, 3).await.unwrap(), vec![new]);
}
