use ai_persistence::{Instance, Language, Scope, Setting, SettingKey, StoreError};
use sqlx::{
    SqlitePool,
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
};
use std::{error::Error, path::Path};

const MIGRATIONS: [&str; 44] = [
    include_str!("../migrations/0001_initial.sql"),
    include_str!("../migrations/0002_product_policy.sql"),
    include_str!("../migrations/0003_local_owner.sql"),
    include_str!("../migrations/0004_replay_grants.sql"),
    include_str!("../migrations/0005_maintenance_jobs.sql"),
    include_str!("../migrations/0006_conversation_history.sql"),
    include_str!("../migrations/0007_conversation_sessions.sql"),
    include_str!("../migrations/0008_project_catalog.sql"),
    include_str!("../migrations/0009_run_session.sql"),
    include_str!("../migrations/0010_owner_preferences.sql"),
    include_str!("../migrations/0011_maintenance_history.sql"),
    include_str!("../migrations/0012_maintenance_windows.sql"),
    include_str!("../migrations/0013_maintenance_cancel_reason.sql"),
    include_str!("../migrations/0014_scoped_cas.sql"),
    include_str!("../migrations/0015_model_workspace_revisions.sql"),
    include_str!("../migrations/0016_scheduler_metadata.sql"),
    include_str!("../migrations/0017_question_broker_metadata.sql"),
    include_str!("../migrations/0018_tool_authority_journal.sql"),
    include_str!("../migrations/0019_context_ledger.sql"),
    include_str!("../migrations/0020_attachment_retrieval_metadata.sql"),
    include_str!("../migrations/0021_extension_catalog.sql"),
    include_str!("../migrations/0022_provider_account_metadata.sql"),
    include_str!("../migrations/0023_node_resource_registry.sql"),
    include_str!("../migrations/0024_delegation_memory.sql"),
    include_str!("../migrations/0025_workspace_sync_metadata.sql"),
    include_str!("../migrations/0026_test_job_metadata.sql"),
    include_str!("../migrations/0027_model_weight_binding.sql"),
    include_str!("../migrations/0028_retrieval_workspace_binding.sql"),
    include_str!("../migrations/0029_context_attachment_binding.sql"),
    include_str!("../migrations/0030_context_compaction_policy.sql"),
    include_str!("../migrations/0031_connector_schema_binding.sql"),
    include_str!("../migrations/0032_connector_call_binding.sql"),
    include_str!("../migrations/0033_delegated_placement.sql"),
    include_str!("../migrations/0034_delegated_inputs_context.sql"),
    include_str!("../migrations/0035_delegation_workflow.sql"),
    include_str!("../migrations/0036_workspace_manifest.sql"),
    include_str!("../migrations/0037_test_managed_lifecycle.sql"),
    include_str!("../migrations/0038_workspace_receive.sql"),
    include_str!("../migrations/0039_node_workspace_authority.sql"),
    include_str!("../migrations/0040_credential_broker.sql"),
    include_str!("../migrations/0041_cas_quota_retention.sql"),
    include_str!("../migrations/0042_project_display_name.sql"),
    include_str!("../migrations/0043_conversation_title.sql"),
    include_str!("../migrations/0044_credential_journal.sql"),
];
type TestResult = Result<(), Box<dyn Error>>;
fn private_dir() -> std::io::Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(dir)
}
async fn connect(dir: &Path, create: bool) -> Result<SqlitePool, sqlx::Error> {
    let opts = SqliteConnectOptions::new()
        .filename(dir.join("state.sqlite3"))
        .create_if_missing(create)
        .foreign_keys(true);
    SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(opts)
        .await
}
async fn legacy(dir: &Path, version: usize) -> TestResult {
    let pool = connect(dir, true).await?;
    let mut tx = pool.begin().await?;
    for migration in &MIGRATIONS[..version] {
        sqlx::raw_sql(migration).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO setting VALUES(0,'global','language','es')")
        .execute(&mut *tx)
        .await?;
    sqlx::raw_sql(&format!("PRAGMA user_version={version}"))
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    pool.close().await;
    Ok(())
}
#[tokio::test]
async fn every_legacy_version_upgrades_and_preserves_data() -> TestResult {
    for version in 1..44 {
        let dir = private_dir()?;
        legacy(dir.path(), version).await?;
        assert!(
            matches!(Instance::open(dir.path()).await, Err(StoreError::UnsupportedSchema(v)) if v == version as i64)
        );
        Instance::upgrade(dir.path()).await?;
        Instance::check(dir.path()).await?;
        let db = Instance::open(dir.path()).await?;
        assert_eq!(db.status().await?.schema_version, 44);
        assert_eq!(
            db.resolve_setting(&Scope::Global, SettingKey::Language)
                .await?,
            Some((Setting::Language(Language::Spanish), 0))
        );
        db.close().await;
    }
    Ok(())
}
#[tokio::test]
async fn late_migration_conflict_rolls_back_intermediate_schema_and_version() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 1).await?;
    let pool = connect(dir.path(), false).await?;
    // Synthetic legacy extension collides with migration 10, after 2–9 ran.
    sqlx::query("CREATE TABLE owner_preference(sentinel TEXT)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO owner_preference VALUES('keep')")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    assert_eq!(version, 1);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('product_preference','run_session','owner_preference_scope')").fetch_one(&pool).await?;
    assert_eq!(count, 0);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM owner_preference")
        .fetch_one(&pool)
        .await?;
    assert_eq!(sentinel, "keep");
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn equal_job_projection_with_different_legacy_history_is_not_clear() -> TestResult {
    use ai_domain::{JobId, OwnerId};
    let a = private_dir()?;
    let b = private_dir()?;
    legacy(a.path(), 10).await?;
    let pool = connect(a.path(), false).await?;
    sqlx::query(
        "INSERT INTO maintenance_job VALUES('job','integrity_check','cancelled',100,110,NULL)",
    )
    .execute(&pool)
    .await?;
    pool.close().await;
    Instance::upgrade(a.path()).await?;
    let mut current = Instance::open(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    let owner = OwnerId::parse("alice")?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &owner).await?;
    }
    let job = JobId::parse("job")?;
    candidate.queue_check_job(&job, 100).await?;
    candidate.cancel_check_job(&job, 110).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.job_terminal_mismatches, 0);
    assert_eq!(report.job_history_mismatches, 1);
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());
    Ok(())
}

