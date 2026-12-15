use ai_persistence::{Instance, Language, Scope, Setting, SettingKey, StoreError};
use sqlx::{SqlitePool, sqlite::{SqliteConnectOptions, SqlitePoolOptions}};
use std::{error::Error, fs, path::Path};

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_initial.sql"), include_str!("../migrations/0002_product_policy.sql"),
    include_str!("../migrations/0003_local_owner.sql"), include_str!("../migrations/0004_replay_grants.sql"),
    include_str!("../migrations/0005_maintenance_jobs.sql"), include_str!("../migrations/0006_conversation_history.sql"),
    include_str!("../migrations/0007_conversation_sessions.sql"), include_str!("../migrations/0008_project_catalog.sql"),
    include_str!("../migrations/0009_run_session.sql"), include_str!("../migrations/0010_owner_preferences.sql"),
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
    include_str!("../migrations/0045_provider_compaction_receipt.sql"),
    include_str!("../migrations/0046_provider_turn_capability.sql"),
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
    let opts = SqliteConnectOptions::new().filename(dir.join("state.sqlite3"))
        .create_if_missing(create).foreign_keys(true);
    SqlitePoolOptions::new().max_connections(1).connect_with(opts).await
}
async fn legacy(dir: &Path, version: usize) -> TestResult {
    let pool = connect(dir, true).await?;
    let mut tx = pool.begin().await?;
    for migration in &MIGRATIONS[..version] {
        sqlx::raw_sql(migration).execute(&mut *tx).await?;
    }
    sqlx::query("INSERT INTO setting VALUES(0,'global','language','es')").execute(&mut *tx).await?;
    sqlx::raw_sql(&format!("PRAGMA user_version={version}")).execute(&mut *tx).await?;
    tx.commit().await?;
    pool.close().await;
    Ok(())
}
#[test]
fn migration_files_match_the_registered_sequence() -> TestResult {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations");
    let mut files = fs::read_dir(dir)?
        .map(|entry| entry.map(|entry| entry.path()))
        .collect::<std::io::Result<Vec<_>>>()?;
    files.retain(|path| path.extension().is_some_and(|ext| ext == "sql"));
    files.sort_unstable();
    assert_eq!(files.len(), MIGRATIONS.len());
    assert_eq!(i64::try_from(files.len())?, ai_persistence::CURRENT_SCHEMA_VERSION);
    for (index, (file, registered)) in files.iter().zip(MIGRATIONS).enumerate() {
        let expected = format!("{:04}_", index + 1);
        assert!(file.file_name().is_some_and(|name| name.to_string_lossy().starts_with(&expected)));
        assert_eq!(fs::read_to_string(file)?.replace("\r\n", "\n"), registered.replace("\r\n", "\n"));
    }
    Ok(())
}

#[tokio::test]
async fn every_legacy_version_upgrades_and_preserves_data() -> TestResult {
    assert_eq!(i64::try_from(MIGRATIONS.len())?, ai_persistence::CURRENT_SCHEMA_VERSION);
    for version in 1..MIGRATIONS.len() {
        let dir = private_dir()?;
        legacy(dir.path(), version).await?;
        assert!(matches!(Instance::open(dir.path()).await, Err(StoreError::UnsupportedSchema(v)) if v == version as i64));
        Instance::upgrade(dir.path()).await?;
        Instance::check(dir.path()).await?;
        let db = Instance::open(dir.path()).await?;
        assert_eq!(db.status().await?.schema_version, ai_persistence::CURRENT_SCHEMA_VERSION);
        assert_eq!(db.resolve_setting(&Scope::Global, SettingKey::Language).await?, Some((Setting::Language(Language::Spanish), 0)));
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
    sqlx::query("CREATE TABLE owner_preference(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO owner_preference VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 1);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('product_preference','run_session','owner_preference_scope')").fetch_one(&pool).await?;
    assert_eq!(count, 0);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM owner_preference").fetch_one(&pool).await?;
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
    sqlx::query("INSERT INTO maintenance_job VALUES('job','integrity_check','cancelled',100,110,NULL)")
        .execute(&pool).await?;
    pool.close().await;
    Instance::upgrade(a.path()).await?;
    let mut current = Instance::open(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    let owner = OwnerId::parse("alice")?;
    for db in [&mut current, &mut candidate] { db.bind_local_owner(42, &owner).await?; }
    let job = JobId::parse("job")?;
    candidate.queue_check_job(&job, 100).await?;
    candidate.cancel_check_job(&job, 110).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.job_terminal_mismatches, 1);
    assert_eq!(report.job_history_mismatches, 1);
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());
    Ok(())
}

