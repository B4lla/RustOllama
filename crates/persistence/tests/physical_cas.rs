use ai_domain::{OwnerId, WorkspaceId};
use ai_persistence::*;
use sha2::{Digest, Sha256};
use std::{error::Error, fs};
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
fn blob(data: &[u8]) -> VerifiedBlob {
    VerifiedBlob {
        hash: Sha256::digest(data).into(),
        bytes: data.len() as u64,
    }
}
fn object(id: &str) -> CasObject {
    CasObject {
        namespace: CasNamespace::Artifact,
        id: id.into(),
    }
}
fn limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 1024,
        max_committed_bytes: 1024,
        max_entries: 32,
    }
}
fn audit() -> CasAuditLimits {
    CasAuditLimits {
        max_entries: 32,
        max_verify_bytes: 1024,
    }
}
fn filename(h: [u8; 32]) -> String {
    h.iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat()
}
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    db.create_workspace(UID, &WorkspaceId::parse("w")?).await?;
    Ok((dir, db))
}
#[tokio::test]
async fn physical_dedup_requires_full_input_and_scope_survives_reopen() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let w = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let a = object("a");
    let data = b"hello";
    let expected = blob(data);
    assert_eq!(
        db.import_cas_bytes(
            UID,
            &g,
            &a,
            expected,
            100,
            false,
            limits(),
            &data[..],
            |_| true
        )
        .await?,
        expected
    );
    assert!(
        db.read_cas_bytes(UID, &w, &a, expected.hash, 10)
            .await
            .is_err()
    );
    assert!(
        db.read_cas_bytes(UID + 1, &g, &a, expected.hash, 10)
            .await
            .is_err()
    );
    assert!(
        db.import_cas_bytes(
            UID,
            &w,
            &a,
            expected,
            101,
            false,
            limits(),
            &b"wrong"[..],
            |_| true
        )
        .await
        .is_err()
    );
    db.import_cas_bytes(
        UID,
        &w,
        &a,
        expected,
        101,
        false,
        limits(),
        &data[..],
        |_| true,
    )
    .await?;
    db.import_cas_bytes(
        UID,
        &g,
        &a,
        expected,
        100,
        false,
        limits(),
        &data[..],
        |_| true,
    )
    .await?;
    assert_eq!(fs::read_dir(dir.path().join("cas-v1/blobs"))?.count(), 1);
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_cas_bytes(UID, &w, &a, expected.hash, 5).await?,
        data
    );
    assert!(matches!(
        db.read_cas_bytes(UID, &g, &a, expected.hash, 4).await,
        Err(StoreError::CasLimit)
    ));
    assert_eq!(
        db.verify_cas_blob(UID, &g, &a, expected.hash, 5).await?,
        expected
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn cancellation_wrong_size_quota_and_tombstone_no_unlink() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let a = object("a");
    let data = b"hello";
    let expected = blob(data);
    assert!(matches!(
        db.import_cas_bytes(
            UID,
            &g,
            &a,
            expected,
            100,
            false,
            limits(),
            &data[..],
            |n| n == 0
        )
        .await,
        Err(StoreError::CasCancelled)
    ));
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &a,
            expected,
            100,
            false,
            limits(),
            &b"helloo"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(
        db.list_cas_references(UID, &g, CasNamespace::Artifact, None, 10)
            .await?
            .records
            .is_empty()
    );
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    let quota = CasPhysicalLimits {
        max_blob_bytes: 10,
        max_committed_bytes: 5,
        max_entries: 1,
    };
    db.import_cas_bytes(UID, &g, &a, expected, 100, false, quota, &data[..], |_| {
        true
    })
    .await?;
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("b"),
            blob(b"x"),
            101,
            false,
            quota,
            &b"x"[..],
            |_| true
        )
        .await
        .is_err()
    );
    db.tombstone_cas_reference(UID, &g, &a, expected.hash, 102)
        .await?;
    assert!(
        db.read_cas_bytes(UID, &g, &a, expected.hash, 5)
            .await
            .is_err()
    );
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &a,
            expected,
            103,
            false,
            limits(),
            &data[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(
        dir.path()
            .join("cas-v1/blobs")
            .join(filename(expected.hash))
            .is_file()
    );
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn audit_distinguishes_missing_corrupt_orphan_and_budget() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let a = object("a");
    let expected = blob(b"hello");
    db.import_cas_bytes(
        UID,
        &g,
        &a,
        expected,
        100,
        false,
        limits(),
        &b"hello"[..],
        |_| true,
    )
    .await?;
    let missing = blob(b"missing");
    db.record_cas_reference(
        UID,
        &g,
        &object("m"),
        BlobMetadata {
            hash: missing.hash,
            bytes: missing.bytes,
            committed_ms: 101,
        },
        101,
        false,
    )
    .await?;
    let root = dir.path().join("cas-v1/blobs");
    fs::write(root.join(filename(expected.hash)), b"wrong")?;
    let orphan = blob(b"orphan");
    fs::write(root.join(filename(orphan.hash)), b"orphan")?;
    fs::write(dir.path().join("cas-v1/staging/stale"), b"stale")?;
    assert!(matches!(
        db.read_cas_bytes(UID, &g, &a, expected.hash, 5).await,
        Err(StoreError::CasContentMismatch)
    ));
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("b"),
            expected,
            102,
            false,
            limits(),
            &b"hello"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(matches!(
        db.audit_physical_cas(
            UID,
            CasAuditLimits {
                max_entries: 32,
                max_verify_bytes: 4
            }
        )
        .await,
        Err(StoreError::CasLimit)
    ));
    let report = db.audit_physical_cas(UID, audit()).await?;
    assert_eq!(
        (
            report.tracked,
            report.corrupt,
            report.missing,
            report.untracked,
            report.staging_entries
        ),
        (2, 1, 1, 1, 1)
    );
    assert!(!report.clean());
    // Adopt existing bytes only after full supplied input and verification.
    db.import_cas_bytes(
        UID,
        &g,
        &object("orphan"),
        orphan,
        103,
        false,
        limits(),
        &b"orphan"[..],
        |_| true,
    )
    .await?;
    assert_eq!(db.audit_physical_cas(UID, audit()).await?.untracked, 0);
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn empty_physical_layout_blocks_sqlite_fixture_backup() -> TestResult {
    let dir = tempfile::tempdir()?;
    let out = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for p in [dir.path(), out.path()] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o700))?;
        }
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    let _ = db
        .import_cas_bytes(
            UID,
            &PreferenceScope::Global,
            &object("a"),
            blob(b"a"),
            100,
            false,
            limits(),
            &b"a"[..],
            |_| false,
        )
        .await;
    assert!(matches!(
        db.backup(&out.path().join("copy.sqlite3")).await,
        Err(StoreError::HistorySnapshotBlocked)
    ));
    db.close().await;
    assert!(
        Instance::backup_preflight(dir.path())
            .await?
            .fixture_blocked
    );
    Ok(())
}
#[cfg(unix)]
#[tokio::test]
async fn physical_cas_rejects_symlink_blob() -> TestResult {
    use std::os::unix::fs::symlink;
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let a = object("a");
    let expected = blob(b"hello");
    db.import_cas_bytes(
        UID,
        &g,
        &a,
        expected,
        100,
        false,
        limits(),
        &b"hello"[..],
        |_| true,
    )
    .await?;
    let file = dir
        .path()
        .join("cas-v1/blobs")
        .join(filename(expected.hash));
    fs::remove_file(&file)?;
    let external = dir.path().join("external");
    fs::write(&external, b"hello")?;
    symlink(&external, &file)?;
    assert!(matches!(
        db.read_cas_bytes(UID, &g, &a, expected.hash, 5).await,
        Err(StoreError::UnsafePath)
    ));
    assert!(db.audit_physical_cas(UID, audit()).await.is_err());
    db.close().await;
    Ok(())
}

