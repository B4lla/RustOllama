use ai_domain::{
    ClientId, ConversationId, CorrelationId, JobId, MessageId, Origin, OwnerId, ProjectId,
    RunEvent, RunEventInput, RunId, RunState, SessionId, Version, WorkspaceId,
};
use ai_persistence::{
    Instance, MessageRole, PreferenceScope, Setting, SettingKey, StoreError, Theme, restore_new,
};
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
fn event(run: &str, sequence: u64, state: RunState) -> Result<RunEvent, Box<dyn Error>> {
    Ok(RunEvent::new(RunEventInput {
        owner: OwnerId::parse("alice")?,
        run: RunId::parse(run)?,
        correlation: CorrelationId::parse("corr")?,
        created_ms: 100,
        timestamp_ms: 100 + sequence,
        sequence,
        version: Version::V1,
        origin: Origin::Local,
        state,
    })?)
}
async fn seed(db: &mut Instance) -> TestResult {
    db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    let w = WorkspaceId::parse("w")?;
    let p = ProjectId::parse("p")?;
    let c = ConversationId::parse("chat")?;
    db.create_workspace(42, &w).await?;
    db.create_project(42, &p, &w).await?;
    db.create_conversation(42, &c, 100).await?;
    db.bind_conversation_project(42, &c, &p).await?;
    db.create_session(42, &SessionId::parse("s")?, &c, 101)
        .await?;
    db.append_message(
        42,
        &c,
        &MessageId::parse("m")?,
        MessageRole::User,
        "fixture",
        102,
    )
    .await?;
    db.set_owner_preference(42, &PreferenceScope::Global, Setting::Theme(Theme::Dark))
        .await?;
    db.append_event(&event("r", 1, RunState::Queued)?).await?;
    db.append_event(&event("r", 2, RunState::Completed)?)
        .await?;
    db.grant_replay(42, &RunId::parse("r")?, &ClientId::parse("ui")?)
        .await?;
    Ok(())
}
async fn retire(db: &mut Instance) -> TestResult {
    db.close_session(42, &SessionId::parse("s")?, 103).await?;
    db.delete_conversation(42, &ConversationId::parse("chat")?, 104)
        .await?;
    db.retire_project(42, &ProjectId::parse("p")?).await?;
    db.retire_workspace(42, &WorkspaceId::parse("w")?).await?;
    db.revoke_replay(42, &RunId::parse("r")?, &ClientId::parse("ui")?)
        .await?;
    db.clear_owner_preference(42, &PreferenceScope::Global, SettingKey::Theme)
        .await?;
    Ok(())
}
#[tokio::test]
async fn stale_and_reconciled_metadata_without_authorizing() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut authority = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    seed(&mut authority).await?;
    seed(&mut candidate).await?;
    retire(&mut authority).await?;
    let report = authority.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(
        (
            report.missing_terminal,
            report.stale_preferences,
            report.active_grants
        ),
        (5, 1, 1)
    );
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());
    assert_eq!(
        candidate
            .read_messages(42, &ConversationId::parse("chat")?, 0, 1)
            .await?
            .len(),
        1
    );
    retire(&mut candidate).await?;
    let report = authority.audit_restore_candidate(&mut candidate).await?;
    assert!(report.metadata_clear());
    assert!(!report.restore_authorized());
    Ok(())
}
#[tokio::test]
async fn absence_is_not_tombstone_and_identity_required() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let c = private_dir()?;
    let mut authority = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    let mut wrong = Instance::initialize(c.path()).await?;
    seed(&mut authority).await?;
    retire(&mut authority).await?;
    assert!(matches!(
        authority.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    candidate
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    assert_eq!(
        authority
            .audit_restore_candidate(&mut candidate)
            .await?
            .missing_terminal,
        5
    );
    wrong
        .bind_local_owner(43, &OwnerId::parse("alice")?)
        .await?;
    assert!(matches!(
        authority.audit_restore_candidate(&mut wrong).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}
#[tokio::test]
async fn extra_revocation_allowed_but_extra_deletion_detected() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut authority = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    seed(&mut authority).await?;
    seed(&mut candidate).await?;
    candidate
        .revoke_replay(42, &RunId::parse("r")?, &ClientId::parse("ui")?)
        .await?;
    assert!(
        authority
            .audit_restore_candidate(&mut candidate)
            .await?
            .metadata_clear()
    );
    candidate
        .close_session(42, &SessionId::parse("s")?, 103)
        .await?;
    assert_eq!(
        authority
            .audit_restore_candidate(&mut candidate)
            .await?
            .unexpected_terminal,
        1
    );
    Ok(())
}
#[tokio::test]
async fn restore_quarantines_all_pending_work_and_autostart() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let c = private_dir()?;
    let mut source = Instance::initialize(a.path()).await?;
    source
        .bind_local_owner(42, &OwnerId::parse("alice")?)
        .await?;
    for r in ["queued", "active", "finished"] {
        source.append_event(&event(r, 1, RunState::Queued)?).await?;
    }
    source
        .append_event(&event("active", 2, RunState::Preparing)?)
        .await?;
    source
        .append_event(&event("finished", 2, RunState::Completed)?)
        .await?;
    source
        .grant_replay(42, &RunId::parse("active")?, &ClientId::parse("ui")?)
        .await?;
    source.queue_check_job(&JobId::parse("job")?, 100).await?;
    source.set_autostart_preference(true).await?;
    let file = b.path().join("snapshot.sqlite3");
    source.backup(&file).await?;
    restore_new(&file, c.path()).await?;
    let mut candidate = Instance::open(c.path()).await?;
    assert_eq!(candidate.status().await?.interrupted_count, 2);
    assert!(!candidate.product_preferences().await?.autostart_requested);
    let audit = source.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(audit.run_terminal_mismatches, 0);
    assert_eq!(
        (audit.run_history_mismatches, audit.job_history_mismatches),
        (0, 0)
    );
    assert!(audit.metadata_clear());
    assert_eq!(source.status().await?.interrupted_count, 0);
    assert!(source.product_preferences().await?.autostart_requested);
    assert_eq!(candidate.recover_interrupted(200).await?.interrupted, 0);
    Ok(())
}
#[tokio::test]
async fn foreign_live_run_blocks_inventory() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut authority = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut authority, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("bob")?).await?;
    }
    candidate
        .append_event(&event("foreign", 1, RunState::Queued)?)
        .await?;
    assert!(matches!(
        authority.audit_restore_candidate(&mut candidate).await,
        Err(StoreError::RestoreAuditUnavailable)
    ));
    Ok(())
}
#[cfg(unix)]
#[tokio::test]
async fn new_db_and_lease_are_not_created_publicly() -> TestResult {
    use std::{fs, os::unix::fs::PermissionsExt};
    let dir = private_dir()?;
    let db = Instance::initialize(dir.path()).await?;
    for name in ["state.sqlite3", "instance.lock"] {
        assert_eq!(
            fs::metadata(dir.path().join(name))?.permissions().mode() & 0o077,
            0
        );
    }
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn terminal_job_absence_and_stale_quarantine_are_not_clear() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    }
    let job = JobId::parse("old")?;
    current.queue_check_job(&job, 100).await?;
    current.cancel_check_job(&job, 120).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.job_terminal_mismatches, 1);
    assert!(!report.metadata_clear());
    candidate.queue_check_job(&job, 100).await?;
    candidate.cancel_check_job(&job, 110).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.job_terminal_mismatches, 1);
    assert!(!report.metadata_clear());
    current.close().await;
    candidate.close().await;
    Ok(())
}

