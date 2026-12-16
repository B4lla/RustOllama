#![cfg(feature = "scheduler-lab-sqlite")]
#![allow(clippy::unwrap_used)]
use ai_agent_core::scheduler::{control::*, durable::sqlite::*, durable::*, *};
use ai_domain::{OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use sqlx::{Connection, SqliteConnection};

fn scope() -> Scope {
    Scope {
        owner: OwnerId::parse("o").unwrap(),
        workspace: WorkspaceId::parse("w").unwrap(),
        project: None,
        conversation: None,
    }
}
fn job(id: &str) -> Job {
    Job {
        id: id.into(),
        revision: [1; 32],
        policy: [2; 32],
        prompt: [3; 32],
        target: Target::Local {
            model: "fixture".into(),
        },
        context: Context::Live,
        timezone: "UTC".into(),
        recurring: false,
        occurrences: vec![Occurrence {
            due_ms: 100,
            latest_start_ms: 110,
        }],
        missed: Missed::Skip,
        expires_ms: 1000,
        max_tokens: 10,
        max_runtime_ms: 100,
        cost: None,
        max_attempts: 2,
        retry_delay_ms: 1,
        notify_local: false,
    }
}
fn budget() -> Budget {
    Budget {
        total_tokens: 20,
        total_runtime_ms: 200,
    }
}
fn grant(j: &Job) -> GrantRef {
    GrantRef {
        id: "g".into(),
        due_ms: 100,
        revision: j.revision,
        policy: j.policy,
        target: j.target.clone(),
        valid_from_ms: 0,
        valid_until_ms: 900,
    }
}
#[tokio::test]
async fn metadata_events_have_specific_operations_and_no_duplicate_noop() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let s = scope();
    let j = job("a");
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget())
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j)).await.unwrap();
    q.revoke_grant_ref(&s, "a", "g").await.unwrap();
    q.revoke_grant_ref(&s, "a", "g").await.unwrap();
    q.enable_coordinator(&s, budget()).await.unwrap();
    q.drain(&s).await.unwrap();
    let mut store = q.into_store();
    let h = store
        .metadata_history(&s, MetadataKind::Grant, Some("a"), Some("g"), 0, 1)
        .await
        .unwrap();
    assert_eq!(h.records[0].detail.as_deref(), Some("add_grant_ref"));
    assert!(!h.records[0].baseline);
    let next = h.next.unwrap();
    let h = store
        .metadata_history(&s, MetadataKind::Grant, Some("a"), Some("g"), next, 64)
        .await
        .unwrap();
    assert_eq!(h.records.len(), 1);
    assert_eq!(h.records[0].detail.as_deref(), Some("revoke_grant_ref"));
    let shared = store
        .metadata_history(&s, MetadataKind::Shared, None, None, 0, 64)
        .await
        .unwrap();
    assert_eq!(shared.records.len(), 2);
    assert_eq!(shared.records[1].detail.as_deref(), Some("drain"));
    let details = store.detailed_history(&s, 0, 64).await.unwrap();
    assert_eq!(
        details.records.last().unwrap().detail.as_deref(),
        Some("drain")
    );
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("other").unwrap();
    assert_eq!(
        store
            .metadata_history(&wrong, MetadataKind::Shared, None, None, 0, 64)
            .await,
        Err(StoreFailure::Invalid)
    );
}
#[tokio::test]
async fn tampered_current_metadata_is_rejected_on_open() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let s = scope();
    let j = job("a");
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget())
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j)).await.unwrap();
    drop(q.into_store());
    sqlx::query("UPDATE scheduler_lab_grant SET record=json_set(record,'$.revoked',json('true'))")
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        SqliteCheckpointStore::open(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
}
#[tokio::test]
async fn explicit_empty_v2_upgrade_is_atomic_and_uses_v3() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("../../persistence/labs/f16/checkpoint.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../persistence/labs/f16/checkpoint_v2.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    assert!(matches!(
        SqliteCheckpointStore::open(&mut conn).await,
        Err(StoreFailure::Invalid)
    ));
    let s = scope();
    let store = SqliteCheckpointStore::upgrade_v2(&mut conn, &s)
        .await
        .unwrap();
    let q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    drop(q.into_store());
    let v: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(v, 3);
}
#[tokio::test]
async fn lineage_metadata_survives_replacement_and_restore() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    let s = scope();
    let store = SqliteCheckpointStore::install(&mut conn).await.unwrap();
    let mut q = DurableScheduler::initialize(store, s.clone(), 0, 1)
        .await
        .unwrap();
    let a = job("a");
    let mut b = job("b");
    b.revision = [4; 32];
    b.occurrences = vec![Occurrence {
        due_ms: 200,
        latest_start_ms: 210,
    }];
    q.register(&s, a.clone()).await.unwrap();
    q.replace_pending(&s, "a", a.revision, b).await.unwrap();
    let mut store = q.into_store();
    let h = store
        .metadata_history(&s, MetadataKind::Lineage, Some("b"), None, 0, 64)
        .await
        .unwrap();
    assert_eq!(h.records.len(), 1);
    assert_eq!(h.records[0].detail.as_deref(), Some("replace_pending"));
    let q = DurableScheduler::restore(store, s.clone(), 1)
        .await
        .unwrap();
    assert_eq!(
        q.timeline(&s, "b").unwrap().lineage.unwrap().predecessor,
        "a"
    );
}