#[tokio::test]
async fn v12_cancelled_jobs_retain_unknown_cause_after_upgrade() -> TestResult {
    use ai_domain::JobId;
    use ai_persistence::CheckCancelReason;
    let dir = private_dir()?;
    legacy(dir.path(), 12).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("INSERT INTO maintenance_job(job_id,kind,state,created_ms,updated_ms) VALUES('old','integrity_check','queued',100,100)").execute(&pool).await?;
    sqlx::query(include_str!("../queries/cancel_check_job.sql")).bind(110_i64).bind("old").execute(&pool).await?;
    pool.close().await;
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    let job = db.check_job_status(&JobId::parse("old")?).await?.ok_or(StoreError::Integrity)?;
    assert_eq!(job.cancel_reason, Some(CheckCancelReason::Unknown));
    assert_eq!(job.updated_ms, 110);
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn late_metadata_migration_collision_rolls_back_all_new_schema() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 13).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE question_answer(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO question_answer VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 13);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('cas_blob','model_revision','scheduled_job','question_request')").fetch_one(&pool).await?;
    assert_eq!(count, 0);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM question_answer").fetch_one(&pool).await?;
    assert_eq!(sentinel, "keep");
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v17_to_v22_failure_rolls_back_even_after_four_domains() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 17).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE provider_usage_receipt(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO provider_usage_receipt VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 17);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('tool_policy_revision','context_revision','attachment_record','extension_installation','provider_account_epoch')").fetch_one(&pool).await?;
    assert_eq!(count, 0);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM provider_usage_receipt").fetch_one(&pool).await?;
    assert_eq!(sentinel, "keep");
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v22_to_v26_late_conflict_preserves_legacy_schema() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 22).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE test_job_result(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO test_job_result VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 22);
    let count: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('node_identity_epoch','resource_lease','delegated_task','project_memory_revision','workspace_delta','test_job')").fetch_one(&pool).await?;
    assert_eq!(count, 0);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM test_job_result").fetch_one(&pool).await?;
    assert_eq!(sentinel, "keep");
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v26_to_v27_conflict_does_not_publish_new_schema() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 26).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("CREATE TABLE model_weight_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO model_weight_binding VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 26);
    let sentinel: String = sqlx::query_scalar("SELECT sentinel FROM model_weight_binding").fetch_one(&pool).await?;
    assert_eq!(sentinel, "keep");
    let objects: i64 = sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name='model_weight_binding_ref' OR name='model_weight_binding_birth'").fetch_one(&pool).await?;
    assert_eq!(objects, 0);
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v27_to_v28_conflict_does_not_publish_new_schema() -> TestResult {
    let dir=private_dir()?;
    legacy(dir.path(),27).await?;
    let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE retrieval_workspace_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO retrieval_workspace_binding VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version,27);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM retrieval_workspace_binding").fetch_one(&pool).await?;
    assert_eq!(sentinel,"keep");
    let objects:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('retrieval_bound_current_source','retrieval_workspace_binding_birth')").fetch_one(&pool).await?;
    assert_eq!(objects,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v28_to_v29_conflict_does_not_publish_new_schema() -> TestResult {
    let dir=private_dir()?;
    legacy(dir.path(),28).await?;
    let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE context_attachment_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO context_attachment_binding VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version,28);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM context_attachment_binding").fetch_one(&pool).await?;
    assert_eq!(sentinel,"keep");
    let objects:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('context_attachment_current','context_attachment_member_guard')").fetch_one(&pool).await?;
    assert_eq!(objects,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v29_to_v30_conflict_does_not_publish_new_schema() -> TestResult {
    let dir=private_dir()?;
    legacy(dir.path(),29).await?;
    let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE context_compaction_attempt(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO context_compaction_attempt VALUES('keep')").execute(&pool).await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version,29);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM context_compaction_attempt").fetch_one(&pool).await?;
    assert_eq!(sentinel,"keep");
    let objects:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('context_compaction_policy','context_compaction_policy_current','context_compaction_reserved_guard')").fetch_one(&pool).await?;
    assert_eq!(objects,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v30_to_v31_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),30).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE connector_schema_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO connector_schema_binding VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,30);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM connector_schema_binding").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name='connector_schema_binding_birth'").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v31_to_v32_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),31).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE connector_call_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO connector_call_binding VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,31);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM connector_call_binding").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name='connector_call_current'").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v32_to_v33_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),32).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE delegated_placement(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO delegated_placement VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,32);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM delegated_placement").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name='delegated_placement_node_guard'").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v33_to_v34_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),33).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE context_delegated_binding(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO context_delegated_binding VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version,33);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM context_delegated_binding").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('delegated_input_receipt','delegated_input_receipt_event_guard','context_delegated_current')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v34_to_v35_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),34).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE delegated_question_resume(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO delegated_question_resume VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,34);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM delegated_question_resume").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('delegation_cancel','delegated_question_gate','delegated_question_state')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v35_to_v36_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),35).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE workspace_manifest_file(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO workspace_manifest_file VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,35);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM workspace_manifest_file").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('workspace_manifest_binding','workspace_manifest_file_birth')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v36_to_v37_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),36).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE test_managed_stop(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO test_managed_stop VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,36);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM test_managed_stop").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('test_managed_attempt','test_managed_event_guard')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v37_to_v38_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),37).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE workspace_receive_end(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO workspace_receive_end VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,37);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM workspace_receive_end").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('workspace_receive_plan','workspace_receive_blob','workspace_receive_chunk')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v38_to_v39_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),38).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE remote_workspace_claim_end(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO remote_workspace_claim_end VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,38);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM remote_workspace_claim_end").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('node_pairing_challenge','remote_workspace_grant','remote_workspace_claim')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v39_to_v40_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),39).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE credential_broker_end(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO credential_broker_end VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,39);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM credential_broker_end").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('broker_git_account','credential_broker_grant','credential_broker_claim')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v40_to_v41_conflict_preserves_legacy_schema()->TestResult{
    let dir=private_dir()?;legacy(dir.path(),40).await?;let pool=connect(dir.path(),false).await?;
    sqlx::query("CREATE TABLE cas_orphan_end(sentinel TEXT)").execute(&pool).await?;
    sqlx::query("INSERT INTO cas_orphan_end VALUES('keep')").execute(&pool).await?;pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool=connect(dir.path(),false).await?;
    let version:i64=sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;assert_eq!(version,40);
    let sentinel:String=sqlx::query_scalar("SELECT sentinel FROM cas_orphan_end").fetch_one(&pool).await?;assert_eq!(sentinel,"keep");
    let n:i64=sqlx::query_scalar("SELECT count(*) FROM sqlite_schema WHERE name IN ('cas_quota_revision','cas_retirement_receipt','cas_orphan_mark','cas_orphan_sweep')").fetch_one(&pool).await?;assert_eq!(n,0);
    pool.close().await;Ok(())
}