#[tokio::test]
async fn manual_cancellation_is_not_restore_quarantine_even_at_same_timestamp() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    }
    let job = JobId::parse("pending")?;
    current.queue_check_job(&job, 100).await?;
    candidate.queue_check_job(&job, 100).await?;
    candidate.cancel_check_job(&job, 100).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    // Matching timestamps no longer make an operator cancellation a restore.
    assert_eq!(report.job_terminal_mismatches, 1);
    assert_eq!(report.job_history_mismatches, 1);
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());
    let unrelated = JobId::parse("unrelated")?;
    candidate.queue_check_job(&unrelated, 100).await?;
    candidate.cancel_check_job(&unrelated, 100).await?;
    assert_eq!(
        current
            .audit_restore_candidate(&mut candidate)
            .await?
            .job_terminal_mismatches,
        2
    );
    current.close().await;
    candidate.close().await;
    Ok(())
}

#[tokio::test]
async fn missing_or_changed_terminal_run_prevents_agreement() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    }
    current
        .append_event(&event("terminal", 1, RunState::Queued)?)
        .await?;
    current
        .append_event(&event("terminal", 2, RunState::Completed)?)
        .await?;
    let missing = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(missing.run_terminal_mismatches, 1);
    assert!(!missing.metadata_clear());
    candidate
        .append_event(&event("terminal", 1, RunState::Queued)?)
        .await?;
    candidate
        .append_event(&event("terminal", 2, RunState::Failed)?)
        .await?;
    let different = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(different.run_terminal_mismatches, 1);
    assert!(!different.metadata_clear());
    Ok(())
}