const E: [u8; 32] = [9; 32];
fn quota(bytes: u64, refs: u64, volume: Option<CasVolumeQuota>) -> CasQuotaDraft {
    CasQuotaDraft {
        max_logical_bytes: bytes,
        max_refs: refs,
        volume,
        actor_ref: "review".into(),
        evidence_hash: E,
    }
}
fn volume(total: u64, staging: u64, blob: u64) -> CasVolumeQuota {
    CasVolumeQuota {
        max_total_bytes: total,
        max_staging_bytes: staging,
        max_blob_bytes: blob,
        max_entries: 32,
        min_free_bytes: 0,
    }
}
#[tokio::test]
async fn persistent_logical_quota_counts_aliases_and_preflights_physical_growth() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let w = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    db.record_cas_quota(UID, &g, 0, &quota(10, 3, Some(volume(100, 30, 20))), 100)
        .await?;
    db.record_cas_quota(UID, &w, 0, &quota(5, 1, None), 100)
        .await?;
    let data = b"hello";
    let b = blob(data);
    db.import_cas_bytes(
        UID,
        &g,
        &object("a"),
        b,
        101,
        false,
        limits(),
        &data[..],
        |_| true,
    )
    .await?;
    db.import_cas_bytes(
        UID,
        &w,
        &object("a"),
        b,
        102,
        false,
        limits(),
        &data[..],
        |_| true,
    )
    .await?;
    let gs = db.cas_quota_status(UID, &g, 102).await?;
    assert_eq!((gs.refs, gs.logical_bytes), (2, 10));
    assert_eq!(db.cas_quota_status(UID, &w, 102).await?.refs, 1);
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("b"),
            blob(b"x"),
            103,
            false,
            limits(),
            &b"x"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(
        db.record_cas_reference(
            UID,
            &w,
            &object("b"),
            BlobMetadata {
                hash: b.hash,
                bytes: b.bytes,
                committed_ms: 101
            },
            103,
            false
        )
        .await
        .is_err()
    );
    assert_eq!(fs::read_dir(dir.path().join("cas-v1/blobs"))?.count(), 1);
    db.record_cas_quota(UID, &g, 1, &quota(4, 1, Some(volume(100, 30, 20))), 104)
        .await?;
    assert!(db.cas_quota_status(UID, &g, 104).await?.over_quota);
    assert!(
        db.record_cas_quota(UID, &g, 1, &quota(100, 10, Some(volume(100, 30, 20))), 105)
            .await
            .is_err()
    );
    db.tombstone_cas_reference(UID, &w, &object("a"), b.hash, 105)
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.cas_quota_status(UID, &g, 105).await?.logical_bytes, 5);
    assert!(db.cas_quota_status(UID + 1, &g, 105).await.is_err());
    db.tombstone_cas_reference(UID, &g, &object("a"), b.hash, 106)
        .await?;
    assert!(!db.cas_quota_status(UID, &g, 106).await?.over_quota);
    let receipts = db
        .list_cas_retirement_receipts(UID, &w, CasNamespace::Artifact, None, 10)
        .await?;
    assert_eq!(
        (
            receipts[0].hash,
            receipts[0].created_ms,
            receipts[0].retired_ms
        ),
        (b.hash, 102, 105)
    );
    assert!(
        dir.path()
            .join("cas-v1/blobs")
            .join(filename(b.hash))
            .is_file()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn volume_quota_charges_staging_peak_and_free_space_margin() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    db.record_cas_quota(UID, &g, 0, &quota(100, 10, Some(volume(8, 5, 5))), 100)
        .await?;
    let b = blob(b"hello");
    db.import_cas_bytes(
        UID,
        &g,
        &object("a"),
        b,
        101,
        false,
        limits(),
        &b"hello"[..],
        |_| true,
    )
    .await?;
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("alias"),
            b,
            102,
            false,
            limits(),
            &b"hello"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("b"),
            blob(b"four"),
            102,
            false,
            limits(),
            &b"four"[..],
            |_| true
        )
        .await
        .is_err()
    );
    let mut v = volume(20, 10, 5);
    v.min_free_bytes = i64::MAX as u64;
    db.record_cas_quota(UID, &g, 1, &quota(100, 10, Some(v)), 103)
        .await?;
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("b"),
            blob(b"x"),
            104,
            false,
            limits(),
            &b"x"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert_eq!(fs::read_dir(dir.path().join("cas-v1/blobs"))?.count(), 1);
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn reviewed_retirement_rechecks_pin_lease_and_receipt() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    let a = object("a");
    let b = blob(b"hello");
    db.import_cas_bytes(UID, &g, &a, b, 100, false, limits(), &b"hello"[..], |_| {
        true
    })
    .await?;
    let candidate = db
        .review_cas_retirement(UID, &g, CasNamespace::Artifact, 100, 101, None, 10)
        .await?
        .remove(0);
    db.set_cas_pin(UID, &g, &a, b.hash, false, true).await?;
    assert!(
        db.retire_reviewed_cas_reference(UID, &g, &candidate, 102)
            .await
            .is_err()
    );
    db.set_cas_pin(UID, &g, &a, b.hash, true, false).await?;
    db.acquire_cas_lease(UID, &g, &a, b.hash, "lease", 103, 104)
        .await?;
    assert!(
        db.review_cas_retirement(UID, &g, CasNamespace::Artifact, 105, 106, None, 10)
            .await?
            .is_empty()
    );
    assert!(
        db.retire_reviewed_cas_reference(UID, &g, &candidate, 106)
            .await
            .is_err()
    );
    db.release_cas_lease(UID, &g, &a, b.hash, "lease", 103, 107)
        .await?;
    assert!(
        db.retire_reviewed_cas_reference(UID, &g, &candidate, 106)
            .await
            .is_err()
    );
    db.retire_reviewed_cas_reference(UID, &g, &candidate, 108)
        .await?;
    assert!(
        db.retire_reviewed_cas_reference(UID, &g, &candidate, 109)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_cas_retirement_receipts(UID, &g, CasNamespace::Artifact, None, 10)
            .await?[0]
            .hash,
        b.hash
    );
    assert_eq!(
        db.preview_cas_cleanup(UID, audit())
            .await?
            .tracked_unreferenced,
        1
    );
    db.close().await;
    Ok(())
}
async fn orphan_fixture() -> std::result::Result<
    (
        tempfile::TempDir,
        Instance,
        VerifiedBlob,
        CasOrphanCandidate,
    ),
    Box<dyn Error>,
