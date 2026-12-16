use ai_domain::{OwnerId, ProjectId, WorkspaceId};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
fn artifact(id: &str) -> ScheduleArtifact {
    ScheduleArtifact {
        id: id.into(),
        hash: H,
    }
}
async fn fixture()
-> std::result::Result<(tempfile::TempDir, Instance, WorkspaceId, ProjectId), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    let w = WorkspaceId::parse("w")?;
    let p = ProjectId::parse("p")?;
    db.create_workspace(UID, &w).await?;
    db.create_project(UID, &p, &w).await?;
    let ws = PreferenceScope::Workspace(w.clone());
    for (namespace, id) in [
        (CasNamespace::Revision, "manifest"),
        (CasNamespace::Revision, "delta"),
        (CasNamespace::Artifact, "patch"),
    ] {
        db.record_cas_reference(
            UID,
            &ws,
            &CasObject {
                namespace,
                id: id.into(),
            },
            BlobMetadata {
                hash: H,
                bytes: 10,
                committed_ms: 100,
            },
            100,
            false,
        )
        .await?;
    }
    db.record_cas_reference(
        UID,
        &PreferenceScope::Project(p.clone()),
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "profile".into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 100,
        },
        100,
        false,
    )
    .await?;
    db.append_workspace_revision(UID, &w, None, "r1", false, &artifact("manifest"), 101)
        .await?;
    Ok((dir, db, w, p))
}
#[tokio::test]
async fn roots_and_delta_same_epoch_and_retirement() -> TestResult {
    let (dir, mut db, w, p) = fixture().await?;
    let mut root = RootDraft {
        id: "root".into(),
        identity_hash: H,
        policy_hash: H,
        review_ref: "review".into(),
        retired: false,
    };
    assert_eq!(db.append_project_root(UID, &p, 0, &root, 102).await?, 1);
    root.identity_hash = [8; 32];
    assert!(
        db.append_project_root(UID, &p, 1, &root, 103)
            .await
            .is_err()
    );
    root.identity_hash = H;
    root.retired = true;
    assert_eq!(db.append_project_root(UID, &p, 1, &root, 103).await?, 2);
    root.retired = false;
    assert!(
        db.append_project_root(UID, &p, 2, &root, 104)
            .await
            .is_err()
    );
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let next = db
        .append_workspace_revision(
            UID,
            &w,
            Some(&head),
            "r2",
            false,
            &artifact("manifest"),
            105,
        )
        .await?;
    let mut delta = DeltaDraft {
        id: "d".into(),
        base: "r1".into(),
        target: "r2".into(),
        manifest: artifact("delta"),
    };
    db.record_workspace_delta(UID, &w, &delta, 106).await?;
    db.append_workspace_revision(UID, &w, Some(&next), "r3", true, &artifact("manifest"), 107)
        .await?;
    delta.id = "cross".into();
    delta.target = "r3".into();
    assert!(
        db.record_workspace_delta(UID, &w, &delta, 108)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(db.list_project_roots(UID, &p, None, 10).await?.records[0].retired);
    db.close().await;
    Ok(())
}
fn snapshot(w: &WorkspaceId, k: &NodeKey) -> SnapshotDraft {
    SnapshotDraft {
        id: "snap".into(),
        workspace: w.clone(),
        revision: "r1".into(),
        node: k.clone(),
        work_ref: "attempt".into(),
        policy_hash: H,
        bytes: 10,
        acquired_ms: 105,
        expires_ms: 150,
    }
}
fn transfer() -> TransferDraft {
    TransferDraft {
        id: "receipt".into(),
        manifest_hash: H,
        bytes_received: 10,
        status: TransferStatus::Verified,
        evidence_hash: H,
    }
}
#[tokio::test]
async fn snapshot_receipt_patch_review_and_release() -> TestResult {
    let (dir, mut db, w, _) = fixture().await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 102, 300)
        .await?;
    let s = snapshot(&w, &k);
    db.record_snapshot_lease(UID, &s).await?;
    let d = PatchDraft {
        id: "patch".into(),
        snapshot_id: s.id.clone(),
        base_revision: s.revision.clone(),
        patch: artifact("patch"),
        precondition_hash: H,
        postcondition_hash: H,
        evidence_hash: H,
    };
    assert!(db.record_patch_bundle(UID, &w, &d, 106).await.is_err());
    let mut t = transfer();
    t.bytes_received = 9;
    assert!(db.record_transfer_receipt(UID, &s, &t, 106).await.is_err());
    db.record_transfer_receipt(UID, &s, &transfer(), 106)
        .await?;
    db.record_patch_bundle(UID, &w, &d, 107).await?;
    let review = PatchReviewDraft {
        id: "review".into(),
        actor_ref: "actor".into(),
        decision: PatchDecision::Accepted,
        review_hash: H,
    };
    let mut changed = d.clone();
    changed.postcondition_hash = [9; 32];
    assert!(
        db.record_patch_review(UID, &w, &changed, &review, 108)
            .await
            .is_err()
    );
    db.record_patch_review(UID, &w, &d, &review, 108).await?;
    assert!(db.record_snapshot_release(UID, &s, H, 106).await.is_err());
    db.record_snapshot_release(UID, &s, H, 160).await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.list_patch_bundles(UID, &w, None, 10).await?.records[0].state,
        PatchState::Accepted
    );
    assert_eq!(
        db.list_snapshot_leases(UID, &w, None, 10).await?.records[0].released_ms,
        Some(160)
    );
    db.close().await;
    Ok(())
}
fn profile() -> TestProfileDraft {
    TestProfileDraft {
        id: "profile".into(),
        profile: artifact("profile"),
        policy_hash: H,
        review_ref: "review".into(),
        os: TestOs::Linux,
        arch: TestArch::X86_64,
        timeout_ms: 100,
    }
}
fn job(w: &WorkspaceId, id: &str) -> TestJobDraft {
    TestJobDraft {
        id: id.into(),
        profile_id: "profile".into(),
        profile_revision: 1,
        workspace: w.clone(),
        revision_id: "r1".into(),
        idempotency_key: format!("key-{id}"),
        deadline_ms: 170,
    }
}
#[tokio::test]
async fn test_profile_job_idempotency_scope_timeout_and_cancel() -> TestResult {
    let (dir, mut db, w, p) = fixture().await?;
    db.append_test_profile(UID, &p, 0, &profile(), 102).await?;
    assert_eq!(
        db.current_test_profile(UID, &p, "profile")
            .await?
            .ok_or(StoreError::Integrity)?
            .os,
        TestOs::Linux
    );
    let mut j = job(&w, "a");
    j.deadline_ms = 300;
    assert!(db.record_test_job(UID, &p, &j, 103).await.is_err());
    j.deadline_ms = 170;
    assert!(db.record_test_job(UID, &p, &j, 103).await?);
    assert!(!db.record_test_job(UID, &p, &j, 103).await?);
    assert!(db.record_test_job(UID, &p, &j, 104).await.is_err());
    db.record_test_job(UID, &p, &job(&w, "b"), 104).await?;
    db.cancel_test_draft(UID, &p, "a", 105).await?;
    assert_eq!(db.recover_test_jobs(UID, &p, 169, 1).await?.expired, 0);
    assert_eq!(db.recover_test_jobs(UID, &p, 170, 1).await?.expired, 1);
    assert!(db.read_test_result(UID, &p, "b").await?.is_none());
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let page = db.list_test_jobs(UID, &p, None, 1).await?;
    assert_eq!(page.records[0].state, TestJobState::Cancelled);
    assert_eq!(
        db.list_test_jobs(UID, &p, page.next.as_deref(), 1)
            .await?
            .records[0]
            .state,
        TestJobState::Cancelled
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn recovery_keeps_both_leases_for_active_test() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let (dir, mut db, w, p) = fixture().await?;
    db.append_test_profile(UID, &p, 0, &profile(), 102).await?;
    db.record_test_job(UID, &p, &job(&w, "a"), 103).await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 103, 300)
        .await?;
    db.append_node_inventory(
        UID,
        &k,
        0,
        &InventoryDraft {
            boot_id: "boot".into(),
            hash: H,
            domains: vec![MemoryDomain {
                id: "ram".into(),
                kind: MemoryDomainKind::System,
                installed: Some(100),
                available: Some(100),
                reservable: Some(100),
                observation: CapacityObservation::Measured,
            }],
            devices: vec![],
        },
        104,
    )
    .await?;
    let l = ResourceReservation {
        id: "lease".into(),
        node: k.clone(),
        inventory: 1,
        domain: "ram".into(),
        work_ref: "attempt".into(),
        kind: ResourceKind::Test,
        bytes: 20,
        acquired_ms: 105,
        expires_ms: 150,
    };
    db.record_resource_reservation(UID, &l).await?;
    let s = snapshot(&w, &k);
    db.record_snapshot_lease(UID, &s).await?;
    db.record_transfer_receipt(UID, &s, &transfer(), 106)
        .await?;
    db.close().await;
    // SQL fixture only. No test execution or public attempt writer.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("INSERT INTO test_job_attempt VALUES('alice','a','attempt','lease','snap',?,'linux','x86_64',107)").bind(H.as_slice()).execute(&pool).await?;
    sqlx::query("INSERT INTO test_job_event VALUES('alice','a',1,'reserved',107,NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO test_job_event VALUES('alice','a',2,'running',108,NULL)")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.recover_test_jobs(UID, &p, 107, 1).await.is_err());
    assert_eq!(db.recover_test_jobs(UID, &p, 170, 1).await?.unknown, 1);
    assert_eq!(
        db.list_test_jobs(UID, &p, None, 10).await?.records[0].state,
        TestJobState::Unknown
    );
    assert!(
        db.list_snapshot_leases(UID, &w, None, 10).await?.records[0]
            .released_ms
            .is_none()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    assert!(db.cancel_test_draft(UID, &p, "a", 171).await.is_err());
    db.close().await;
    Ok(())
}