#[tokio::test]
async fn v12_cancellation_is_not_relabelled_on_upgrade() -> TestResult {
    use ai_domain::JobId;
    use ai_persistence::CheckCancelReason;
    let dir = private_dir()?;
    legacy(dir.path(), 12).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("INSERT INTO maintenance_job(job_id,kind,state,created_ms,updated_ms,started_ms) VALUES('old','integrity_check','queued',10,10,NULL)").execute(&pool).await?;
    sqlx::query("UPDATE maintenance_job SET state='cancelled',updated_ms=11 WHERE job_id='old'")
        .execute(&pool)
        .await?;
    pool.close().await;
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.check_cancel_reason(&JobId::parse("old")?).await?, None);
    let id = JobId::parse("new")?;
    db.queue_check_job(&id, 20).await?;
    db.cancel_check_job(&id, 21).await?;
    assert_eq!(
        db.check_cancel_reason(&id).await?,
        Some(CheckCancelReason::Operator)
    );
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn v14_collision_rolls_back_without_changing_v13() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 13).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE cas_ref(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 =
        sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name='cas_blob'")
            .fetch_one(&pool)
            .await?;
    assert_eq!((version, partial), (13, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v18_collision_rolls_back_v15_through_v17() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 14).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE tool_policy_revision(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('model_revision','scheduled_job','question_request')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (14, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v22_collision_rolls_back_context_retrieval_and_extensions() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 18).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE provider_account_epoch(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('context_revision','attachment_record','extension_installation')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (18, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn missing_v22_revocation_trigger_rejects_integrity_check() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("DROP TRIGGER provider_account_revoke")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::check(dir.path()).await.is_err());
    assert!(Instance::open(dir.path()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn v26_collision_rolls_back_nodes_delegation_and_workspace_metadata() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 22).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE test_profile_revision(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('node_identity_epoch','delegation_budget','project_root_revision')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (22, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn missing_node_revocation_guard_rejects_integrity_check() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("DROP TRIGGER node_identity_revoke")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::check(dir.path()).await.is_err());
    assert!(Instance::open(dir.path()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn v32_collision_rolls_back_all_new_bindings() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 26).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE connector_call_binding(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('model_weight_binding','retrieval_workspace_binding','context_attachment_binding','context_compaction_policy','connector_schema_binding')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (26, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v32_missing_current_connector_view_is_rejected() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("DROP VIEW connector_call_current")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::check(dir.path()).await.is_err());
    assert!(Instance::open(dir.path()).await.is_err());
    Ok(())
}

#[tokio::test]
async fn v32_upgrade_does_not_invent_binding_rows() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 26).await?;
    Instance::upgrade(dir.path()).await?;
    let pool = connect(dir.path(), false).await?;
    for table in [
        "model_weight_binding",
        "retrieval_workspace_binding",
        "context_attachment_binding",
        "context_compaction_policy",
        "context_compaction_attempt",
        "connector_schema_binding",
        "connector_call_binding",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 0, "{table}");
    }
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v38_collision_rolls_back_delegated_and_workspace_receipts() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 32).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE workspace_receive_plan(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('delegated_placement','delegated_input_receipt','delegation_cancel','workspace_manifest_binding','test_managed_attempt')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (32, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v38_upgrade_does_not_invent_managed_execution_or_receive_receipts() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 32).await?;
    Instance::upgrade(dir.path()).await?;
    let pool = connect(dir.path(), false).await?;
    for table in [
        "delegated_placement",
        "delegated_input_receipt",
        "context_delegated_binding",
        "delegation_cancel",
        "delegated_question_gate",
        "delegated_question_resume",
        "workspace_manifest_binding",
        "workspace_manifest_file",
        "test_managed_attempt",
        "test_managed_stop",
        "workspace_receive_plan",
        "workspace_receive_blob",
        "workspace_receive_chunk",
        "workspace_receive_end",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 0, "{table}");
    }
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v44_collision_rolls_back_authority_retention_and_names() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 38).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE credential_registry(sentinel TEXT)")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&pool)
        .await?;
    let partial: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('node_pairing_challenge','credential_broker_grant','cas_quota_revision','owner_project_name','conversation_title')").fetch_one(&pool).await?;
    assert_eq!((version, partial), (38, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v44_upgrade_does_not_create_authority_or_synthetic_names() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 38).await?;
    Instance::upgrade(dir.path()).await?;
    let pool = connect(dir.path(), false).await?;
    for table in [
        "node_pairing_challenge",
        "remote_workspace_grant",
        "credential_broker_grant",
        "cas_quota_revision",
        "cas_orphan_mark",
        "owner_project_name",
        "conversation_title",
        "credential_registry",
        "credential_authority",
    ] {
        let count: i64 = sqlx::query_scalar(&format!("SELECT count(*) FROM {table}"))
            .fetch_one(&pool)
            .await?;
        assert_eq!(count, 0, "{table}");
    }
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v44_missing_credential_birth_guard_is_rejected() -> TestResult {
    let dir = private_dir()?;
    Instance::initialize(dir.path()).await?.close().await;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("DROP TRIGGER credential_authority_birth")
        .execute(&pool)
        .await?;
    pool.close().await;
    assert!(Instance::check(dir.path()).await.is_err());
    assert!(Instance::open(dir.path()).await.is_err());
    Ok(())
}