#[derive(Default)]
struct Memory(Option<Vec<u8>>);
impl CheckpointStore for Memory {
    async fn load(&mut self) -> Result<Option<Vec<u8>>, StoreFailure> {
        Ok(self.0.clone())
    }
    async fn compare_and_swap(
        &mut self,
        expected: Option<&[u8]>,
        replacement: &[u8],
    ) -> Result<(), StoreFailure> {
        if self.0.as_deref() != expected {
            return Err(StoreFailure::Conflict);
        }
        self.0 = Some(replacement.to_vec());
        Ok(())
    }
}
#[tokio::test]
async fn populated_v2_migration_retains_baseline_without_inventing_grant_events() {
    use sha2::{Digest, Sha256};
    let s = scope();
    let j = job("a");
    let mut q = DurableScheduler::initialize(Memory::default(), s.clone(), 0, 1)
        .await
        .unwrap();
    q.register(&s, j.clone()).await.unwrap();
    q.enable_control(&s, "a", j.revision, budget())
        .await
        .unwrap();
    q.add_grant_ref(&s, "a", grant(&j)).await.unwrap();
    let generation = q.generation().unwrap();
    let bytes = q.into_store().0.unwrap();
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(include_str!("../../persistence/labs/f16/checkpoint.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!("../../persistence/labs/f16/checkpoint_v2.sql"))
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO scheduler_lab_checkpoint VALUES(1,?)")
        .bind(&bytes)
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::query("INSERT INTO scheduler_lab_generation VALUES(?,'baseline','baseline',NULL,0,0,?)")
        .bind(i64::try_from(generation).unwrap())
        .bind(Sha256::digest(&bytes).to_vec())
        .execute(&mut conn)
        .await
        .unwrap();
    sqlx::raw_sql(include_str!(
        "../../persistence/labs/f16/checkpoint_sync.sql"
    ))
    .execute(&mut conn)
    .await
    .unwrap();
    let mut wrong = s.clone();
    wrong.workspace = WorkspaceId::parse("other").unwrap();
    assert!(matches!(
        SqliteCheckpointStore::upgrade_v2(&mut conn, &wrong).await,
        Err(StoreFailure::Invalid)
    ));
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(version, 2);
    let mut store = SqliteCheckpointStore::upgrade_v2(&mut conn, &s)
        .await
        .unwrap();
    assert_eq!(store.load().await.unwrap(), Some(bytes));
    let before = store
        .metadata_history(&s, MetadataKind::Grant, Some("a"), Some("g"), 0, 64)
        .await
        .unwrap();
    assert_eq!(before.records.len(), 1);
    assert!(before.records[0].baseline);
    assert_eq!(before.records[0].generation, generation);
    assert!(before.records[0].detail.is_none());
    let mut q = DurableScheduler::restore(store, s.clone(), 1)
        .await
        .unwrap();
    q.revoke_grant_ref(&s, "a", "g").await.unwrap();
    let mut store = q.into_store();
    let after = store
        .metadata_history(
            &s,
            MetadataKind::Grant,
            Some("a"),
            Some("g"),
            generation,
            64,
        )
        .await
        .unwrap();
    assert_eq!(after.records.len(), 1);
    assert!(!after.records[0].baseline);
    assert_eq!(after.records[0].detail.as_deref(), Some("revoke_grant_ref"));
    let details = store.detailed_history(&s, 0, 64).await.unwrap();
    assert_eq!(details.records.len(), 3);
    assert!(details.records[0].detail.is_none());
}