fn manifest_limits() -> WorkspaceManifestLimits {
    WorkspaceManifestLimits {
        max_files: 32,
        max_file_bytes: 65536,
        max_total_bytes: 262144,
    }
}
fn manifest_cas_limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 64,
    }
}
async fn physical_file(
    db: &mut Instance,
    w: &WorkspaceId,
    path: &str,
    id: &str,
    bytes: &[u8],
    now: u64,
) -> std::result::Result<WorkspaceFile, Box<dyn Error>> {
    use sha2::{Digest, Sha256};
    let sha256: [u8; 32] = Sha256::digest(bytes).into();
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Workspace(w.clone()),
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: id.into(),
        },
        VerifiedBlob {
            hash: sha256,
            bytes: bytes.len() as u64,
        },
        now,
        false,
        manifest_cas_limits(),
        bytes,
        |_| true,
    )
    .await?;
    Ok(WorkspaceFile {
        path: path.into(),
        object_id: id.into(),
        sha256,
        bytes: bytes.len() as u64,
        executable: false,
    })
}
async fn root_fence(
    db: &mut Instance,
    p: &ProjectId,
) -> std::result::Result<WorkspaceRootFence, Box<dyn Error>> {
    db.append_project_root(
        UID,
        p,
        0,
        &RootDraft {
            id: "root".into(),
            identity_hash: H,
            policy_hash: H,
            review_ref: "review".into(),
            retired: false,
        },
        102,
    )
    .await?;
    Ok(WorkspaceRootFence {
        root_id: "root".into(),
        revision: 1,
        identity_hash: H,
        policy_hash: H,
    })
}
#[tokio::test]
async fn managed_manifest_retains_exact_files_and_rejects_bad_paths_and_corruption() -> TestResult {
    let (dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let limits = manifest_limits();
    let a = physical_file(&mut db, &w, "src/a.rs", "file-a", b"fn a() {}", 103).await?;
    let empty = physical_file(&mut db, &w, "src/empty.rs", "file-empty", b"", 103).await?;
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert!(
        db.read_workspace_manifest(UID, &p, &w, "r1", &root, 104, limits)
            .await
            .is_err()
    );
    for path in [
        "../escape",
        "a/../b",
        "a\\b",
        "C:/file",
        "src/.env",
        "src/CON.txt",
        "src/key.pem",
        "node_modules/a",
        "src/name.",
        "/root",
        "src/naïve",
    ] {
        let mut bad = a.clone();
        bad.path = path.into();
        assert!(
            db.publish_workspace_manifest(
                UID,
                &p,
                &w,
                &root,
                Some(&head),
                "r2",
                false,
                "managed-r2",
                &[bad],
                104,
                limits,
                manifest_cas_limits()
            )
            .await
            .is_err()
        );
    }
    let mut alias = a.clone();
    alias.path = "Src/b.rs".into();
    assert!(
        db.publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "managed-r2",
            &[alias, a.clone()],
            104,
            limits,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    let mut parent = a.clone();
    parent.path = "src".into();
    assert!(
        db.publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "managed-r2",
            &[parent, a.clone()],
            104,
            limits,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.workspace_revision_head(UID, &w).await?,
        Some(head.clone())
    );
    let m = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "managed-r2",
            &[a.clone(), empty.clone()],
            104,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    assert_eq!(m.total_bytes, a.bytes);
    assert_eq!(m.files.len(), 2);
    assert!(
        db.tombstone_cas_reference(
            UID,
            &PreferenceScope::Workspace(w.clone()),
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: a.object_id.clone()
            },
            a.sha256,
            105
        )
        .await
        .is_err()
    );
    assert!(
        db.publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r3",
            false,
            "managed-r3",
            &[a.clone()],
            105,
            limits,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_workspace_manifest(UID, &p, &w, "r2", &root, 105, limits)
            .await?,
        m
    );
    let mut query = WorkspaceFileReferenceQuery {
        project: &p,
        workspace: &w,
        snapshot: &m.snapshot,
        root: &root,
        after_ordinal: 0,
        limit: 1,
        now_ms: 105,
    };
    let page = db.list_workspace_file_references(UID, &query).await?;
    assert_eq!(page.files, vec![a.clone()]);
    query.after_ordinal = page.next.ok_or(StoreError::Integrity)?;
    let next = db.list_workspace_file_references(UID, &query).await?;
    assert_eq!(next.files, vec![empty]);
    assert!(next.next.is_none());
    assert!(
        db.list_workspace_file_references(UID + 1, &query)
            .await
            .is_err()
    );
    let mut forged = m.snapshot.clone();
    forged.manifest_hash = [9; 32];
    assert!(
        db.list_workspace_file_references(
            UID,
            &WorkspaceFileReferenceQuery {
                snapshot: &forged,
                ..query
            }
        )
        .await
        .is_err()
    );
    assert!(
        db.read_workspace_manifest(UID + 1, &p, &w, "r2", &root, 105, limits)
            .await
            .is_err()
    );
    let blob = dir.path().join("cas-v1/blobs").join(
        a.sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::write(&blob, b"tampered")?;
    assert!(
        db.read_workspace_manifest(UID, &p, &w, "r2", &root, 105, limits)
            .await
            .is_err()
    );
    std::fs::write(&blob, b"fn a() {}")?;
    db.append_project_root(
        UID,
        &p,
        1,
        &RootDraft {
            id: "root".into(),
            identity_hash: H,
            policy_hash: [8; 32],
            review_ref: "review2".into(),
            retired: false,
        },
        106,
    )
    .await?;
    assert!(
        db.read_workspace_manifest(UID, &p, &w, "r2", &root, 107, limits)
            .await
            .is_err()
    );
    assert!(
        db.list_workspace_file_references(
            UID,
            &WorkspaceFileReferenceQuery {
                now_ms: 107,
                ..query
            }
        )
        .await
        .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn delta_and_overlay_review_preserve_local_changes_without_writing() -> TestResult {
    let (_dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let limits = manifest_limits();
    let a = physical_file(&mut db, &w, "a.rs", "a", b"base-a", 103).await?;
    let b = physical_file(&mut db, &w, "b.rs", "b", b"base-b", 103).await?;
    let local = physical_file(&mut db, &w, "a.rs", "local-a", b"local-a", 103).await?;
    let remote = physical_file(&mut db, &w, "b.rs", "remote-b", b"remote-b", 103).await?;
    let conflicting = physical_file(&mut db, &w, "a.rs", "remote-a", b"remote-a", 103).await?;
    let mut duplicate = local.clone();
    duplicate.path = "c.rs".into();
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let base = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "m2",
            &[a.clone(), b.clone()],
            104,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    let current = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&base.snapshot.head),
            "r3",
            false,
            "m3",
            &[local.clone(), b.clone(), duplicate.clone()],
            105,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    let delta = db
        .plan_workspace_delta(UID, &p, &w, &root, "r2", "r3", 106, limits)
        .await?;
    assert_eq!(
        delta.changes.iter().map(|c| c.kind).collect::<Vec<_>>(),
        vec![WorkspaceChangeKind::Modified, WorkspaceChangeKind::Added]
    );
    assert_eq!(delta.candidate_blobs.len(), 1);
    assert_eq!(delta.candidate_bytes, local.bytes);
    let review = db
        .review_workspace_overlay(
            UID,
            &p,
            &w,
            &root,
            "r2",
            &current.snapshot.head,
            &[a.clone(), remote.clone()],
            106,
            limits,
        )
        .await?;
    assert_eq!(
        review
            .entries
            .iter()
            .map(|e| e.disposition)
            .collect::<Vec<_>>(),
        vec![
            OverlayDisposition::LocalOnly,
            OverlayDisposition::RemoteOnly,
            OverlayDisposition::LocalOnly
        ]
    );
    assert_eq!(
        review.merged,
        Some(vec![local.clone(), remote.clone(), duplicate])
    );
    let conflict = db
        .review_workspace_overlay(
            UID,
            &p,
            &w,
            &root,
            "r2",
            &current.snapshot.head,
            &[conflicting, remote],
            106,
            limits,
        )
        .await?;
    assert!(conflict.merged.is_none());
    assert_eq!(
        conflict.entries[0].disposition,
        OverlayDisposition::Conflict
    );
    assert!(
        db.review_workspace_overlay(
            UID,
            &p,
            &w,
            &root,
            "r2",
            &base.snapshot.head,
            &[a, b],
            106,
            limits
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.workspace_revision_head(UID, &w).await?,
        Some(current.snapshot.head)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn review_remote_test_input_keeps_pinned_revision_when_primary_edits() -> TestResult {
    use sha2::{Digest, Sha256};
    let (dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let limits = manifest_limits();
    let a = physical_file(&mut db, &w, "a.rs", "file-a", b"old", 103).await?;
    let next = physical_file(&mut db, &w, "a.rs", "file-next", b"new", 103).await?;
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let m = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "m2",
            &[a.clone()],
            104,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    let profile_bytes = b"reviewed profile";
    let profile_hash: [u8; 32] = Sha256::digest(profile_bytes).into();
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Project(p.clone()),
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "physical-profile".into(),
        },
        VerifiedBlob {
            hash: profile_hash,
            bytes: profile_bytes.len() as u64,
        },
        104,
        false,
        manifest_cas_limits(),
        profile_bytes.as_slice(),
        |_| true,
    )
    .await?;
    let mut pr = profile();
    pr.profile = ScheduleArtifact {
        id: "physical-profile".into(),
        hash: profile_hash,
    };
    db.append_test_profile(UID, &p, 0, &pr, 105).await?;
    let mut j = job(&w, "job");
    j.revision_id = "r2".into();
    db.record_test_job(UID, &p, &j, 106).await?;
    let node = db
        .record_node_epoch(UID, "node", 0, H, "review", 107, 300)
        .await?;
    let mut s = snapshot(&w, &node);
    s.revision = "r2".into();
    s.bytes = m.total_bytes;
    s.acquired_ms = 108;
    db.record_snapshot_lease(UID, &s).await?;
    let receipt = TransferDraft {
        id: "receipt".into(),
        manifest_hash: m.snapshot.manifest_hash,
        bytes_received: s.bytes,
        status: TransferStatus::Verified,
        evidence_hash: H,
    };
    assert!(
        db.review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Linux,
            TestArch::X86_64,
            109,
            limits,
            100
        )
        .await
        .is_err()
    );
    db.record_transfer_receipt(UID, &s, &receipt, 109).await?;
    let proof = db
        .review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Linux,
            TestArch::X86_64,
            110,
            limits,
            100,
        )
        .await?;
    assert!(!proof.stale);
    assert_eq!(proof.snapshot, m.snapshot);
    assert_eq!(proof.profile_bytes, profile_bytes.len() as u64);
    assert!(
        db.review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Windows,
            TestArch::X86_64,
            110,
            limits,
            100
        )
        .await
        .is_err()
    );
    let current = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&m.snapshot.head),
            "r3",
            false,
            "m3",
            &[next],
            111,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let proof = db
        .review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Linux,
            TestArch::X86_64,
            112,
            limits,
            100,
        )
        .await?;
    assert!(proof.stale);
    assert_eq!(proof.snapshot, m.snapshot);
    assert_eq!(proof.current, current.snapshot);
    assert!(!db.list_test_jobs(UID, &p, None, 10).await?.records[0].has_attempt);
    let blob = dir.path().join("cas-v1/blobs").join(
        profile_hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::write(&blob, b"tampered")?;
    assert!(
        db.review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Linux,
            TestArch::X86_64,
            112,
            limits,
            100
        )
        .await
        .is_err()
    );
    std::fs::write(&blob, profile_bytes)?;
    db.record_snapshot_release(UID, &s, H, 113).await?;
    assert!(
        db.review_test_inputs(
            UID,
            &p,
            "job",
            &s,
            &receipt,
            &root,
            TestOs::Linux,
            TestArch::X86_64,
            114,
            limits,
            100
        )
        .await
        .is_err()
    );
    db.close().await;
    Ok(())
}

async fn managed_test_fixture() -> std::result::Result<
    (
        tempfile::TempDir,
        Instance,
        ProjectId,
        TestAttemptDraft,
        TestInputReview,
    ),
    Box<dyn Error>,
> {
    use sha2::{Digest, Sha256};
    let (dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let limits = manifest_limits();
    let a = physical_file(&mut db, &w, "a.rs", "file-a", b"old", 103).await?;
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let m = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "m2",
            &[a],
            104,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    let profile_bytes = b"reviewed profile";
    let profile_hash: [u8; 32] = Sha256::digest(profile_bytes).into();
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Project(p.clone()),
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "physical-profile".into(),
        },
        VerifiedBlob {
            hash: profile_hash,
            bytes: profile_bytes.len() as u64,
        },
        104,
        false,
        manifest_cas_limits(),
        profile_bytes.as_slice(),
        |_| true,
    )
    .await?;
    let mut pr = profile();
    pr.profile = ScheduleArtifact {
        id: "physical-profile".into(),
        hash: profile_hash,
    };
    db.append_test_profile(UID, &p, 0, &pr, 105).await?;
    let mut j = job(&w, "job");
    j.revision_id = "r2".into();
    db.record_test_job(UID, &p, &j, 106).await?;
    let node = db
        .record_node_epoch(UID, "node", 0, H, "review", 107, 300)
        .await?;
    db.append_node_inventory(
        UID,
        &node,
        0,
        &InventoryDraft {
            boot_id: "boot".into(),
            hash: H,
            domains: vec![MemoryDomain {
                id: "ram".into(),
                kind: MemoryDomainKind::System,
                installed: Some(100),
                available: Some(100),
                reservable: Some(100),
                observation: CapacityObservation::Measured,
            }],
            devices: vec![],
        },
        108,
    )
    .await?;
    let mut s = snapshot(&w, &node);
    s.revision = "r2".into();
    s.bytes = m.total_bytes;
    s.acquired_ms = 109;
    db.record_snapshot_lease(UID, &s).await?;
    let receipt = TransferDraft {
        id: "receipt".into(),
        manifest_hash: m.snapshot.manifest_hash,
        bytes_received: s.bytes,
        status: TransferStatus::Verified,
        evidence_hash: H,
    };
    db.record_transfer_receipt(UID, &s, &receipt, 110).await?;
    let lease = ResourceReservation {
        id: "test-lease".into(),
        node,
        inventory: 1,
        domain: "ram".into(),
        work_ref: s.work_ref.clone(),
        kind: ResourceKind::Test,
        bytes: 20,
        acquired_ms: 111,
        expires_ms: 150,
    };
    let d = TestAttemptDraft {
        job: "job".into(),
        snapshot: s,
        transfer: receipt,
        root,
        lease,
        environment_hash: [8; 32],
        os: TestOs::Linux,
        arch: TestArch::X86_64,
        max_inventory_age_ms: 60,
        manifest_limits: limits,
        max_profile_bytes: 100,
    };
    let proof = db
        .review_test_inputs(
            UID,
            &p,
            &d.job,
            &d.snapshot,
            &d.transfer,
            &d.root,
            d.os,
            d.arch,
            111,
            limits,
            100,
        )
        .await?;
    Ok((dir, db, p, d, proof))
}
fn stop_evidence() -> TestStopEvidence {
    TestStopEvidence {
        resource: [8; 32],
        snapshot: [9; 32],
        outcome: H,
    }
}
#[tokio::test]
async fn managed_test_admission_start_and_output_are_bound_to_pinned_revision() -> TestResult {
    let (dir, mut db, p, d, proof) = managed_test_fixture().await?;
    assert!(
        db.reserve_test_attempt(UID, &p, &d, [8; 32], false, 111)
            .await
            .is_err()
    );
    let mut stale_inventory = d.clone();
    stale_inventory.max_inventory_age_ms = 1;
    assert!(
        db.reserve_test_attempt(UID, &p, &stale_inventory, proof.digest, false, 111)
            .await
            .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records
            .is_empty()
    );
    let k = db
        .reserve_test_attempt(UID, &p, &d, proof.digest, false, 111)
        .await?;
    assert!(
        db.reserve_test_attempt(UID, &p, &d, proof.digest, false, 111)
            .await
            .is_err()
    );
    assert!(
        db.record_resource_release(UID, &d.lease, H, 112)
            .await
            .is_err()
    );
    assert!(
        db.record_snapshot_release(UID, &d.snapshot, H, 112)
            .await
            .is_err()
    );
    let mut forged = k.clone();
    forged.draft.lease.bytes += 1;
    assert!(db.record_test_started(UID, &p, &forged, 112).await.is_err());
    let w = &d.snapshot.workspace;
    let a = physical_file(&mut db, w, "a.rs", "new-file", b"new", 112).await?;
    let current = db
        .publish_workspace_manifest(
            UID,
            &p,
            w,
            &d.root,
            Some(&proof.snapshot.head),
            "r3",
            false,
            "m3",
            &[a],
            113,
            d.manifest_limits,
            manifest_cas_limits(),
        )
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let profile_hash = proof.profile.profile.hash;
    let blob = dir.path().join("cas-v1/blobs").join(
        profile_hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::write(&blob, b"tampered")?;
    assert!(db.record_test_started(UID, &p, &k, 114).await.is_err());
    std::fs::write(&blob, b"reviewed profile")?;
    db.record_test_started(UID, &p, &k, 114).await?;
    let output = TestOutputDraft {
        artifact_id: "output".into(),
        exit_code: 0,
        duration_ms: 2,
        evidence: stop_evidence(),
    };
    assert!(
        db.record_test_output(
            UID,
            &p,
            &k,
            &output,
            b"test output",
            115,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    let hash = db
        .record_test_output(
            UID,
            &p,
            &k,
            &output,
            b"test output",
            116,
            manifest_cas_limits(),
        )
        .await?;
    assert_eq!(
        db.list_test_jobs(UID, &p, None, 10).await?.records[0].state,
        TestJobState::Completed
    );
    assert_eq!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms,
        Some(116)
    );
    assert_eq!(
        db.list_snapshot_leases(UID, w, None, 10).await?.records[0].released_ms,
        Some(116)
    );
    assert!(
        db.record_test_output(
            UID,
            &p,
            &k,
            &output,
            b"test output",
            117,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    let result = db
        .read_verified_test_output(UID, &p, "job", hash, 100)
        .await?;
    assert!(result.stale);
    assert_eq!(result.tested, proof.snapshot);
    assert_eq!(result.current, current.snapshot);
    assert_eq!(result.output(), b"test output");
    assert!(
        db.read_verified_test_output(UID + 1, &p, "job", hash, 100)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_verified_test_output(UID, &p, "job", hash, 100)
            .await?
            .record
            .exit_code,
        Some(0)
    );
    let out = dir.path().join("cas-v1/blobs").join(
        hash.iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::write(out, b"corrupt")?;
    assert!(
        db.read_verified_test_output(UID, &p, "job", hash, 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn managed_test_unknown_and_cancel_retain_both_leases_until_exact_stop() -> TestResult {
    let (dir, mut db, p, d, proof) = managed_test_fixture().await?;
    let k = db
        .reserve_test_attempt(UID, &p, &d, proof.digest, false, 111)
        .await?;
    db.record_test_started(UID, &p, &k, 112).await?;
    db.request_test_cancel(UID, &p, &k, 113).await?;
    assert!(db.record_test_started(UID, &p, &k, 114).await.is_err());
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_test_jobs(UID, &p, 151, 1).await?.unknown, 1);
    let recovered = db.load_test_attempt_key(UID, &p, "job", 151).await?;
    assert_eq!(recovered, k);
    assert!(
        db.load_test_attempt_key(UID + 1, &p, "job", 151)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_test_jobs(UID, &p, None, 10).await?.records[0].state,
        TestJobState::Unknown
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    assert!(
        db.list_snapshot_leases(UID, &d.snapshot.workspace, None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    let output = TestOutputDraft {
        artifact_id: "output".into(),
        exit_code: 0,
        duration_ms: 1,
        evidence: stop_evidence(),
    };
    assert!(
        db.record_test_output(
            UID,
            &p,
            &k,
            &output,
            b"unexpected success",
            152,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    let mut bad = stop_evidence();
    bad.snapshot = [0; 32];
    assert!(
        db.reconcile_test_stop(UID, &p, &k, TestStop::Cancelled, bad, 152)
            .await
            .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    db.reconcile_test_stop(
        UID,
        &p,
        &recovered,
        TestStop::Cancelled,
        stop_evidence(),
        152,
    )
    .await?;
    assert!(db.load_test_attempt_key(UID, &p, "job", 153).await.is_err());
    assert!(
        db.reconcile_test_stop(UID, &p, &k, TestStop::Cancelled, stop_evidence(), 153)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_test_jobs(UID, &p, None, 10).await?.records[0].state,
        TestJobState::Cancelled
    );
    assert!(db.read_test_result(UID, &p, "job").await?.is_none());
    assert_eq!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms,
        Some(152)
    );
    assert_eq!(
        db.list_snapshot_leases(UID, &d.snapshot.workspace, None, 10)
            .await?
            .records[0]
            .released_ms,
        Some(152)
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn managed_test_stale_admission_requires_explicit_review_and_nonzero_exit_is_failure()
-> TestResult {
    let (_dir, mut db, p, mut d, proof) = managed_test_fixture().await?;
    let w = &d.snapshot.workspace;
    let a = physical_file(&mut db, w, "a.rs", "new-file", b"new", 111).await?;
    db.publish_workspace_manifest(
        UID,
        &p,
        w,
        &d.root,
        Some(&proof.snapshot.head),
        "r3",
        false,
        "m3",
        &[a],
        112,
        d.manifest_limits,
        manifest_cas_limits(),
    )
    .await?;
    d.lease.acquired_ms = 113;
    let newer = db
        .review_test_inputs(
            UID,
            &p,
            &d.job,
            &d.snapshot,
            &d.transfer,
            &d.root,
            d.os,
            d.arch,
            113,
            d.manifest_limits,
            100,
        )
        .await?;
    assert!(newer.stale);
    assert_eq!(newer.pinned_digest, proof.pinned_digest);
    assert!(
        db.reserve_test_attempt(UID, &p, &d, proof.digest, true, 113)
            .await
            .is_err()
    );
    assert!(
        db.reserve_test_attempt(UID, &p, &d, newer.digest, false, 113)
            .await
            .is_err()
    );
    let k = db
        .reserve_test_attempt(UID, &p, &d, newer.digest, true, 113)
        .await?;
    db.record_test_started(UID, &p, &k, 114).await?;
    let output = TestOutputDraft {
        artifact_id: "output".into(),
        exit_code: 1,
        duration_ms: 1,
        evidence: stop_evidence(),
    };
    let hash = db
        .record_test_output(
            UID,
            &p,
            &k,
            &output,
            b"failed fixture",
            115,
            manifest_cas_limits(),
        )
        .await?;
    assert_eq!(
        db.list_test_jobs(UID, &p, None, 10).await?.records[0].state,
        TestJobState::Failed
    );
    assert_eq!(
        db.read_verified_test_output(UID, &p, "job", hash, 100)
            .await?
            .record
            .exit_code,
        Some(1)
    );
    db.close().await;
    Ok(())
}

async fn receive_fixture() -> std::result::Result<
    (
        tempfile::TempDir,
        Instance,
        ProjectId,
        SnapshotDraft,
        WorkspaceRootFence,
        WorkspaceReceiveLimits,
        Vec<WorkspaceFile>,
    ),
    Box<dyn Error>,
> {
    let (dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let limits = manifest_limits();
    let a = physical_file(&mut db, &w, "a.rs", "file-a", b"abcdefg", 103).await?;
    let b = physical_file(&mut db, &w, "dir/b.rs", "file-b", b"reuse", 103).await?;
    let mut same = a.clone();
    same.path = "dir/c.rs".into();
    let empty = physical_file(&mut db, &w, "empty.rs", "file-empty", b"", 103).await?;
    let files = vec![a, b, same, empty];
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let m = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "m2",
            &files,
            104,
            limits,
            manifest_cas_limits(),
        )
        .await?;
    let node = db
        .record_node_epoch(UID, "node", 0, H, "review", 105, 300)
        .await?;
    let mut s = snapshot(&w, &node);
    s.revision = "r2".into();
    s.bytes = m.total_bytes;
    s.acquired_ms = 106;
    db.record_snapshot_lease(UID, &s).await?;
    Ok((
        dir,
        db,
        p,
        s,
        root,
        WorkspaceReceiveLimits {
            chunk_bytes: 3,
            max_chunks: 16,
            manifest: limits,
        },
        files,
    ))
}
#[tokio::test]
async fn receive_chunks_resume_deduplicate_and_materialize_private_copies() -> TestResult {
    let (dir, mut db, p, s, root, limits, files) = receive_fixture().await?;
    assert!(
        db.begin_workspace_receive(UID, &p, &s, &root, &[3], limits, 107)
            .await
            .is_err()
    );
    let plan = db
        .begin_workspace_receive(UID, &p, &s, &root, &[2], limits, 107)
        .await?;
    assert_eq!(
        (
            plan.logical_bytes,
            plan.receive_bytes,
            plan.chunks,
            plan.blobs.len()
        ),
        (19, 7, 3, 3)
    );
    assert!(
        db.begin_workspace_receive(UID, &p, &s, &root, &[2], limits, 107)
            .await
            .is_err()
    );
    let c = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 2, 108)
        .await?;
    assert_eq!(c.bytes(), b"g");
    assert_eq!(c.offset, 6);
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            2,
            c.hash,
            b"x",
            108,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            2,
            c.hash,
            c.bytes(),
            108,
            manifest_cas_limits()
        )
        .await?
    );
    assert!(
        !db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            2,
            c.hash,
            c.bytes(),
            109,
            manifest_cas_limits()
        )
        .await?
    );
    assert!(
        db.materialize_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 109)
            .await
            .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let progress = db.load_workspace_receive(UID, &p, &s, &root, 109).await?;
    assert_eq!(progress.plan, plan);
    assert_eq!(progress.missing, vec![(1, 0), (1, 1)]);
    assert_eq!(progress.received_bytes, 1);
    assert!(
        db.resume_workspace_receive(UID + 1, &p, &s, &root, limits, plan.digest, 109)
            .await
            .is_err()
    );
    for i in [1, 0] {
        let c = db
            .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, i, 110)
            .await?;
        assert!(
            db.stage_workspace_receive_chunk(
                UID,
                &p,
                &s,
                &root,
                limits,
                plan.digest,
                1,
                i,
                c.hash,
                c.bytes(),
                110,
                manifest_cas_limits()
            )
            .await?
        );
    }
    // Prove materialization uses staged chunks, not the original source.
    let original = dir.path().join("cas-v1/blobs").join(
        files[0]
            .sha256
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::remove_file(&original)?;
    let copy = db
        .materialize_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 111)
        .await?;
    assert_eq!(copy.file_count, 4);
    assert_eq!(copy.snapshot, plan.snapshot);
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        assert_eq!(
            fs::metadata(copy.path())?.permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(copy.path().join("dir"))?.permissions().mode() & 0o777,
            0o700
        );
        assert_eq!(
            fs::metadata(copy.path().join("a.rs"))?.permissions().mode() & 0o777,
            0o600
        );
    }
    assert_eq!(std::fs::read(copy.path().join("a.rs"))?, b"abcdefg");
    assert_eq!(std::fs::read(copy.path().join("dir/c.rs"))?, b"abcdefg");
    assert_eq!(std::fs::read(copy.path().join("dir/b.rs"))?, b"reuse");
    assert!(std::fs::read(copy.path().join("empty.rs"))?.is_empty());
    std::fs::write(copy.path().join("a.rs"), b"local edit")?;
    assert_eq!(std::fs::read(copy.path().join("dir/c.rs"))?, b"abcdefg");
    let path = copy.path().to_path_buf();
    copy.close()?;
    assert!(!path.exists());
    let progress = db
        .resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 112)
        .await?;
    assert_eq!(progress.outcome, ReceiveOutcome::VerifiedLocal);
    assert!(progress.missing.is_empty());
    assert!(
        db.list_snapshot_leases(UID, &s.workspace, None, 10)
            .await?
            .records[0]
            .transfer
            .is_none()
    );
    assert!(
        db.read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 112)
            .await
            .is_err()
    );
    let again = db
        .materialize_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 112)
        .await?;
    assert_eq!(std::fs::read(again.path().join("a.rs"))?, b"abcdefg");
    again.close()?;
    // Restore source fixture for unrelated CAS consumers.
    std::fs::write(original, b"abcdefg")?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn receive_rejects_conflicting_replay_corruption_and_wrong_full_file() -> TestResult {
    use sha2::{Digest, Sha256};
    let (dir, mut db, p, s, root, limits, _) = receive_fixture().await?;
    let plan = db
        .begin_workspace_receive(UID, &p, &s, &root, &[2], limits, 107)
        .await?;
    let wrong = b"xyz";
    let wrong_hash: [u8; 32] = Sha256::digest(wrong).into();
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            0,
            wrong_hash,
            wrong,
            108,
            manifest_cas_limits()
        )
        .await?
    );
    let correct = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 109)
        .await?;
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            0,
            correct.hash,
            correct.bytes(),
            109,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            3,
            correct.hash,
            correct.bytes(),
            109,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    for i in [1, 2] {
        let c = db
            .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, i, 109)
            .await?;
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            i,
            c.hash,
            c.bytes(),
            109,
            manifest_cas_limits(),
        )
        .await?;
    }
    assert!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 110)
            .await?
            .missing
            .is_empty()
    );
    // Individually valid chunks can still reconstruct the wrong file.
    assert!(
        db.materialize_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 110)
            .await
            .is_err()
    );
    assert_eq!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 110)
            .await?
            .outcome,
        ReceiveOutcome::Receiving
    );
    let chunk = dir.path().join("cas-v1/blobs").join(
        wrong_hash
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .concat(),
    );
    std::fs::write(&chunk, b"bad")?;
    assert!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 111)
            .await
            .is_err()
    );
    assert!(
        db.stage_workspace_receive_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            1,
            0,
            wrong_hash,
            wrong,
            111,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    std::fs::write(chunk, wrong)?;
    db.cancel_workspace_receive(UID, &p, &s.id, plan.digest, H, 112)
        .await?;
    assert_eq!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 113)
            .await?
            .outcome,
        ReceiveOutcome::Cancelled
    );
    assert!(
        db.materialize_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 113)
            .await
            .is_err()
    );
    assert!(
        db.list_snapshot_leases(UID, &s.workspace, None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn receive_limits_clock_revocation_and_expiry_fail_closed() -> TestResult {
    let (_dir, mut db, p, s, root, limits, _) = receive_fixture().await?;
    let mut tiny = limits;
    tiny.max_chunks = 1;
    assert!(
        db.begin_workspace_receive(UID, &p, &s, &root, &[2], tiny, 107)
            .await
            .is_err()
    );
    let plan = db
        .begin_workspace_receive(UID, &p, &s, &root, &[2], limits, 107)
        .await?;
    let c = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 108)
        .await?;
    db.stage_workspace_receive_chunk(
        UID,
        &p,
        &s,
        &root,
        limits,
        plan.digest,
        1,
        0,
        c.hash,
        c.bytes(),
        108,
        manifest_cas_limits(),
    )
    .await?;
    assert!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 107)
            .await
            .is_err()
    );
    assert!(
        db.resume_workspace_receive(UID, &p, &s, &root, tiny, plan.digest, 109)
            .await
            .is_err()
    );
    assert!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, s.expires_ms)
            .await
            .is_err()
    );
    assert!(
        db.cancel_workspace_receive(UID, &p, &s.id, plan.digest, H, 107)
            .await
            .is_err()
    );
    assert!(db.record_snapshot_release(UID, &s, H, 107).await.is_err());
    db.cancel_workspace_receive(UID, &p, &s.id, plan.digest, H, s.expires_ms + 1)
        .await?;
    assert!(
        db.list_snapshot_leases(UID, &s.workspace, None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn wire_manifest_offer_and_parts_bind_exact_receive_plan() -> TestResult {
    use sha2::{Digest, Sha256};
    let (dir, mut db, p, s, root, mut limits, _) = receive_fixture().await?;
    limits.chunk_bytes = 128;
    limits.max_chunks = 128;
    let plan = db
        .begin_workspace_receive(UID, &p, &s, &root, &[2], limits, 107)
        .await?;
    let offer = db
        .describe_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 108)
        .await?;
    assert_eq!(offer.plan, plan);
    assert!(offer.manifest_bytes > 0);
    assert!(offer.manifest_chunks > 0);
    let mut bytes = Vec::new();
    for index in 0..offer.manifest_chunks {
        let c = db
            .read_workspace_receive_manifest_chunk(
                UID,
                &p,
                &s,
                &root,
                limits,
                plan.digest,
                index,
                108,
            )
            .await?;
        assert_eq!(c.ordinal, 0);
        assert_eq!(c.index, index);
        assert_eq!(c.offset, bytes.len() as u64);
        assert_eq!(c.hash, <[u8; 32]>::from(Sha256::digest(c.bytes())));
        bytes.extend_from_slice(c.bytes());
    }
    assert_eq!(bytes.len() as u64, offer.manifest_bytes);
    assert_eq!(
        <[u8; 32]>::from(Sha256::digest(&bytes)),
        plan.snapshot.manifest_hash
    );
    assert!(
        db.read_workspace_receive_manifest_chunk(
            UID,
            &p,
            &s,
            &root,
            limits,
            plan.digest,
            offer.manifest_chunks,
            108
        )
        .await
        .is_err()
    );
    assert!(
        db.describe_workspace_receive(UID + 1, &p, &s, &root, limits, plan.digest, 108)
            .await
            .is_err()
    );
    assert!(
        db.describe_workspace_receive(UID, &p, &s, &root, limits, H, 108)
            .await
            .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.describe_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 109)
            .await?,
        offer
    );
    db.cancel_workspace_receive(UID, &p, &s.id, plan.digest, H, 110)
        .await?;
    assert!(
        db.describe_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 111)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

fn challenge(
    id: &str,
    node: &str,
    epoch: u64,
    spki: [u8; 32],
    nonce: [u8; 32],
    now: u64,
) -> PairingChallenge {
    PairingChallenge {
        id: id.into(),
        node_id: node.into(),
        expected_epoch: epoch,
        spki_hash: spki,
        challenge_hash: nonce,
        created_ms: now,
        expires_ms: now + 50,
    }
}
fn pairing_review(c: &PairingChallenge) -> PairingReview {
    PairingReview {
        actor_ref: "local-review".into(),
        presented_spki: c.spki_hash,
        presented_challenge: c.challenge_hash,
        evidence_hash: H,
        verified_out_of_band: true,
    }
}
#[tokio::test]
async fn durable_pairing_mismatch_consumes_challenge_and_rotation_requires_new_key() -> TestResult {
    let (dir, mut db, _, _) = fixture().await?;
    let a = challenge("pair-a", "node", 0, [8; 32], [9; 32], 102);
    db.begin_node_pairing(UID, &a).await?;
    assert!(
        db.begin_node_pairing(UID, &challenge("pair-b", "node", 0, [8; 32], [10; 32], 103))
            .await
            .is_err()
    );
    let mut bad = pairing_review(&a);
    bad.presented_challenge = [10; 32];
    assert_eq!(
        db.complete_node_pairing(UID, &a, &bad, 103, 300).await?,
        PairingOutcome::Rejected
    );
    assert!(
        db.complete_node_pairing(UID, &a, &pairing_review(&a), 104, 300)
            .await
            .is_err()
    );
    let b = challenge("pair-b", "node", 0, [8; 32], [10; 32], 104);
    db.begin_node_pairing(UID, &b).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_node_pairing(UID, &b.id).await?.outcome,
        PairingOutcome::Pending
    );
    assert!(db.read_node_pairing(UID + 1, &b.id).await.is_err());
    let node = NodeKey {
        id: "node".into(),
        epoch: 1,
    };
    assert_eq!(
        db.complete_node_pairing(UID, &b, &pairing_review(&b), 105, 300)
            .await?,
        PairingOutcome::Confirmed(node.clone())
    );
    assert!(
        db.begin_node_pairing(
            UID,
            &challenge("pair-c", "node", 1, [11; 32], [12; 32], 106)
        )
        .await
        .is_err()
    );
    db.revoke_node_epoch(UID, &node, 106).await?;
    assert!(
        db.begin_node_pairing(UID, &challenge("pair-c", "node", 1, [8; 32], [12; 32], 107))
            .await
            .is_err()
    );
    let c = challenge("pair-c", "node", 1, [11; 32], [12; 32], 107);
    db.begin_node_pairing(UID, &c).await?;
    assert_eq!(
        db.complete_node_pairing(UID, &c, &pairing_review(&c), 108, 300)
            .await?,
        PairingOutcome::Confirmed(NodeKey {
            id: "node".into(),
            epoch: 2
        })
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn pairing_expiry_cancel_and_rate_limit_are_durable() -> TestResult {
    let (dir, mut db, _, _) = fixture().await?;
    for i in 0..4u8 {
        let at = 102 + u64::from(i) * 100;
        let c = challenge(&format!("pair-{i}"), "node", 0, [8; 32], [i + 1; 32], at);
        db.begin_node_pairing(UID, &c).await?;
        if i == 0 {
            assert_eq!(
                db.complete_node_pairing(UID, &c, &pairing_review(&c), c.expires_ms, 999)
                    .await?,
                PairingOutcome::Expired
            );
        } else {
            db.cancel_node_pairing(UID, &c, "review", H, at + 1).await?;
        }
    }
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.begin_node_pairing(UID, &challenge("pair-4", "node", 0, [8; 32], [5; 32], 500))
            .await
            .is_err()
    );
    assert!(
        db.begin_node_pairing(UID, &challenge("pair-4", "node", 0, [8; 32], [5; 32], 400))
            .await
            .is_err()
    );
    let c = challenge("pair-4", "node", 0, [8; 32], [5; 32], 3_600_500);
    db.begin_node_pairing(UID, &c).await?;
    db.cancel_node_pairing(UID, &c, "review", H, 3_600_501)
        .await?;
    db.close().await;
    Ok(())
}
async fn authority_fixture() -> std::result::Result<
    (
        tempfile::TempDir,
        Instance,
        ProjectId,
        SnapshotDraft,
        WorkspaceRootFence,
        WorkspaceReceiveLimits,
        WorkspaceReceivePlan,
        RemoteWorkspacePeer,
    ),
    Box<dyn Error>,
> {
    let (dir, mut db, w, p) = fixture().await?;
    let root = root_fence(&mut db, &p).await?;
    let ml = manifest_limits();
    let a = physical_file(&mut db, &w, "a.rs", "file-a", b"abcdefg", 103).await?;
    let head = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    let m = db
        .publish_workspace_manifest(
            UID,
            &p,
            &w,
            &root,
            Some(&head),
            "r2",
            false,
            "m2",
            &[a],
            104,
            ml,
            manifest_cas_limits(),
        )
        .await?;
    let c = challenge("pair", "node", 0, [8; 32], [9; 32], 105);
    db.begin_node_pairing(UID, &c).await?;
    let PairingOutcome::Confirmed(node) = db
        .complete_node_pairing(UID, &c, &pairing_review(&c), 106, 300)
        .await?
    else {
        return Err(StoreError::Integrity.into());
    };
    let mut s = snapshot(&w, &node);
    s.revision = "r2".into();
    s.bytes = m.total_bytes;
    s.acquired_ms = 107;
    db.record_snapshot_lease(UID, &s).await?;
    let limits = WorkspaceReceiveLimits {
        chunk_bytes: 3,
        max_chunks: 16,
        manifest: ml,
    };
    let plan = db
        .begin_workspace_receive(UID, &p, &s, &root, &[], limits, 108)
        .await?;
    let peer = RemoteWorkspacePeer {
        node,
        spki_hash: [8; 32],
        channel_hash: [11; 32],
    };
    Ok((dir, db, p, s, root, limits, plan, peer))
}
fn grant_draft(
    id: &str,
    peer: &RemoteWorkspacePeer,
    direction: RemoteWorkspaceDirection,
) -> RemoteWorkspaceGrantDraft {
    RemoteWorkspaceGrantDraft {
        id: id.into(),
        direction,
        channel_hash: peer.channel_hash,
        approval_hash: H,
        actor_ref: "review".into(),
        max_calls: 2,
        max_bytes: 6,
        expires_ms: 145,
    }
}
#[tokio::test]
async fn remote_grants_bind_peer_plan_budget_slots_and_preflight_export() -> TestResult {
    let (_dir, mut db, p, s, root, limits, plan, peer) = authority_fixture().await?;
    let d = grant_draft("grant", &peer, RemoteWorkspaceDirection::Export);
    assert!(
        db.issue_remote_workspace_grant(UID, &p, &s, &root, limits, H, &d, 109)
            .await
            .is_err()
    );
    let g = db
        .issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d, 109)
        .await?;
    let bytes = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 110)
        .await?;
    let claim = RemoteWorkspaceClaim {
        sequence: 1,
        ordinal: 1,
        index: 0,
        chunk_hash: bytes.hash,
        bytes: 3,
    };
    assert!(
        db.read_claimed_workspace_chunk(UID, &g, &peer, &claim, &s, &root, limits, 110)
            .await
            .is_err()
    );
    let mut wrong = peer.clone();
    wrong.spki_hash = [4; 32];
    assert!(
        db.claim_remote_workspace(UID, &g, &wrong, &claim, 110)
            .await
            .is_err()
    );
    wrong = peer.clone();
    wrong.channel_hash = [4; 32];
    assert!(
        db.claim_remote_workspace(UID, &g, &wrong, &claim, 110)
            .await
            .is_err()
    );
    let mut invalid = claim.clone();
    invalid.index = 9;
    assert!(
        db.claim_remote_workspace(UID, &g, &peer, &invalid, 110)
            .await
            .is_err()
    );
    let mut invalid = claim.clone();
    invalid.sequence = 2;
    assert!(
        db.claim_remote_workspace(UID, &g, &peer, &invalid, 110)
            .await
            .is_err()
    );
    db.claim_remote_workspace(UID, &g, &peer, &claim, 110)
        .await?;
    assert!(
        db.claim_remote_workspace(UID, &g, &peer, &claim, 110)
            .await
            .is_err()
    );
    assert_eq!(
        db.read_claimed_workspace_chunk(UID, &g, &peer, &claim, &s, &root, limits, 110)
            .await?
            .bytes(),
        b"abc"
    );
    assert!(db.record_snapshot_release(UID, &s, H, 111).await.is_err());
    db.reconcile_remote_workspace_claim(
        UID,
        &g,
        &claim,
        RemoteWorkspaceClaimOutcome::Completed,
        H,
        111,
    )
    .await?;
    assert!(
        db.read_claimed_workspace_chunk(UID, &g, &peer, &claim, &s, &root, limits, 111)
            .await
            .is_err()
    );
    let mut duplicate = claim.clone();
    duplicate.sequence = 2;
    assert!(
        db.claim_remote_workspace(UID, &g, &peer, &duplicate, 112)
            .await
            .is_err()
    );
    let bytes = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 1, 112)
        .await?;
    let second = RemoteWorkspaceClaim {
        sequence: 2,
        ordinal: 1,
        index: 1,
        chunk_hash: bytes.hash,
        bytes: 3,
    };
    db.claim_remote_workspace(UID, &g, &peer, &second, 112)
        .await?;
    db.reconcile_remote_workspace_claim(
        UID,
        &g,
        &second,
        RemoteWorkspaceClaimOutcome::Completed,
        H,
        113,
    )
    .await?;
    let st = db.remote_workspace_grant_status(UID, "grant", 113).await?;
    assert_eq!((st.used_calls, st.used_bytes, st.usable), (2, 6, false));
    assert!(st.unresolved.is_none());
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn stage_claim_revocation_and_restart_preserve_uncertain_effects() -> TestResult {
    let (dir, mut db, p, s, root, limits, plan, mut peer) = authority_fixture().await?;
    let d = grant_draft("stage", &peer, RemoteWorkspaceDirection::Stage);
    let g = db
        .issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d, 109)
        .await?;
    let bytes = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 110)
        .await?;
    let claim = RemoteWorkspaceClaim {
        sequence: 1,
        ordinal: 1,
        index: 0,
        chunk_hash: bytes.hash,
        bytes: 3,
    };
    let mut invalid = claim.clone();
    invalid.ordinal = 0;
    assert!(
        db.claim_remote_workspace(UID, &g, &peer, &invalid, 110)
            .await
            .is_err()
    );
    db.claim_remote_workspace(UID, &g, &peer, &claim, 110)
        .await?;
    assert!(
        db.reconcile_remote_workspace_claim(
            UID,
            &g,
            &claim,
            RemoteWorkspaceClaimOutcome::Completed,
            H,
            110
        )
        .await
        .is_err()
    );
    assert!(
        db.stage_claimed_workspace_chunk(
            UID,
            &g,
            &peer,
            &claim,
            &s,
            &root,
            limits,
            b"bad",
            110,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    assert!(
        db.stage_claimed_workspace_chunk(
            UID,
            &g,
            &peer,
            &claim,
            &s,
            &root,
            limits,
            bytes.bytes(),
            110,
            manifest_cas_limits()
        )
        .await?
    );
    db.revoke_remote_workspace_grant(UID, &g, H, 111).await?;
    assert!(
        db.stage_claimed_workspace_chunk(
            UID,
            &g,
            &peer,
            &claim,
            &s,
            &root,
            limits,
            bytes.bytes(),
            111,
            manifest_cas_limits()
        )
        .await
        .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let st = db.remote_workspace_grant_status(UID, "stage", 112).await?;
    assert_eq!(st.grant, g);
    assert_eq!(st.unresolved, Some(claim.clone()));
    assert!(!st.usable);
    assert!(
        db.remote_workspace_grant_status(UID + 1, "stage", 112)
            .await
            .is_err()
    );
    peer.channel_hash = [12; 32];
    let d2 = grant_draft("stage2", &peer, RemoteWorkspaceDirection::Stage);
    assert!(
        db.issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d2, 112)
            .await
            .is_err()
    );
    assert!(db.record_snapshot_release(UID, &s, H, 112).await.is_err());
    assert_eq!(
        db.resume_workspace_receive(UID, &p, &s, &root, limits, plan.digest, 112)
            .await?
            .received_chunks,
        1
    );
    db.reconcile_remote_workspace_claim(
        UID,
        &st.grant,
        &claim,
        RemoteWorkspaceClaimOutcome::Completed,
        H,
        113,
    )
    .await?;
    let g2 = db
        .issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d2, 114)
        .await?;
    db.revoke_node_epoch(UID, &s.node, 115).await?;
    assert!(
        db.claim_remote_workspace(UID, &g2, &peer, &claim, 115)
            .await
            .is_err()
    );
    assert!(
        !db.remote_workspace_grant_status(UID, "stage2", 116)
            .await?
            .usable
    );
    assert!(
        db.list_snapshot_leases(UID, &s.workspace, None, 10)
            .await?
            .records[0]
            .released_ms
            .is_none()
    );
    db.record_snapshot_release(UID, &s, H, 116).await?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn expired_workspace_grant_never_releases_pending_or_reuses_nonce() -> TestResult {
    let (_dir, mut db, p, s, root, limits, plan, peer) = authority_fixture().await?;
    let mut d = grant_draft("grant", &peer, RemoteWorkspaceDirection::Export);
    d.expires_ms = 112;
    let g = db
        .issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d, 109)
        .await?;
    let c = db
        .read_workspace_receive_chunk(UID, &p, &s, &root, limits, plan.digest, 1, 0, 110)
        .await?;
    let claim = RemoteWorkspaceClaim {
        sequence: 1,
        ordinal: 1,
        index: 0,
        chunk_hash: c.hash,
        bytes: 3,
    };
    db.claim_remote_workspace(UID, &g, &peer, &claim, 110)
        .await?;
    assert!(
        db.validate_remote_workspace_claim(UID, &g, &peer, &claim, 112)
            .await
            .is_err()
    );
    assert!(
        db.remote_workspace_grant_status(UID, "grant", 109)
            .await
            .is_err()
    );
    let st = db.remote_workspace_grant_status(UID, "grant", 112).await?;
    assert!(!st.usable);
    assert_eq!(st.unresolved, Some(claim.clone()));
    let mut d2 = grant_draft("grant2", &peer, RemoteWorkspaceDirection::Export);
    d2.channel_hash = [13; 32];
    assert!(
        db.issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d2, 112)
            .await
            .is_err()
    );
    db.reconcile_remote_workspace_claim(
        UID,
        &g,
        &claim,
        RemoteWorkspaceClaimOutcome::Failed,
        H,
        113,
    )
    .await?;
    d2.channel_hash = peer.channel_hash;
    assert!(
        db.issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d2, 114)
            .await
            .is_err()
    );
    d2.channel_hash = [13; 32];
    let new = db
        .issue_remote_workspace_grant(UID, &p, &s, &root, limits, plan.digest, &d2, 114)
        .await?;
    assert!(
        db.claim_remote_workspace(UID, &new, &peer, &claim, 115)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn remote_agent_snapshot_requires_exact_live_f01_fences() -> TestResult {
    let (_dir, mut db, w, _) = fixture().await?;
    let k = db.record_node_epoch(UID, "node", 0, H, "review", 102, 300).await?;
    let inventory = InventoryDraft {
        boot_id: "boot".into(), hash: H,
        domains: vec![MemoryDomain { id: "ram".into(), kind: MemoryDomainKind::Shared,
            installed: Some(100), available: Some(90), reservable: Some(80),
            observation: CapacityObservation::Measured }],
        devices: vec![NodeDevice { id: "cpu".into(), domain: Some("ram".into()), kind: NodeDeviceKind::Cpu, capability_hash: H }],
    };
    db.append_node_inventory(UID, &k, 0, &inventory, 103).await?;
    let s = snapshot(&w, &k);
    let t = transfer();
    let resource = ResourceReservation { id: "agent-lease".into(), node: k.clone(), inventory: 1,
        domain: "ram".into(), work_ref: s.work_ref.clone(), kind: ResourceKind::Agent,
        bytes: 20, acquired_ms: 105, expires_ms: 140 };
    let head = db.current_workspace_snapshot(UID, &PreferenceScope::Workspace(w.clone())).await?.ok_or(StoreError::Integrity)?;
    db.record_snapshot_lease(UID, &s).await?;
    db.record_resource_reservation(UID, &resource).await?;
    assert!(db.check_remote_agent_snapshot(UID, &head, &s, &t, &resource, 106).await.is_err());
    db.record_transfer_receipt(UID, &s, &t, 107).await?;
    db.check_remote_agent_snapshot(UID, &head, &s, &t, &resource, 107).await?;
    let mut wrong = resource.clone();
    wrong.bytes += 1;
    assert!(db.check_remote_agent_snapshot(UID, &head, &s, &t, &wrong, 108).await.is_err());
    let mut wrong_receipt = t.clone();
    wrong_receipt.evidence_hash = [9;32];
    assert!(db.check_remote_agent_snapshot(UID, &head, &s, &wrong_receipt, &resource, 108).await.is_err());
    assert!(db.check_remote_agent_snapshot(UID+1, &head, &s, &t, &resource, 108).await.is_err());
    assert!(db.check_remote_agent_snapshot(UID, &head, &s, &t, &resource, 140).await.is_err());
    db.revoke_node_epoch(UID, &k, 110).await?;
    assert!(db.check_remote_agent_snapshot(UID, &head, &s, &t, &resource, 110).await.is_err());
    assert_eq!(db.list_snapshot_leases(UID, &w, None, 10).await?.records[0].released_ms, None);
    assert_eq!(db.list_resource_reservations(UID, "node", None, 10).await?.records[0].released_ms, None);
    db.record_snapshot_release(UID, &s, [10;32], 111).await?;
    db.record_resource_release(UID, &resource, [11;32], 111).await?;
    db.close().await;
    Ok(())
}