#[tokio::test]
async fn v41_project_upgrade_preserves_live_and_retired_identities() -> TestResult {
    use ai_domain::{ConversationId, ProjectId, WorkspaceId};
    let dir = private_dir()?;
    legacy(dir.path(), 41).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::raw_sql(
        "INSERT INTO local_owner VALUES(1,42,'alice');
         INSERT INTO owner_workspace(owner_id,workspace_id) VALUES('alice','w');
         INSERT INTO owner_project(owner_id,project_id,workspace_id)
             VALUES('alice','live','w'),('alice','old','w');
         UPDATE owner_project SET retired=1 WHERE project_id='old';
         INSERT INTO conversation VALUES('alice','chat',100,NULL);
         INSERT INTO conversation_project VALUES('alice','chat','live');",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    Instance::upgrade(dir.path()).await?;
    let workspace = WorkspaceId::parse("w")?;
    let project = ProjectId::parse("live")?;
    let old = ProjectId::parse("old")?;
    let chat = ConversationId::parse("chat")?;
    let mut db = Instance::open(dir.path()).await?;
    let rows = db.list_projects(42, &workspace, None, 16).await?;
    assert_eq!(rows.len(), 2);
    assert_eq!((rows[0].id.clone(), rows[0].display_name.as_str(), rows[0].retired), (project.clone(), "live", false));
    assert_eq!((rows[1].id.clone(), rows[1].display_name.as_str(), rows[1].retired), (old, "old", true));
    db.rename_project(42, &project, "Proyecto existente").await?;
    assert_eq!(db.conversation_project(42, &chat).await?.ok_or(StoreError::Integrity)?.project, project);
    db.close().await;
    let pool = connect(dir.path(), false).await?;
    for forbidden in [
        "UPDATE owner_project_name SET project_id='old'",
        "INSERT INTO owner_project_name VALUES('alice','old','Retired')",
        "INSERT INTO owner_project_name VALUES('bob','live','Wrong owner')",
        "UPDATE owner_project_name SET display_name=char(27)",
        "DELETE FROM owner_project_name",
    ] {
        assert!(sqlx::query(forbidden).execute(&pool).await.is_err(), "{forbidden}");
    }
    pool.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn v42_late_trigger_conflict_does_not_publish_name_table() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 41).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::raw_sql(
        "CREATE TRIGGER project_name_no_delete AFTER INSERT ON setting BEGIN SELECT 1; END;",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    let leaked: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM sqlite_schema
         WHERE name IN ('owner_project_name','project_name_live_insert','project_name_live_update')",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!((version, leaked), (41, 0));
    pool.close().await;
    Ok(())
}

#[tokio::test]
async fn v42_conversation_upgrade_preserves_messages_and_replay_receipts() -> TestResult {
    use ai_domain::{ConversationId, MessageId};
    use ai_persistence::MessageRole;
    let dir = private_dir()?;
    legacy(dir.path(), 42).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::raw_sql(
        "INSERT INTO local_owner VALUES(1,42,'alice');
         INSERT INTO conversation VALUES('alice','active',100,NULL);
         INSERT INTO conversation VALUES('alice','deleted',100,NULL);
         INSERT INTO conversation_message VALUES('alice','active',1,'m1','user','legacy',101);
         UPDATE conversation SET deleted_ms=102 WHERE conversation_id='deleted';",
    )
    .execute(&pool)
    .await?;
    pool.close().await;

    Instance::upgrade(dir.path()).await?;
    let mut db = Instance::open(dir.path()).await?;
    let chat = ConversationId::parse("active")?;
    let deleted = ConversationId::parse("deleted")?;
    let msg = MessageId::parse("m1")?;
    let rows = db.list_conversations(42, None, 16).await?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].id, chat);
    assert_eq!(rows[0].title, None);
    assert_eq!(db.append_message(42, &chat, &msg, MessageRole::User, "legacy", 110).await?, 1);
    assert!(db.create_named_conversation(42, &deleted, "Not revived", 111).await.is_err());
    let messages = db.read_messages(42, &chat, 0, 16).await?;
    assert_eq!(messages.len(), 1);
    assert_eq!((messages[0].body.as_str(), messages[0].created_ms), ("legacy", 101));
    db.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn credential_checkpoint_migration_is_single_owner_and_rejects_replace() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 43).await?;
    Instance::upgrade(dir.path()).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::query("PRAGMA recursive_triggers=OFF").execute(&pool).await?;
    sqlx::query("INSERT INTO local_owner VALUES(1,42,'alice')").execute(&pool).await?;
    for statement in [
        "INSERT INTO credential_authority VALUES(1,'alice',0,'{}')",
        "INSERT INTO credential_registry VALUES('alice',1,'{}')",
        "INSERT INTO credential_registry VALUES('bob',0,'{}')",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err(), "{statement}");
    }
    sqlx::query("INSERT INTO credential_registry VALUES('alice',0,'{}')").execute(&pool).await?;
    sqlx::query("INSERT INTO credential_authority VALUES(1,'alice',0,'{}')").execute(&pool).await?;
    for statement in [
        "INSERT OR REPLACE INTO credential_registry VALUES('alice',0,'{}')",
        "INSERT OR REPLACE INTO credential_authority VALUES(1,'alice',0,'{}')",
        "INSERT INTO credential_registry VALUES('bob',0,'{}')",
        "UPDATE credential_registry SET revision=2",
        "UPDATE credential_authority SET owner_id='bob',revision=1",
        "DELETE FROM credential_registry",
        "DELETE FROM credential_authority",
    ] {
        assert!(sqlx::query(statement).execute(&pool).await.is_err(), "{statement}");
    }
    sqlx::query("UPDATE credential_registry SET revision=1,snapshot=?").bind(r#"{"ok":true}"#).execute(&pool).await?;
    sqlx::query("UPDATE credential_authority SET revision=1,snapshot=?").bind(r#"{"ok":true}"#).execute(&pool).await?;
    pool.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn v44_provider_turn_capability_upgrade_preserves_unknown_history() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 44).await?;
    let pool = connect(dir.path(), false).await?;
    sqlx::raw_sql(
        "INSERT INTO local_owner VALUES(1,42,'alice');
         INSERT INTO conversation VALUES('alice','chat',100,NULL);
         INSERT INTO conversation_session VALUES('alice','s','chat',101,NULL);
         INSERT INTO run VALUES('alice','r','corr',102,102,1,'queued');
         INSERT INTO run_session VALUES('alice','r','s');
         INSERT INTO run_event VALUES('alice','r',1,102,1,0,'local','queued');
         INSERT INTO provider_account_epoch VALUES('alice','sub',1,'codex','subscription','vault-ref',103,NULL);
         INSERT INTO provider_capability_revision VALUES('alice','sub',1,1,'adapter',zeroblob(32),104,NULL);
         INSERT INTO provider_session_binding VALUES('alice','s','sub',1,'thread',1,105);
         INSERT INTO provider_capability_revision VALUES('alice','sub',1,2,'adapter',zeroblob(32),106,NULL);
         INSERT INTO provider_turn_binding VALUES('alice','r','s','turn',107);"
    ).execute(&pool).await?;
    pool.close().await;
    Instance::upgrade(dir.path()).await?;
    let db = Instance::open(dir.path()).await?;
    let record = db.inspect_provider_turn(42, &ai_domain::RunId::parse("r")?, 108).await?
        .ok_or(ai_persistence::StoreError::Integrity)?;
    assert_eq!(record.capability_revision, None);
    assert_eq!(record.session.binding.capability_revision, 1);
    db.close().await;
    let pool = connect(dir.path(), false).await?;
    assert!(sqlx::query("UPDATE provider_turn_binding SET capability_revision=2").execute(&pool).await.is_err());
    pool.close().await;
    Instance::check(dir.path()).await?;
    Ok(())
}

#[tokio::test]
async fn experimental_turn_only_v45_is_not_silently_relabelled() -> TestResult {
    let dir = private_dir()?;
    legacy(dir.path(), 44).await?;
    let pool = connect(dir.path(), false).await?;
    let mut tx = pool.begin().await?;
    sqlx::raw_sql(include_str!("../migrations/0046_provider_turn_capability.sql")).execute(&mut *tx).await?;
    sqlx::query("PRAGMA user_version=45").execute(&mut *tx).await?;
    tx.commit().await?;
    pool.close().await;
    assert!(Instance::upgrade(dir.path()).await.is_err());
    let pool = connect(dir.path(), false).await?;
    let version: i64 = sqlx::query_scalar("PRAGMA user_version").fetch_one(&pool).await?;
    assert_eq!(version, 45);
    let exists: i64 = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='provider_turn_capability_birth')").fetch_one(&pool).await?;
    assert_eq!(exists, 1);
    pool.close().await;
    Ok(())
}