#[tokio::test]
async fn exact_grant_quarantine_does_not_hide_unrelated_revocations() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    seed(&mut current).await?;
    seed(&mut candidate).await?;
    let run = RunId::parse("r")?;
    candidate
        .revoke_replay(42, &run, &ClientId::parse("ui")?)
        .await?;
    assert!(
        current
            .audit_restore_candidate(&mut candidate)
            .await?
            .metadata_clear()
    );
    let foreign = ClientId::parse("unrelated")?;
    candidate.grant_replay(42, &run, &foreign).await?;
    candidate.revoke_replay(42, &run, &foreign).await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.unexpected_terminal, 1);
    assert!(!report.metadata_clear());
    Ok(())
}

#[tokio::test]
async fn missing_current_preference_is_not_metadata_agreement() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    seed(&mut current).await?;
    seed(&mut candidate).await?;
    candidate
        .revoke_replay(42, &RunId::parse("r")?, &ClientId::parse("ui")?)
        .await?;
    candidate
        .clear_owner_preference(42, &PreferenceScope::Global, SettingKey::Theme)
        .await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(
        (report.stale_preferences, report.missing_preferences),
        (0, 1)
    );
    assert!(!report.metadata_clear());
    assert!(!report.restore_authorized());
    Ok(())
}

#[tokio::test]
async fn equal_terminal_projection_does_not_hide_changed_run_prefix() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
        db.append_event(&event("same", 1, RunState::Queued)?)
            .await?;
    }
    current
        .append_event(&event("same", 2, RunState::Preparing)?)
        .await?;
    candidate
        .append_event(&event("same", 2, RunState::Model)?)
        .await?;
    for db in [&mut current, &mut candidate] {
        db.append_event(&event("same", 3, RunState::Completed)?)
            .await?;
    }
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(report.run_terminal_mismatches, 0);
    assert_eq!(report.run_history_mismatches, 1);
    assert!(!report.metadata_clear());
    Ok(())
}

#[tokio::test]
async fn absent_pending_histories_prevent_agreement() -> TestResult {
    let a = private_dir()?;
    let b = private_dir()?;
    let mut current = Instance::initialize(a.path()).await?;
    let mut candidate = Instance::initialize(b.path()).await?;
    for db in [&mut current, &mut candidate] {
        db.bind_local_owner(42, &OwnerId::parse("alice")?).await?;
    }
    current
        .append_event(&event("pending", 1, RunState::Queued)?)
        .await?;
    current
        .queue_check_job(&JobId::parse("pending-job")?, 100)
        .await?;
    let report = current.audit_restore_candidate(&mut candidate).await?;
    assert_eq!(
        (
            report.run_terminal_mismatches,
            report.job_terminal_mismatches
        ),
        (0, 0)
    );
    assert_eq!(
        (report.run_history_mismatches, report.job_history_mismatches),
        (1, 1)
    );
    assert!(!report.metadata_clear());
    Ok(())
}
