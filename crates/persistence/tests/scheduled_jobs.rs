use ai_domain::{JobId, OwnerId, WorkspaceId};
use ai_persistence::{
    BlobMetadata, CasNamespace, CasObject, Instance, MissedPolicy, PlannedOccurrence,
    PreferenceScope, ScheduleArtifact, ScheduleDraft, ScheduleRule, ScheduleTarget, ScheduledState,
    StoreError,
};
use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
use std::error::Error;

type TestResult = Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const HASH: [u8; 32] = [7; 32];
async fn fixture() -> Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    // Exercise the same metadata producer used by other offline consumers.
    db.record_cas_reference(
        UID,
        &PreferenceScope::Global,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "prompt".into(),
        },
        BlobMetadata {
            hash: HASH,
            bytes: 10,
            committed_ms: 100,
        },
        100,
        false,
    )
    .await?;
    Ok((dir, db))
}
fn draft() -> ScheduleDraft {
    ScheduleDraft {
        rule: ScheduleRule::Once,
        timezone: "UTC".into(),
        missed: MissedPolicy::Skip,
        policy_hash: HASH,
        prompt: ScheduleArtifact {
            id: "prompt".into(),
            hash: HASH,
        },
        snapshot: None,
        target: ScheduleTarget::Local("model".into()),
        time_budget_ms: 1000,
        token_budget: 100,
        max_attempts: 2,
    }
}
fn occurrence(due: u64, key: &str) -> PlannedOccurrence {
    PlannedOccurrence {
        due_ms: due,
        latest_start_ms: due + 10,
        expires_ms: due + 20,
        idempotency_key: key.into(),
    }
}
#[tokio::test]
async fn paused_draft_revision_retirement_and_reopen() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let job = JobId::parse("job")?;
    db.create_schedule_draft(UID, &scope, &job, &draft(), &[occurrence(200, "a")], 110)
        .await?;
    assert!(
        db.tombstone_cas_reference(
            UID,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: "prompt".into()
            },
            HASH,
            120
        )
        .await
        .is_err()
    );
    assert!(
        db.revise_schedule_draft(UID, &scope, &job, 1, &draft(), &[occurrence(300, "b")], 120)
            .await
            .is_err()
    );
    assert!(db.retire_schedule(UID, &scope, &job, 1, 120).await.is_err());
    db.cancel_schedule_occurrence(UID, &scope, &job, 1, 200, 120)
        .await?;
    assert_eq!(
        db.revise_schedule_draft(UID, &scope, &job, 1, &draft(), &[occurrence(300, "b")], 130)
            .await?,
        2
    );
    assert!(
        db.cancel_schedule_occurrence(UID, &scope, &job, 1, 300, 140)
            .await
            .is_err()
    );
    db.cancel_schedule_occurrence(UID, &scope, &job, 2, 300, 140)
        .await?;
    db.retire_schedule(UID, &scope, &job, 2, 150).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let jobs = db.list_scheduled_jobs(UID, &scope, None, 10).await?;
    assert_eq!(jobs.records.len(), 1);
    assert!(jobs.records[0].paused);
    assert_eq!(jobs.records[0].revision, 2);
    assert_eq!(jobs.records[0].deleted_ms, Some(150));
    let first = db
        .list_schedule_occurrences(UID, &scope, &job, None, 1)
        .await?;
    assert_eq!(first.next, Some(200));
    assert_eq!(first.records[0].state, ScheduledState::Cancelled);
    let second = db
        .list_schedule_occurrences(UID, &scope, &job, first.next, 1)
        .await?;
    assert_eq!(second.records[0].revision, 2);
    assert_eq!(second.records[0].attempts, 0);
    assert_eq!(second.next, None);
    assert!(
        db.create_schedule_draft(UID, &scope, &job, &draft(), &[occurrence(400, "c")], 160)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn invalid_scope_reference_and_duplicate_key_rollback() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    let wrong = PreferenceScope::Workspace(WorkspaceId::parse("missing")?);
    assert!(matches!(
        db.list_scheduled_jobs(UID + 1, &scope, None, 1).await,
        Err(StoreError::InvalidScope)
    ));
    assert!(
        db.create_schedule_draft(UID, &wrong, &a, &draft(), &[occurrence(200, "a")], 110)
            .await
            .is_err()
    );
    let mut invalid = draft();
    invalid.prompt.hash = [8; 32];
    assert!(
        db.create_schedule_draft(UID, &scope, &a, &invalid, &[occurrence(200, "a")], 110)
            .await
            .is_err()
    );
    assert!(
        db.list_scheduled_jobs(UID, &scope, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.create_schedule_draft(UID, &scope, &a, &draft(), &[occurrence(200, "a")], 110)
        .await?;
    let mut recurring = draft();
    recurring.rule = ScheduleRule::Recurring("FREQ=DAILY".into());
    assert!(
        db.create_schedule_draft(
            UID,
            &scope,
            &b,
            &recurring,
            &[occurrence(300, "unique"), occurrence(400, "a")],
            110
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.list_scheduled_jobs(UID, &scope, None, 10)
            .await?
            .records
            .len(),
        1
    );
    assert!(
        db.list_schedule_occurrences(UID, &scope, &b, None, 1)
            .await
            .is_err()
    );
    assert!(db.list_scheduled_jobs(UID, &scope, None, 65).await.is_err());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn failed_revision_preserves_old_history_and_job_page_cursor() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = JobId::parse("a")?;
    let b = JobId::parse("b")?;
    db.create_schedule_draft(UID, &scope, &a, &draft(), &[occurrence(200, "a")], 110)
        .await?;
    db.create_schedule_draft(UID, &scope, &b, &draft(), &[occurrence(300, "b")], 110)
        .await?;
    db.cancel_schedule_occurrence(UID, &scope, &a, 1, 200, 120)
        .await?;
    assert!(
        db.revise_schedule_draft(UID, &scope, &a, 1, &draft(), &[occurrence(400, "b")], 130)
            .await
            .is_err()
    );
    let page = db.list_scheduled_jobs(UID, &scope, None, 1).await?;
    assert_eq!(page.records[0].revision, 1);
    assert_eq!(page.next, Some(a.clone()));
    let other = db
        .list_scheduled_jobs(UID, &scope, page.next.as_ref(), 1)
        .await?;
    assert_eq!(other.records[0].id, b);
    assert_eq!(other.next, None);
    let rows = db
        .list_schedule_occurrences(UID, &scope, &a, None, 10)
        .await?;
    assert_eq!(rows.records.len(), 1);
    assert_eq!(rows.records[0].state, ScheduledState::Cancelled);
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn rejects_bad_bounds_before_mutation() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let a = JobId::parse("a")?;
    let mut recurring = draft();
    recurring.rule = ScheduleRule::Recurring("FREQ=DAILY".into());
    for rows in [
        vec![],
        vec![occurrence(100, "past")],
        vec![occurrence(200, "same"), occurrence(300, "same")],
        vec![occurrence(300, "a"), occurrence(200, "b")],
    ] {
        assert!(
            db.create_schedule_draft(UID, &scope, &a, &recurring, &rows, 110)
                .await
                .is_err()
        );
    }
    assert!(
        db.create_schedule_draft(
            UID,
            &scope,
            &a,
            &draft(),
            &[occurrence(200, "a"), occurrence(300, "b")],
            110
        )
        .await
        .is_err()
    );
    assert!(
        db.list_scheduled_jobs(UID, &scope, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_attempt_quarantine_keeps_slot_and_pending_expiry_is_bounded() -> TestResult {
    use ai_persistence::AttemptState;
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let job = JobId::parse("a")?;
    let mut recurring = draft();
    recurring.rule = ScheduleRule::Recurring("FREQ=DAILY".into());
    db.create_schedule_draft(
        UID,
        &scope,
        &job,
        &recurring,
        &[
            occurrence(200, "a"),
            occurrence(300, "b"),
            occurrence(400, "c"),
        ],
        110,
    )
    .await?;
    db.close().await;
    // Fixture-only attempt producer; product arming/dispatch is not exposed.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("UPDATE scheduled_job SET paused=0 WHERE job_id='a'")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO scheduled_attempt VALUES('alice','a',200,1,'attempt','worker','reserved',200,200,215,NULL)").execute(&pool).await?;
    sqlx::query(
        "UPDATE scheduled_attempt SET state='running',updated_ms=201 WHERE attempt_id='attempt'",
    )
    .execute(&pool)
    .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.recover_schedule_scope(UID + 1, &scope, 500, 1)
            .await
            .is_err()
    );
    assert!(
        db.recover_schedule_scope(UID, &scope, 199, 1)
            .await
            .is_err()
    );
    let first = db.recover_schedule_scope(UID, &scope, 500, 1).await?;
    assert_eq!(
        (first.quarantined, first.expired_pending, first.more),
        (1, 0, true)
    );
    let attempt = db.list_schedule_attempts(UID, &scope, &job, 200).await?;
    assert_eq!(attempt[0].state, AttemptState::Unknown);
    assert_eq!(attempt[0].released_ms, None);
    db.pause_schedule(UID, &scope, &job, 1).await?;
    assert!(
        db.cancel_schedule_occurrence(UID, &scope, &job, 1, 200, 501)
            .await
            .is_err()
    );
    let next = db.recover_schedule_scope(UID, &scope, 500, 1).await?;
    assert_eq!(
        (next.quarantined, next.expired_pending, next.more),
        (0, 1, true)
    );
    let last = db.recover_schedule_scope(UID, &scope, 500, 128).await?;
    assert_eq!(
        (last.quarantined, last.expired_pending, last.more),
        (0, 1, false)
    );
    assert!(db.retire_schedule(UID, &scope, &job, 1, 501).await.is_err());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.list_schedule_attempts(UID, &scope, &job, 200).await?[0].state,
        AttemptState::Unknown
    );
    assert_eq!(
        db.list_schedule_occurrences(UID, &scope, &job, None, 10)
            .await?
            .records[1]
            .state,
        ScheduledState::Expired
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn timing_review_distinguishes_skip_run_once_and_manual_missed() -> TestResult {
    use ai_persistence::ScheduleWindow;
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let skip = JobId::parse("skip")?;
    let once = JobId::parse("once")?;
    let catchup = JobId::parse("catchup")?;
    let mut recurring = draft();
    recurring.rule = ScheduleRule::Recurring("FREQ=DAILY".into());
    db.create_schedule_draft(
        UID,
        &scope,
        &skip,
        &recurring,
        &[occurrence(200, "s1"), occurrence(300, "s2")],
        110,
    )
    .await?;
    db.create_schedule_draft(
        UID,
        &scope,
        &once,
        &draft(),
        &[occurrence(200, "once1")],
        110,
    )
    .await?;
    recurring.missed = MissedPolicy::RunOnce;
    db.create_schedule_draft(
        UID,
        &scope,
        &catchup,
        &recurring,
        &[
            PlannedOccurrence {
                due_ms: 200,
                latest_start_ms: 210,
                expires_ms: 500,
                idempotency_key: "r1".into(),
            },
            PlannedOccurrence {
                due_ms: 205,
                latest_start_ms: 215,
                expires_ms: 500,
                idempotency_key: "r2".into(),
            },
        ],
        110,
    )
    .await?;
    let at = db
        .review_schedule_timing(UID, &scope, &skip, 1, 210)
        .await?;
    assert_eq!(at.entries[0].window, ScheduleWindow::DueWindow);
    assert_eq!(at.next_wakeup_ms, Some(211));
    assert!(at.paused);
    let at = db
        .review_schedule_timing(UID, &scope, &skip, 1, 211)
        .await?;
    assert_eq!(at.entries[0].window, ScheduleWindow::SkipCandidate);
    assert_eq!(
        db.list_schedule_occurrences(UID, &scope, &skip, None, 10)
            .await?
            .records[0]
            .state,
        ScheduledState::Pending
    );
    assert!(
        db.close_reviewed_missed_occurrences(UID, &scope, &skip, 1, 212, at.digest)
            .await
            .is_err()
    );
    let closed = db
        .close_reviewed_missed_occurrences(UID, &scope, &skip, 1, 211, at.digest)
        .await?;
    assert_eq!((closed.skipped, closed.expired), (1, 0));
    assert!(
        db.close_reviewed_missed_occurrences(UID, &scope, &skip, 1, 211, at.digest)
            .await
            .is_err()
    );
    let manual = db
        .review_schedule_timing(UID, &scope, &once, 1, 211)
        .await?;
    assert_eq!(manual.entries[0].window, ScheduleWindow::MissedManual);
    assert_eq!(
        db.close_reviewed_missed_occurrences(UID, &scope, &once, 1, 211, manual.digest)
            .await?
            .skipped,
        0
    );
    let run_once = db
        .review_schedule_timing(UID, &scope, &catchup, 1, 216)
        .await?;
    assert_eq!(
        run_once
            .entries
            .iter()
            .map(|e| e.window)
            .collect::<Vec<_>>(),
        vec![ScheduleWindow::Superseded, ScheduleWindow::CatchUpReview]
    );
    assert_eq!(
        db.close_reviewed_missed_occurrences(UID, &scope, &catchup, 1, 216, run_once.digest)
            .await?
            .skipped,
        1
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.review_schedule_timing(UID, &scope, &catchup, 1, 215)
            .await
            .is_err()
    );
    assert_eq!(
        db.review_schedule_timing(UID, &scope, &catchup, 1, 216)
            .await?
            .entries[1]
            .window,
        ScheduleWindow::CatchUpReview
    );
    let expired = db
        .review_schedule_timing(UID, &scope, &catchup, 1, 500)
        .await?;
    assert_eq!(
        db.close_reviewed_missed_occurrences(UID, &scope, &catchup, 1, 500, expired.digest)
            .await?
            .expired,
        1
    );
    assert!(
        db.list_scheduled_jobs(UID, &scope, None, 10)
            .await?
            .records
            .iter()
            .all(|j| j.paused)
    );
    assert_eq!(
        db.list_schedule_occurrences(UID, &scope, &catchup, None, 10)
            .await?
            .records[1]
            .state,
        ScheduledState::Expired
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn schedule_payload_preflight_rejects_missing_corrupt_provider_and_stale_review() -> TestResult
{
    use ai_persistence::{CasPhysicalLimits, VerifiedBlob};
    use sha2::{Digest, Sha256};
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Global;
    let job = JobId::parse("physical")?;
    let bytes = b"local prompt";
    let hash: [u8; 32] = Sha256::digest(bytes).into();
    let limits = CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    };
    db.import_cas_bytes(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "physical-prompt".into(),
        },
        VerifiedBlob {
            hash,
            bytes: bytes.len() as u64,
        },
        105,
        false,
        limits,
        bytes.as_slice(),
        |_| true,
    )
    .await?;
    let mut d = draft();
    d.prompt = ScheduleArtifact {
        id: "physical-prompt".into(),
        hash,
    };
    db.create_schedule_draft(UID, &scope, &job, &d, &[occurrence(200, "p1")], 110)
        .await?;
    let review = db.review_schedule_timing(UID, &scope, &job, 1, 120).await?;
    let proof = db
        .verify_schedule_payload(UID, &scope, &job, 1, 120, review.digest, None, 100, 0)
        .await?;
    assert_eq!(proof.prompt_bytes, bytes.len() as u64);
    assert_eq!(proof.snapshot_bytes, None);
    assert!(
        db.verify_schedule_payload(UID, &scope, &job, 1, 121, review.digest, None, 100, 0)
            .await
            .is_err()
    );
    assert!(
        db.verify_schedule_payload(UID, &scope, &job, 1, 120, review.digest, None, 1, 0)
            .await
            .is_err()
    );
    let filename = hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    let blob = dir.path().join("cas-v1/blobs").join(filename);
    std::fs::write(&blob, b"wrong")?;
    assert!(
        db.verify_schedule_payload(UID, &scope, &job, 1, 120, review.digest, None, 100, 0)
            .await
            .is_err()
    );
    std::fs::write(&blob, bytes)?;
    let legacy = JobId::parse("legacy")?;
    db.create_schedule_draft(
        UID,
        &scope,
        &legacy,
        &draft(),
        &[occurrence(200, "legacy1")],
        110,
    )
    .await?;
    let legacy_review = db
        .review_schedule_timing(UID, &scope, &legacy, 1, 120)
        .await?;
    assert!(
        db.verify_schedule_payload(
            UID,
            &scope,
            &legacy,
            1,
            120,
            legacy_review.digest,
            None,
            100,
            0
        )
        .await
        .is_err()
    );
    let provider = JobId::parse("provider")?;
    d.target = ScheduleTarget::Provider {
        model: "model".into(),
        account: "account".into(),
    };
    db.create_schedule_draft(
        UID,
        &scope,
        &provider,
        &d,
        &[occurrence(200, "provider1")],
        110,
    )
    .await?;
    let provider_review = db
        .review_schedule_timing(UID, &scope, &provider, 1, 120)
        .await?;
    assert!(
        db.verify_schedule_payload(
            UID,
            &scope,
            &provider,
            1,
            120,
            provider_review.digest,
            None,
            100,
            0
        )
        .await
        .is_err()
    );
    assert!(
        db.verify_schedule_payload(UID + 1, &scope, &job, 1, 120, review.digest, None, 100, 0)
            .await
            .is_err()
    );
    db.cancel_schedule_occurrence(UID, &scope, &job, 1, 200, 121)
        .await?;
    assert!(
        db.verify_schedule_payload(UID, &scope, &job, 1, 120, review.digest, None, 100, 0)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