> {
    let (dir, mut db) = fixture().await?;
    let g = PreferenceScope::Global;
    db.import_cas_bytes(
        UID,
        &g,
        &object("tracked"),
        blob(b"a"),
        100,
        false,
        limits(),
        &b"a"[..],
        |_| true,
    )
    .await?;
    let b = blob(b"orphan");
    fs::write(
        dir.path().join("cas-v1/blobs").join(filename(b.hash)),
        b"orphan",
    )?;
    let c = db
        .preview_cas_cleanup(UID, audit())
        .await?
        .candidates
        .remove(0);
    Ok((dir, db, b, c))
}
#[tokio::test]
async fn orphan_sweep_requires_grace_review_and_never_touches_registered_blobs() -> TestResult {
    let (dir, mut db, b, c) = orphan_fixture().await?;
    let g = PreferenceScope::Global;
    let mut invalid = c.clone();
    invalid.preview_hash = E;
    assert!(
        db.mark_cas_orphan(UID, "mark", &invalid, 101, audit())
            .await
            .is_err()
    );
    let m = db.mark_cas_orphan(UID, "mark", &c, 101, audit()).await?;
    assert!(
        db.review_cas_orphan_sweep(UID, &m, m.eligible_ms - 1, audit())
            .await
            .is_err()
    );
    assert!(
        db.sweep_cas_orphan(UID, &m, E, E, m.eligible_ms, audit())
            .await
            .is_err()
    );
    let review = db
        .review_cas_orphan_sweep(UID, &m, m.eligible_ms, audit())
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let s = db
        .sweep_cas_orphan(UID, &m, review, E, m.eligible_ms, audit())
        .await?;
    assert_eq!(s.state, CasOrphanState::AbsenceObserved);
    assert!(
        !dir.path()
            .join("cas-v1/blobs")
            .join(filename(b.hash))
            .exists()
    );
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    assert!(
        db.sweep_cas_orphan(UID, &m, review, E, m.eligible_ms + 1, audit())
            .await
            .is_err()
    );
    assert_eq!(
        db.read_cas_bytes(UID, &g, &object("tracked"), blob(b"a").hash, 1)
            .await?,
        b"a"
    );
    db.import_cas_bytes(
        UID,
        &g,
        &object("new"),
        b,
        m.eligible_ms + 1,
        false,
        limits(),
        &b"orphan"[..],
        |_| true,
    )
    .await?;
    assert!(
        db.preview_cas_cleanup(UID, audit())
            .await?
            .candidates
            .is_empty()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn orphan_mark_invalidated_by_adoption_and_corruption() -> TestResult {
    let (dir, mut db, b, c) = orphan_fixture().await?;
    let g = PreferenceScope::Global;
    let m = db.mark_cas_orphan(UID, "mark", &c, 101, audit()).await?;
    let path = dir.path().join("cas-v1/blobs").join(filename(b.hash));
    fs::write(&path, b"broken")?;
    assert!(
        db.review_cas_orphan_sweep(UID, &m, m.eligible_ms, audit())
            .await
            .is_err()
    );
    fs::write(&path, b"orphan")?;
    let review = db
        .review_cas_orphan_sweep(UID, &m, m.eligible_ms, audit())
        .await?;
    db.import_cas_bytes(
        UID,
        &g,
        &object("adopt"),
        b,
        m.eligible_ms,
        false,
        limits(),
        &b"orphan"[..],
        |_| true,
    )
    .await?;
    assert!(
        db.sweep_cas_orphan(UID, &m, review, E, m.eligible_ms + 1, audit())
            .await
            .is_err()
    );
    db.cancel_cas_orphan_mark(UID, &m, E, m.eligible_ms + 1)
        .await?;
    assert_eq!(
        db.cas_orphan_status(UID, "mark").await?.state,
        CasOrphanState::Cancelled
    );
    assert_eq!(
        db.read_cas_bytes(UID, &g, &object("adopt"), b.hash, 10)
            .await?,
        b"orphan"
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn pending_sweep_blocks_adoption_and_recovery_never_unlinks() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let (dir, mut db, b, c) = orphan_fixture().await?;
    let g = PreferenceScope::Global;
    let m = db.mark_cas_orphan(UID, "mark", &c, 101, audit()).await?;
    let review = db
        .review_cas_orphan_sweep(UID, &m, m.eligible_ms, audit())
        .await?;
    db.close().await;
    // Crash fixture: persist intent, deliberately omit filesystem effect and receipt.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("INSERT INTO cas_orphan_sweep VALUES('alice','mark',?,?,?)")
        .bind(review.as_slice())
        .bind(E.as_slice())
        .bind(m.eligible_ms as i64)
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.list_cas_orphan_status(UID, None, 10).await?[0].state,
        CasOrphanState::SweepPending
    );
    assert_eq!(db.audit_physical_cas(UID, audit()).await?.pending_sweeps, 1);
    assert!(
        db.import_cas_bytes(
            UID,
            &g,
            &object("adopt"),
            b,
            m.eligible_ms + 1,
            false,
            limits(),
            &b"orphan"[..],
            |_| true
        )
        .await
        .is_err()
    );
    assert!(
        db.record_cas_reference(
            UID,
            &g,
            &object("adopt"),
            BlobMetadata {
                hash: b.hash,
                bytes: b.bytes,
                committed_ms: m.eligible_ms
            },
            m.eligible_ms + 1,
            false
        )
        .await
        .is_err()
    );
    assert!(
        db.cancel_cas_orphan_mark(UID, &m, E, m.eligible_ms + 1)
            .await
            .is_err()
    );
    let state = db
        .reconcile_cas_orphan_sweep(UID, &m, E, m.eligible_ms + 1, audit())
        .await?;
    assert_eq!(state.state, CasOrphanState::Retained);
    assert!(
        dir.path()
            .join("cas-v1/blobs")
            .join(filename(b.hash))
            .is_file()
    );
    let c2 = db
        .preview_cas_cleanup(UID, audit())
        .await?
        .candidates
        .remove(0);
    let m2 = db
        .mark_cas_orphan(UID, "mark2", &c2, m.eligible_ms + 2, audit())
        .await?;
    assert_eq!(m2.eligible_ms, m.eligible_ms + 2 + CAS_ORPHAN_GRACE_MS);
    assert!(
        db.review_cas_orphan_sweep(UID, &m2, m.eligible_ms + 3, audit())
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn missing_orphan_with_pending_sweep_is_not_clean_until_reconciled() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let (dir, mut db, b, c) = orphan_fixture().await?;
    let m = db.mark_cas_orphan(UID, "mark", &c, 101, audit()).await?;
    let review = db
        .review_cas_orphan_sweep(UID, &m, m.eligible_ms, audit())
        .await?;
    db.close().await;
    // Crash fixture: intent committed, unlink happened, receipt missing.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("INSERT INTO cas_orphan_sweep VALUES('alice','mark',?,?,?)")
        .bind(review.as_slice())
        .bind(E.as_slice())
        .bind(m.eligible_ms as i64)
        .execute(&pool)
        .await?;
    pool.close().await;
    fs::remove_file(dir.path().join("cas-v1/blobs").join(filename(b.hash)))?;
    let mut db = Instance::open(dir.path()).await?;
    let report = db.audit_physical_cas(UID, audit()).await?;
    assert_eq!(report.untracked, 0);
    assert!(!report.clean());
    assert!(
        db.reconcile_cas_orphan_sweep(UID, &m, E, m.eligible_ms - 1, audit())
            .await
            .is_err()
    );
    let status = db
        .reconcile_cas_orphan_sweep(UID, &m, E, m.eligible_ms + 1, audit())
        .await?;
    assert_eq!(status.state, CasOrphanState::AbsenceObserved);
    assert!(db.audit_physical_cas(UID, audit()).await?.clean());
    db.close().await;
    Ok(())
}
