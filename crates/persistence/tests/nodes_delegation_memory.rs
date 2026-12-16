use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, ProjectId, RunEvent, RunEventInput, RunId,
    RunState, SessionId, Version, WorkspaceId,
};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let w = WorkspaceId::parse("w")?;
    let p = ProjectId::parse("p")?;
    let c = ConversationId::parse("chat")?;
    db.bind_local_owner(UID, &owner).await?;
    db.create_workspace(UID, &w).await?;
    db.create_project(UID, &p, &w).await?;
    db.create_conversation(UID, &c, 100).await?;
    db.bind_conversation_project(UID, &c, &p).await?;
    let s = SessionId::parse("s")?;
    db.create_session(UID, &s, &c, 101).await?;
    db.append_session_start(
        UID,
        &s,
        &RunEvent::new(RunEventInput {
            owner,
            run: RunId::parse("run")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 102,
            timestamp_ms: 102,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    db.record_cas_reference(
        UID,
        &PreferenceScope::Workspace(w.clone()),
        &CasObject {
            namespace: CasNamespace::Revision,
            id: "manifest".into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 104,
        },
        104,
        false,
    )
    .await?;
    db.append_workspace_revision(
        UID,
        &w,
        None,
        "r1",
        false,
        &ScheduleArtifact {
            id: "manifest".into(),
            hash: H,
        },
        105,
    )
    .await?;
    Ok((dir, db))
}
fn inventory() -> InventoryDraft {
    InventoryDraft {
        boot_id: "boot".into(),
        hash: H,
        domains: vec![MemoryDomain {
            id: "ram".into(),
            kind: MemoryDomainKind::Shared,
            installed: Some(100),
            available: Some(90),
            reservable: Some(80),
            observation: CapacityObservation::Measured,
        }],
        devices: vec![
            NodeDevice {
                id: "cpu".into(),
                domain: Some("ram".into()),
                kind: NodeDeviceKind::Cpu,
                capability_hash: H,
            },
            NodeDevice {
                id: "gpu".into(),
                domain: Some("ram".into()),
                kind: NodeDeviceKind::Gpu,
                capability_hash: H,
            },
        ],
    }
}
fn reservation(k: &NodeKey, id: &str, inventory: u64, bytes: u64, at: u64) -> ResourceReservation {
    ResourceReservation {
        id: id.into(),
        node: k.clone(),
        inventory,
        domain: "ram".into(),
        work_ref: id.into(),
        kind: ResourceKind::Agent,
        bytes,
        acquired_ms: at,
        expires_ms: at + 10,
    }
}
#[tokio::test]
async fn shared_domain_capacity_and_expired_lease_fence() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 106, 300)
        .await?;
    let mut d = inventory();
    d.domains[0].observation = CapacityObservation::Estimated;
    assert!(db.append_node_inventory(UID, &k, 0, &d, 107).await.is_err());
    d = inventory();
    db.append_node_inventory(UID, &k, 0, &d, 107).await?;
    let observed = db
        .current_node_inventory(UID, &k, 108)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(
        (
            observed.inventory.domains.len(),
            observed.inventory.devices.len()
        ),
        (1, 2)
    );
    let a = reservation(&k, "a", 1, 60, 108);
    db.record_resource_reservation(UID, &a).await?;
    assert!(
        db.record_resource_reservation(UID, &reservation(&k, "b", 1, 21, 119))
            .await
            .is_err()
    );
    db.append_node_inventory(UID, &k, 1, &d, 120).await?;
    assert!(
        db.record_resource_reservation(UID, &reservation(&k, "b", 2, 1, 121))
            .await
            .is_err()
    );
    db.revoke_node_epoch(UID, &k, 122).await?;
    let k2 = db
        .record_node_epoch(UID, "node", 1, [8; 32], "review", 123, 300)
        .await?;
    db.append_node_inventory(UID, &k2, 0, &d, 124).await?;
    assert!(
        db.record_resource_reservation(UID, &reservation(&k2, "b", 1, 1, 125))
            .await
            .is_err()
    );
    let mut changed = a.clone();
    changed.bytes = 61;
    assert!(
        db.record_resource_release(UID, &changed, H, 126)
            .await
            .is_err()
    );
    db.record_resource_release(UID, &a, H, 126).await?;
    db.record_resource_reservation(UID, &reservation(&k2, "b", 1, 80, 127))
        .await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(db.current_node_inventory(UID, &k, 128).await?.is_none());
    let page = db.list_resource_reservations(UID, "node", None, 1).await?;
    assert_eq!(page.records[0].released_ms, Some(126));
    assert_eq!(
        db.list_resource_reservations(UID, "node", page.next.as_deref(), 1)
            .await?
            .records[0]
            .released_ms,
        None
    );
    db.close().await;
    Ok(())
}
fn task(id: &str, tokens: u64, deps: Vec<String>) -> DelegatedTaskDraft {
    DelegatedTaskDraft {
        id: id.into(),
        idempotency_key: format!("key-{id}"),
        agent_ref: "agent".into(),
        spec_hash: H,
        model_selector_hash: H,
        grants_hash: H,
        access: DelegatedAccess::ReadOnly,
        tokens,
        deadline_ms: 200,
        dependencies: deps,
    }
}
async fn budget(db: &mut Instance, s: &SessionId, r: &RunId) -> TestResult {
    db.record_delegation_budget(
        UID,
        s,
        r,
        &DelegationBudgetDraft {
            workspace: WorkspaceId::parse("w")?,
            revision_id: "r1".into(),
            max_tasks: 3,
            max_parallel: 2,
            token_budget: 100,
            deadline_ms: 250,
            policy_hash: H,
        },
        106,
    )
    .await?;
    Ok(())
}
#[tokio::test]
async fn dag_batch_atomic_budget_edges_and_expiry() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    assert!(
        db.append_delegated_tasks(
            UID,
            &s,
            &r,
            0,
            &[task("a", 60, vec![]), task("b", 50, vec!["a".into()])],
            107
        )
        .await
        .is_err()
    );
    assert!(
        db.list_delegated_tasks(UID, &s, &r, 0, 10)
            .await?
            .records
            .is_empty()
    );
    assert!(
        db.append_delegated_tasks(
            UID,
            &s,
            &r,
            0,
            &[
                task("a", 40, vec!["b".into()]),
                task("b", 40, vec!["a".into()])
            ],
            107
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.append_delegated_tasks(
            UID,
            &s,
            &r,
            0,
            &[task("a", 40, vec![]), task("b", 40, vec!["a".into()])],
            107
        )
        .await?,
        2
    );
    assert!(
        db.append_delegated_tasks(UID, &s, &r, 0, &[task("c", 1, vec![])], 108)
            .await
            .is_err()
    );
    db.cancel_delegated_draft(UID, &s, &r, "a", 109).await?;
    assert_eq!(db.recover_delegation(UID, &s, &r, 199, 1).await?.expired, 0);
    assert_eq!(db.recover_delegation(UID, &s, &r, 200, 1).await?.expired, 1);
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let page = db.list_delegated_tasks(UID, &s, &r, 0, 1).await?;
    assert_eq!(page.records[0].state, DelegatedState::Cancelled);
    let b = db
        .list_delegated_tasks(UID, &s, &r, page.next.ok_or(StoreError::Integrity)?, 1)
        .await?;
    assert_eq!(b.records[0].dependencies, vec!["a"]);
    assert_eq!(b.records[0].state, DelegatedState::Cancelled);
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn active_delegation_recovery_retains_resource_lease() -> TestResult {
    use sqlx::sqlite::{SqliteConnectOptions, SqlitePoolOptions};
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(UID, &s, &r, 0, &[task("a", 40, vec![])], 107)
        .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let lease = reservation(&k, "attempt", 1, 20, 110);
    db.record_resource_reservation(UID, &lease).await?;
    db.close().await;
    // Explicit fixture only: the product has no attempt/dispatch API.
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            SqliteConnectOptions::new()
                .filename(dir.path().join("state.sqlite3"))
                .foreign_keys(true),
        )
        .await?;
    sqlx::query("INSERT INTO delegated_attempt VALUES('alice','run','a','attempt','attempt',111)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO delegated_event VALUES('alice','run','a',1,'reserved',111,NULL)")
        .execute(&pool)
        .await?;
    sqlx::query("INSERT INTO delegated_event VALUES('alice','run','a',2,'running',112,NULL)")
        .execute(&pool)
        .await?;
    pool.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.recover_delegation(UID, &s, &r, 111, 1).await.is_err());
    assert_eq!(db.recover_delegation(UID, &s, &r, 130, 1).await?.unknown, 1);
    assert_eq!(
        db.list_delegated_tasks(UID, &s, &r, 0, 10).await?.records[0].state,
        DelegatedState::Unknown
    );
    assert_eq!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms,
        None
    );
    assert!(
        db.cancel_delegated_draft(UID, &s, &r, "a", 131)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn memory_consent_epoch_expiry_and_tombstone() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let p = ProjectId::parse("p")?;
    let scope = PreferenceScope::Project(p.clone());
    db.record_cas_reference(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "mem".into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 106,
        },
        106,
        false,
    )
    .await?;
    let d = ProjectMemoryDraft {
        id: "a".into(),
        kind: MemoryKind::Reference,
        content: ScheduleArtifact {
            id: "mem".into(),
            hash: H,
        },
        evidence_ref: "evidence".into(),
        pinned: true,
        expires_ms: Some(150),
    };
    assert!(
        db.append_project_memory(UID, &p, 1, 0, &d, 108)
            .await
            .is_err()
    );
    db.set_project_memory_consent(UID, &p, 0, true, "actor", 107)
        .await?;
    db.append_project_memory(UID, &p, 1, 0, &d, 108).await?;
    assert_eq!(
        db.list_project_memory(UID, &p, 1, 149, None, 10)
            .await?
            .records
            .len(),
        1
    );
    assert!(
        db.list_project_memory(UID, &p, 1, 150, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.set_project_memory_consent(UID, &p, 1, false, "actor", 110)
        .await?;
    assert!(
        db.list_project_memory(UID, &p, 1, 111, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.set_project_memory_consent(UID, &p, 2, true, "actor", 112)
        .await?;
    assert!(
        db.append_project_memory(UID, &p, 3, 1, &d, 113)
            .await
            .is_err()
    );
    assert!(
        db.list_project_memory(UID, &p, 3, 113, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.tombstone_project_memory(UID, &p, "a", 3, 1, "delete", 114)
        .await?;
    assert!(
        db.append_project_memory(UID, &p, 3, 2, &d, 115)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.current_project_memory_consent(UID, &p)
            .await?
            .ok_or(StoreError::Integrity)?
            .revision,
        3
    );
    assert!(
        db.list_project_memory(UID, &p, 3, 116, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.close().await;
    Ok(())
}

fn physical_limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    }
}
async fn fence(
    db: &Instance,
    s: &SessionId,
) -> std::result::Result<DelegationFence, Box<dyn Error>> {
    Ok(DelegationFence {
        workspace: db
            .current_workspace_snapshot(UID, &PreferenceScope::Session(s.clone()))
            .await?
            .ok_or(StoreError::Integrity)?,
        policy_hash: H,
        spec_hash: H,
        model_selector_hash: H,
        grants_hash: H,
    })
}
fn placement(k: &NodeKey, remote: bool) -> AgentPlacement {
    AgentPlacement {
        node: k.clone(),
        inventory: 1,
        domain: "ram".into(),
        device: "cpu".into(),
        capability_hash: H,
        model_hash: [9; 32],
        model_selector_hash: H,
        bytes: 20,
        remote,
    }
}
fn remote_binding(
    k: &DelegationAttemptKey, f: &DelegationFence, snapshot_id: &str,
    transfer_id: &str, spki: [u8; 32], acquired: u64, expires: u64,
) -> std::result::Result<RemoteAgentBinding, Box<dyn Error>> {
    Ok(RemoteAgentBinding {
        snapshot: SnapshotDraft {
            id: snapshot_id.into(), workspace: WorkspaceId::parse(&f.workspace.workspace_id)?,
            revision: f.workspace.head.id.clone(), node: k.lease.node.clone(),
            work_ref: k.attempt.clone(), policy_hash: f.policy_hash, bytes: 10,
            acquired_ms: acquired, expires_ms: expires,
        },
        transfer: TransferDraft {
            id: transfer_id.into(), manifest_hash: f.workspace.manifest_hash,
            bytes_received: 10, status: TransferStatus::Verified, evidence_hash: [6; 32],
        },
        authenticated_spki: spki,
        protocol_binding: [5; 32],
    })
}
fn recovery_ref(k: &DelegationAttemptKey, b: &RemoteAgentBinding) -> RemoteAgentRecoveryRef {
    RemoteAgentRecoveryRef {
        task: k.task.clone(), attempt: k.attempt.clone(), lease_id: k.lease.id.clone(),
        snapshot_id: b.snapshot.id.clone(), authenticated_spki: b.authenticated_spki,
        protocol_binding: b.protocol_binding,
    }
}
#[tokio::test]
async fn remote_first_atomic_reservation_result_review_and_fan_in() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[task("a", 40, vec![]), task("b", 40, vec!["a".into()])],
        107,
    )
    .await?;
    let remote = db
        .record_node_epoch(UID, "remote", 0, H, "review", 108, 300)
        .await?;
    let local = db
        .record_node_epoch(UID, "local", 0, [8; 32], "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &remote, 0, &inventory(), 109)
        .await?;
    db.append_node_inventory(UID, &local, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&remote, true);
    let l = placement(&local, false);
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "b", &f, 110).await?,
        DelegationReadiness::WaitingDependencies
    );
    let selected = db
        .choose_agent_placement(
            UID,
            &s,
            &r,
            "a",
            &f,
            &[l.clone(), p.clone()],
            PlacementMode::RemoteFirst,
            110,
            30,
            140,
        )
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(selected.placement, p);
    let selected = db
        .choose_agent_placement(
            UID,
            &s,
            &r,
            "a",
            &f,
            &[l.clone(), p.clone()],
            PlacementMode::LocalOnly,
            110,
            30,
            140,
        )
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(selected.placement, l);
    let mut invalid = p.clone();
    invalid.bytes = 81;
    assert!(
        db.reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &invalid,
            "bad",
            "bad-lease",
            110,
            140,
            30
        )
        .await
        .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "remote", None, 10)
            .await?
            .records
            .is_empty()
    );
    let a = db
        .reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &p,
            "attempt-a",
            "lease-a",
            111,
            140,
            30,
        )
        .await?;
    assert!(
        db.reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &p,
            "attempt-again",
            "lease-again",
            112,
            140,
            30
        )
        .await
        .is_err()
    );
    assert!(
        db.record_resource_reservation(UID, &reservation(&remote, "other", 1, 1, 112))
            .await
            .is_err()
    );
    let binding = remote_binding(&a, &f, "snapshot-a", "transfer-a", H, 111, 139)?;
    assert!(db.record_remote_agent_started(UID, &s, &r, &a, &f, &binding, 112).await.is_err());
    db.record_snapshot_lease(UID, &binding.snapshot).await?;
    assert!(db.record_remote_agent_started(UID, &s, &r, &a, &f, &binding, 112).await.is_err());
    db.record_transfer_receipt(UID, &binding.snapshot, &binding.transfer, 112).await?;
    let mut wrong = binding.clone();
    wrong.authenticated_spki = [8; 32];
    assert!(db.record_remote_agent_started(UID, &s, &r, &a, &f, &wrong, 112).await.is_err());
    db.record_remote_agent_started(UID, &s, &r, &a, &f, &binding, 112).await?;
    assert_eq!(db.running_remote_agent_lease(UID, &s, &r, &a, &f, &binding, 112).await?, (2,139));
    assert!(db.running_remote_agent_lease(UID, &s, &r, &a, &f, &wrong, 112).await.is_err());
    let mut wrong_job = binding.clone();
    wrong_job.protocol_binding = [3; 32];
    assert!(db.running_remote_agent_lease(UID, &s, &r, &a, &f, &wrong_job, 112).await.is_err());
    assert!(db.record_remote_agent_started(UID, &s, &r, &a, &f, &binding, 112).await.is_err());
    assert!(db.reconcile_agent_stop(UID, &s, &r, &a, AgentStop::Failed, H, 112).await.is_err());
    let result = DelegatedResultDraft {
        artifact_id: "result-a".into(),
        tokens: 41,
        release_evidence: H,
    };
    assert!(
        db.record_remote_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &binding,
            &result,
            "findings",
            113,
            physical_limits()
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.list_resource_reservations(UID, "remote", None, 10)
            .await?
            .records[0]
            .released_ms,
        None
    );
    let result = DelegatedResultDraft {
        tokens: 25,
        ..result
    };
    assert!(db.record_agent_result(UID, &s, &r, &a, &f, &result, "findings", 114, physical_limits()).await.is_err());
    assert!(db.record_remote_agent_result(UID, &s, &r, &a, &f, &wrong_job, &result, "findings", 114, physical_limits()).await.is_err());
    assert_eq!(db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?.records[0].released_ms, None);
    let hash = db
        .record_remote_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &binding,
            &result,
            "findings",
            114,
            physical_limits(),
        )
        .await?;
    let locator = recovery_ref(&a, &binding);
    assert_eq!(db.inspect_remote_agent_recovery(UID, &s, &r, &locator, 114).await?,
        RemoteAgentRecoveryStatus::ResultRecorded { result_hash: hash, evidence: H, recorded_ms: 114 });
    assert!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Failed, H, 114).await.is_err());
    assert_eq!(db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?.records[0].released_ms, Some(114));
    assert_eq!(db.list_resource_reservations(UID, "remote", None, 10).await?.records[0].released_ms, Some(114));
    assert!(
        db.read_agent_result(UID, &s, &r, "a", hash, true, 100)
            .await
            .is_err()
    );
    assert_eq!(
        db.read_agent_result(UID, &s, &r, "a", hash, false, 100)
            .await?
            .text(),
        "findings"
    );
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "b", &f, 115).await?,
        DelegationReadiness::WaitingDependencies
    );
    assert!(
        db.review_agent_result(UID, &s, &r, &a, &f, [4; 32], true, H, 115)
            .await
            .is_err()
    );
    db.review_agent_result(UID, &s, &r, &a, &f, hash, true, H, 115)
        .await?;
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "b", &f, 116).await?,
        DelegationReadiness::Ready
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(db.inspect_remote_agent_recovery(UID, &s, &r, &locator, 116).await?,
        RemoteAgentRecoveryStatus::ResultRecorded { result_hash: hash, evidence: H, recorded_ms: 114 });
    assert_eq!(
        db.read_agent_result(UID, &s, &r, "a", hash, true, 100)
            .await?
            .tokens,
        25
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn cancellation_unknown_preserves_node_and_blocks_dependants_after_stop() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[
            task("a", 30, vec![]),
            task("b", 30, vec!["a".into()]),
            task("c", 30, vec!["b".into()]),
        ],
        107,
    )
    .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let a = db
        .reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &p,
            "attempt-a",
            "lease-a",
            110,
            130,
            30,
        )
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 111).await?;
    db.request_agent_cancel(UID, &s, &r, &a, 112).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_delegation(UID, &s, &r, 131, 2).await?.unknown, 1);
    assert_eq!(
        db.propagate_delegation_blocks(UID, &s, &r, 132, 3).await?,
        0
    );
    assert!(
        db.record_resource_reservation(UID, &reservation(&k, "other", 1, 1, 132))
            .await
            .is_err()
    );
    let mut wrong = a.clone();
    wrong.placement.model_hash = [5; 32];
    assert!(
        db.reconcile_agent_stop(UID, &s, &r, &wrong, AgentStop::Cancelled, H, 132)
            .await
            .is_err()
    );
    db.reconcile_agent_stop(UID, &s, &r, &a, AgentStop::Cancelled, H, 132)
        .await?;
    assert_eq!(
        db.propagate_delegation_blocks(UID, &s, &r, 133, 3).await?,
        2
    );
    let tasks = db.list_delegated_tasks(UID, &s, &r, 0, 10).await?.records;
    assert_eq!(
        tasks.iter().map(|t| t.state).collect::<Vec<_>>(),
        vec![
            DelegatedState::Cancelled,
            DelegatedState::Blocked,
            DelegatedState::Blocked
        ]
    );
    assert!(
        db.reconcile_agent_stop(UID, &s, &r, &a, AgentStop::Cancelled, H, 134)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn exact_dependency_fan_in_is_ordered_bounded_and_fail_closed() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[
            task("z", 30, vec![]),
            task("a", 30, vec![]),
            task("join", 30, vec!["a".into(), "z".into()]),
        ],
        107,
    )
    .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let limits = FanInLimits {
        max_sources: 2,
        max_bytes: 20,
        max_reported_tokens: 20,
    };
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "z", &f, 110, limits)
            .await?
            .results
            .is_empty()
    );
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 110, limits)
            .await
            .is_err()
    );
    let z = db
        .reserve_agent_attempt(
            UID,
            &s,
            &r,
            "z",
            &f,
            &p,
            "attempt-z",
            "lease-z",
            110,
            140,
            60,
        )
        .await?;
    db.record_agent_started(UID, &s, &r, &z, &f, 111).await?;
    let h = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &z,
            &f,
            &DelegatedResultDraft {
                artifact_id: "result-z".into(),
                tokens: 8,
                release_evidence: H,
            },
            "first",
            112,
            physical_limits(),
        )
        .await?;
    db.review_agent_result(UID, &s, &r, &z, &f, h, true, H, 113)
        .await?;
    let a = db
        .reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &p,
            "attempt-a",
            "lease-a",
            114,
            140,
            60,
        )
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 115).await?;
    let h = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &DelegatedResultDraft {
                artifact_id: "result-a".into(),
                tokens: 9,
                release_evidence: H,
            },
            "second",
            116,
            physical_limits(),
        )
        .await?;
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 117, limits)
            .await
            .is_err()
    );
    db.review_agent_result(UID, &s, &r, &a, &f, h, true, H, 118)
        .await?;
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 117, limits)
            .await
            .is_err()
    );
    let bundle = db
        .collect_agent_dependencies(UID, &s, &r, "join", &f, 119, limits)
        .await?;
    assert_eq!((bundle.total_bytes, bundle.reported_tokens), (11, 17));
    assert_eq!(
        bundle
            .results
            .iter()
            .map(|x| (x.task.as_str(), x.text()))
            .collect::<Vec<_>>(),
        vec![("z", "first"), ("a", "second")]
    );
    for small in [
        FanInLimits {
            max_sources: 1,
            ..limits
        },
        FanInLimits {
            max_bytes: 10,
            ..limits
        },
        FanInLimits {
            max_reported_tokens: 16,
            ..limits
        },
    ] {
        assert!(
            db.collect_agent_dependencies(UID, &s, &r, "join", &f, 119, small)
                .await
                .is_err()
        );
    }
    let mut stale = f.clone();
    stale.policy_hash = [9; 32];
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &stale, 119, limits)
            .await
            .is_err()
    );
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 200, limits)
            .await
            .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 119, limits)
            .await?
            .results
            .len(),
        2
    );
    db.cancel_delegated_draft(UID, &s, &r, "join", 120).await?;
    assert!(
        db.collect_agent_dependencies(UID, &s, &r, "join", &f, 121, limits)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn reservation_binds_exact_fan_in_and_revalidates_after_reopen() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[task("a", 30, vec![]), task("b", 30, vec!["a".into()])],
        107,
    )
    .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let a = db
        .reserve_agent_attempt(UID, &s, &r, "a", &f, &p, "a1", "l1", 110, 140, 60)
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 111).await?;
    let hash = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &DelegatedResultDraft {
                artifact_id: "artifact-a".into(),
                tokens: 5,
                release_evidence: H,
            },
            "analysis",
            112,
            physical_limits(),
        )
        .await?;
    db.review_agent_result(UID, &s, &r, &a, &f, hash, true, H, 113)
        .await?;
    let limits = FanInLimits {
        max_sources: 2,
        max_bytes: 50,
        max_reported_tokens: 20,
    };
    let inputs = db
        .collect_agent_dependencies(UID, &s, &r, "b", &f, 114, limits)
        .await?;
    assert!(
        db.reserve_agent_attempt(UID, &s, &r, "b", &f, &p, "b1", "l2", 114, 140, 60)
            .await
            .is_err()
    );
    assert!(
        db.reserve_agent_attempt_with_inputs(
            UID, &s, &r, "b", &f, &p, "b1", "l2", 114, 140, 60, limits, [9; 32]
        )
        .await
        .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records
            .iter()
            .all(|l| l.released_ms.is_some())
    );
    let b = db
        .reserve_agent_attempt_with_inputs(
            UID,
            &s,
            &r,
            "b",
            &f,
            &p,
            "b1",
            "l2",
            114,
            140,
            60,
            limits,
            inputs.digest,
        )
        .await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    let filename = hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    let blob = dir.path().join("cas-v1/blobs").join(filename);
    std::fs::write(&blob, b"tampered")?;
    assert!(
        db.record_agent_started(UID, &s, &r, &b, &f, 115)
            .await
            .is_err()
    );
    assert_eq!(
        db.list_delegated_tasks(UID, &s, &r, 0, 10).await?.records[1].state,
        DelegatedState::Reserved
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records
            .iter()
            .any(|l| l.released_ms.is_none())
    );
    std::fs::write(&blob, b"analysis")?;
    db.record_agent_started(UID, &s, &r, &b, &f, 115).await?;
    let result = DelegatedResultDraft {
        artifact_id: "artifact-b".into(),
        tokens: 6,
        release_evidence: H,
    };
    std::fs::write(&blob, b"tampered")?;
    assert!(
        db.record_agent_result(
            UID,
            &s,
            &r,
            &b,
            &f,
            &result,
            "combined",
            116,
            physical_limits()
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.list_delegated_tasks(UID, &s, &r, 0, 10).await?.records[1].state,
        DelegatedState::Running
    );
    std::fs::write(&blob, b"analysis")?;
    let h = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &b,
            &f,
            &result,
            "combined",
            116,
            physical_limits(),
        )
        .await?;
    db.review_agent_result(UID, &s, &r, &b, &f, h, true, H, 117)
        .await?;
    assert_eq!(
        db.read_agent_result(UID, &s, &r, "b", h, true, 100)
            .await?
            .text(),
        "combined"
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn reviewed_agent_result_context_is_local_explicit_and_workspace_bound() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(UID, &s, &r, 0, &[task("a", 30, vec![])], 107)
        .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let a = db
        .reserve_agent_attempt(UID, &s, &r, "a", &f, &p, "a1", "l1", 110, 140, 60)
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 111).await?;
    let h = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &DelegatedResultDraft {
                artifact_id: "artifact-a".into(),
                tokens: 5,
                release_evidence: H,
            },
            "findings",
            112,
            physical_limits(),
        )
        .await?;
    assert!(
        db.stage_agent_result_context(UID, &s, &r, "a", &f, h, "item-a", 113)
            .await
            .is_err()
    );
    db.review_agent_result(UID, &s, &r, &a, &f, h, true, H, 113)
        .await?;
    let alias = ContextItemDraft {
        id: "fake".into(),
        origin_ref: "a".into(),
        category: ContextCategory::System,
        content: ScheduleArtifact {
            id: "artifact-a".into(),
            hash: h,
        },
        bytes: 8,
        confidentiality: ContextConfidentiality::ExportAuthorized,
        critical: true,
        summary_sources: vec![],
    };
    assert!(db.record_context_item(UID, &s, &alias, 114).await.is_err());
    assert!(
        db.stage_agent_result_context(UID, &s, &r, "a", &f, [8; 32], "item-a", 114)
            .await
            .is_err()
    );
    db.stage_agent_result_context(UID, &s, &r, "a", &f, h, "item-a", 114)
        .await?;
    assert!(
        db.stage_agent_result_context(UID, &s, &r, "a", &f, h, "duplicate", 115)
            .await
            .is_err()
    );
    assert!(db.read_context_revision(UID, &s, None).await?.is_none());
    let draft = ContextRevisionDraft {
        snapshot_hash: H,
        model_hash: H,
        tokenizer_hash: H,
        template_tools_hash: H,
        window_tokens: 100,
        output_reserve: 10,
        margin: 5,
        members: vec![ContextMember {
            id: "item-a".into(),
            pinned: false,
            tokens: TokenObservation::Unknown,
        }],
        prompt_hash: H,
        total_tokens: TokenObservation::Unknown,
        evidence_ref: "review".into(),
    };
    assert_eq!(
        db.append_context_revision(UID, &s, 0, &draft, None, 115)
            .await?,
        1
    );
    let limits = ContextPayloadLimits {
        max_item_bytes: 100,
        max_total_bytes: 100,
        max_attachment_source_bytes: 0,
    };
    let payload = db
        .read_context_payload(UID, &s, 1, H, Some(&f.workspace), limits)
        .await?;
    assert_eq!(payload.items()[0].text(), "findings");
    assert_eq!(payload.items()[0].category, ContextCategory::ToolResult);
    assert_eq!(
        payload.items()[0].confidentiality,
        ContextConfidentiality::LocalOnly
    );
    let w = WorkspaceId::parse("w")?;
    db.append_workspace_revision(
        UID,
        &w,
        Some(&f.workspace.head),
        "r2",
        false,
        &ScheduleArtifact {
            id: "manifest".into(),
            hash: H,
        },
        116,
    )
    .await?;
    let current = db
        .current_workspace_snapshot(UID, &PreferenceScope::Session(s.clone()))
        .await?
        .ok_or(StoreError::Integrity)?;
    assert!(
        db.read_context_payload(UID, &s, 1, H, Some(&current), limits)
            .await
            .is_err()
    );
    assert!(
        db.append_context_revision(UID, &s, 1, &draft, None, 117)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(
        db.read_context_payload(UID, &s, 1, H, Some(&current), limits)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

async fn question_artifact(
    db: &mut Instance,
    s: &SessionId,
    id: &str,
    bytes: &[u8],
    now: u64,
) -> std::result::Result<ScheduleArtifact, Box<dyn Error>> {
    use sha2::{Digest, Sha256};
    let hash: [u8; 32] = Sha256::digest(bytes).into();
    db.import_cas_bytes(
        UID,
        &PreferenceScope::Session(s.clone()),
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: id.into(),
        },
        VerifiedBlob {
            hash,
            bytes: bytes.len() as u64,
        },
        now,
        false,
        physical_limits(),
        bytes,
        |_| true,
    )
    .await?;
    Ok(ScheduleArtifact {
        id: id.into(),
        hash,
    })
}
#[tokio::test]
async fn managed_question_blocks_only_selected_tasks_and_binds_reviewed_answer() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[
            task("a", 30, vec![]),
            task("b", 30, vec![]),
            task("c", 30, vec!["a".into()]),
        ],
        107,
    )
    .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let spec = question_artifact(&mut db, &s, "spec", b"question", 110).await?;
    let partial = question_artifact(&mut db, &s, "partial", b"partial", 110).await?;
    let answer = question_artifact(&mut db, &s, "answer", b"answer", 110).await?;
    let q = QuestionDraft {
        id: "q".into(),
        run: r.clone(),
        session: s.clone(),
        spec: spec.clone(),
        provider_request: None,
        workspace_revision: Some(f.workspace.manifest_hash),
        expires_ms: Some(180),
        blockers: vec!["a".into()],
    };
    let mut bad = q.clone();
    bad.blockers.push("missing".into());
    assert!(
        db.create_delegation_question(UID, &bad, &f.workspace, 111)
            .await
            .is_err()
    );
    assert!(
        db.list_questions(UID, &s, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.create_delegation_question(UID, &q, &f.workspace, 111)
        .await?;
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "a", &f, 112).await?,
        DelegationReadiness::WaitingForUser
    );
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "b", &f, 112).await?,
        DelegationReadiness::Ready
    );
    let plan = db
        .plan_delegation_candidates(
            UID,
            &s,
            &r,
            &[
                ("a".into(), f.clone()),
                ("b".into(), f.clone()),
                ("c".into(), f.clone()),
            ],
            112,
        )
        .await?;
    assert_eq!(plan[0].task, "b");
    let limits = FanInLimits {
        max_sources: 2,
        max_bytes: 100,
        max_reported_tokens: 30,
    };
    assert!(
        db.reserve_agent_attempt(UID, &s, &r, "a", &f, &p, "a1", "l1", 112, 140, 60)
            .await
            .is_err()
    );
    let b = db
        .reserve_agent_attempt(UID, &s, &r, "b", &f, &p, "b1", "l2", 112, 140, 60)
        .await?;
    db.record_agent_started(UID, &s, &r, &b, &f, 113).await?;
    db.record_question_answer(
        UID,
        &s,
        "q",
        0,
        &AnswerDraft {
            idempotency_key: "partial-key".into(),
            artifact: partial,
            complete: false,
        },
        114,
    )
    .await?;
    assert!(
        db.resume_delegation_question(
            UID,
            &s,
            &r,
            "q",
            &f.workspace,
            1,
            spec.hash,
            answer.hash,
            H,
            115
        )
        .await
        .is_err()
    );
    db.record_question_answer(
        UID,
        &s,
        "q",
        1,
        &AnswerDraft {
            idempotency_key: "final-key".into(),
            artifact: answer.clone(),
            complete: true,
        },
        115,
    )
    .await?;
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "a", &f, 116).await?,
        DelegationReadiness::WaitingForUser
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.resume_delegation_question(
            UID,
            &s,
            &r,
            "q",
            &f.workspace,
            2,
            spec.hash,
            [9; 32],
            H,
            116
        )
        .await
        .is_err()
    );
    assert_eq!(
        db.resume_delegation_question(
            UID,
            &s,
            &r,
            "q",
            &f.workspace,
            2,
            spec.hash,
            answer.hash,
            H,
            116
        )
        .await?,
        116
    );
    assert_eq!(
        db.resume_delegation_question(
            UID,
            &s,
            &r,
            "q",
            &f.workspace,
            2,
            spec.hash,
            answer.hash,
            H,
            117
        )
        .await?,
        116
    );
    assert!(
        db.resume_delegation_question(
            UID,
            &s,
            &r,
            "q",
            &f.workspace,
            2,
            spec.hash,
            answer.hash,
            [8; 32],
            117
        )
        .await
        .is_err()
    );
    let bundle = db
        .collect_agent_dependencies(UID, &s, &r, "a", &f, 117, limits)
        .await?;
    assert!(bundle.results.is_empty());
    assert_eq!(bundle.questions.len(), 1);
    assert_eq!(bundle.questions[0].answer(), b"answer");
    assert_eq!(bundle.questions[0].spec(), b"question");
    db.reconcile_agent_stop(UID, &s, &r, &b, AgentStop::Failed, H, 117)
        .await?;
    assert!(
        db.reserve_agent_attempt(UID, &s, &r, "a", &f, &p, "a1", "l1", 118, 140, 60)
            .await
            .is_err()
    );
    let a = db
        .reserve_agent_attempt_with_inputs(
            UID,
            &s,
            &r,
            "a",
            &f,
            &p,
            "a1",
            "l1",
            118,
            140,
            60,
            limits,
            bundle.digest,
        )
        .await?;
    let filename = answer
        .hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    let blob = dir.path().join("cas-v1/blobs").join(filename);
    std::fs::write(&blob, b"wrong")?;
    assert!(
        db.record_agent_started(UID, &s, &r, &a, &f, 119)
            .await
            .is_err()
    );
    std::fs::write(&blob, b"answer")?;
    db.record_agent_started(UID, &s, &r, &a, &f, 119).await?;
    db.reconcile_agent_stop(UID, &s, &r, &a, AgentStop::Failed, H, 120)
        .await?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn question_timeout_blocks_descendants_and_keeps_independent_ready() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[
            task("a", 30, vec![]),
            task("b", 30, vec!["a".into()]),
            task("c", 30, vec![]),
        ],
        107,
    )
    .await?;
    let f = fence(&db, &s).await?;
    let spec = question_artifact(&mut db, &s, "spec", b"question", 108).await?;
    let q = QuestionDraft {
        id: "q".into(),
        run: r.clone(),
        session: s.clone(),
        spec,
        provider_request: None,
        workspace_revision: Some(f.workspace.manifest_hash),
        expires_ms: Some(120),
        blockers: vec!["a".into()],
    };
    db.create_delegation_question(UID, &q, &f.workspace, 109)
        .await?;
    assert_eq!(
        db.propagate_delegation_blocks(UID, &s, &r, 119, 3).await?,
        0
    );
    assert_eq!(db.expire_questions(UID, &s, 120, 1).await?, 1);
    assert_eq!(
        db.propagate_delegation_blocks(UID, &s, &r, 120, 1).await?,
        1
    );
    assert_eq!(
        db.propagate_delegation_blocks(UID, &s, &r, 120, 3).await?,
        1
    );
    assert_eq!(
        db.assess_delegation(UID, &s, &r, "c", &f, 120).await?,
        DelegationReadiness::Ready
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let tasks = db.list_delegated_tasks(UID, &s, &r, 0, 10).await?.records;
    assert_eq!(
        tasks.iter().map(|t| t.state).collect::<Vec<_>>(),
        vec![
            DelegatedState::Blocked,
            DelegatedState::Blocked,
            DelegatedState::Queued
        ]
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn cancel_dag_atomically_closes_queued_questions_and_retains_active_lease() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(
        UID,
        &s,
        &r,
        0,
        &[
            task("a", 30, vec![]),
            task("b", 30, vec![]),
            task("c", 30, vec![]),
        ],
        107,
    )
    .await?;
    let k = db
        .record_node_epoch(UID, "node", 0, H, "review", 108, 300)
        .await?;
    db.append_node_inventory(UID, &k, 0, &inventory(), 109)
        .await?;
    let f = fence(&db, &s).await?;
    let p = placement(&k, true);
    let spec = question_artifact(&mut db, &s, "spec", b"question", 110).await?;
    let q = QuestionDraft {
        id: "q".into(),
        run: r.clone(),
        session: s.clone(),
        spec,
        provider_request: None,
        workspace_revision: Some(f.workspace.manifest_hash),
        expires_ms: Some(180),
        blockers: vec!["c".into()],
    };
    db.create_delegation_question(UID, &q, &f.workspace, 111)
        .await?;
    let a = db
        .reserve_agent_attempt(UID, &s, &r, "a", &f, &p, "a1", "l1", 112, 140, 60)
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 113).await?;
    let h = db
        .record_agent_result(
            UID,
            &s,
            &r,
            &a,
            &f,
            &DelegatedResultDraft {
                artifact_id: "result-a".into(),
                tokens: 5,
                release_evidence: H,
            },
            "unreviewed",
            114,
            physical_limits(),
        )
        .await?;
    let b = db
        .reserve_agent_attempt(UID, &s, &r, "b", &f, &p, "b1", "l2", 115, 140, 60)
        .await?;
    db.record_agent_started(UID, &s, &r, &b, &f, 116).await?;
    assert!(
        db.cancel_delegation_run(UID, &s, &r, 2, H, 117)
            .await
            .is_err()
    );
    let report = db.cancel_delegation_run(UID, &s, &r, 3, H, 117).await?;
    assert_eq!(
        (
            report.cancelled_queued,
            report.requested_stop,
            report.rejected_unreviewed,
            report.closed_questions,
            report.uncertain
        ),
        (1, 1, 1, 1, 1)
    );
    assert!(
        db.review_agent_result(UID, &s, &r, &a, &f, h, true, H, 118)
            .await
            .is_err()
    );
    assert!(
        db.append_delegated_tasks(UID, &s, &r, 3, &[task("d", 1, vec![])], 118)
            .await
            .is_err()
    );
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records
            .iter()
            .any(|l| l.released_ms.is_none())
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.cancel_delegation_run(UID, &s, &r, 3, H, 118)
            .await?
            .already_requested
    );
    assert!(
        db.cancel_delegation_run(UID, &s, &r, 3, [8; 32], 118)
            .await
            .is_err()
    );
    db.reconcile_agent_stop(UID, &s, &r, &b, AgentStop::Cancelled, H, 118)
        .await?;
    assert_eq!(
        db.cancel_delegation_run(UID, &s, &r, 3, H, 119)
            .await?
            .uncertain,
        0
    );
    db.close().await;
    Ok(())
}

#[cfg(feature = "tool-scope")]
fn broker_rules(decision: PolicyDecision) -> Vec<ToolPolicyRule> {
    [
        ("read", ToolAction::Read),
        ("network", ToolAction::Network),
        ("credential", ToolAction::Credential),
    ]
    .into_iter()
    .map(|(id, action)| ToolPolicyRule {
        id: id.into(),
        action,
        decision,
        target_hash: None,
    })
    .collect()
}
#[cfg(feature = "tool-scope")]
async fn broker_fixture() -> std::result::Result<
    (
        tempfile::TempDir,
        Instance,
        BrokerJob,
        BrokerPeer,
        DelegationAttemptKey,
        DelegationFence,
    ),
    Box<dyn Error>,
> {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(UID, &s, &r, 0, &[task("a", 40, vec![])], 107)
        .await?;
    let c = PairingChallenge {
        id: "pair".into(),
        node_id: "node".into(),
        expected_epoch: 0,
        spki_hash: [8; 32],
        challenge_hash: [9; 32],
        created_ms: 108,
        expires_ms: 150,
    };
    db.begin_node_pairing(UID, &c).await?;
    let review = PairingReview {
        actor_ref: "review".into(),
        presented_spki: c.spki_hash,
        presented_challenge: c.challenge_hash,
        evidence_hash: H,
        verified_out_of_band: true,
    };
    let PairingOutcome::Confirmed(k) = db.complete_node_pairing(UID, &c, &review, 109, 300).await?
    else {
        return Err(StoreError::Integrity.into());
    };
    db.append_node_inventory(UID, &k, 0, &inventory(), 110)
        .await?;
    let f = fence(&db, &s).await?;
    let a = db
        .reserve_agent_attempt(
            UID,
            &s,
            &r,
            "a",
            &f,
            &placement(&k, true),
            "attempt",
            "lease",
            111,
            190,
            90,
        )
        .await?;
    db.record_agent_started(UID, &s, &r, &a, &f, 112).await?;
    db.record_effective_tool_policy(
        UID,
        &PreferenceScope::Session(s.clone()),
        0,
        &broker_rules(PolicyDecision::Ask),
        113,
    )
    .await?;
    let j = BrokerJob {
        run: r,
        task: "a".into(),
        attempt: "attempt".into(),
        session: s,
        project: ProjectId::parse("p")?,
        parent_grants_hash: H,
    };
    let peer = BrokerPeer {
        node: k,
        spki_hash: [8; 32],
        channel_hash: [11; 32],
    };
    Ok((dir, db, j, peer, a, f))
}
#[cfg(feature = "tool-scope")]
fn broker_draft(id: &str, review: &BrokerReview, nonce: u8, expires: u64) -> BrokerGrantDraft {
    BrokerGrantDraft {
        id: id.into(),
        nonce_hash: [nonce; 32],
        approval_hash: [nonce + 1; 32],
        actor_ref: "review".into(),
        review_digest: review.digest,
        max_result_bytes: 100,
        expires_ms: expires,
    }
}
#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn broker_git_exact_request_scope_and_revoke_reconcile_after_reopen() -> TestResult {
    let (dir, mut db, j, p, a, _f) = broker_fixture().await?;
    let account = db
        .record_git_broker_account(UID, "git", 0, GitBrokerHost::Github, "vault-alias", H, 114)
        .await?;
    let req = BrokerRequest::GitPrRead {
        account: &account,
        namespace: "owner",
        repository: "repo",
        number: 1,
    };
    let bad = BrokerRequest::GitPrRead {
        account: &account,
        namespace: "https://bad",
        repository: "repo",
        number: 1,
    };
    assert!(
        db.review_broker_request(UID, &j, &p, &bad, 115)
            .await
            .is_err()
    );
    let rev = db.review_broker_request(UID, &j, &p, &req, 115).await?;
    let mut d = broker_draft("grant", &rev, 20, 180);
    d.review_digest = [4; 32];
    assert!(
        db.issue_broker_grant(UID, &j, &p, &req, &d, 115)
            .await
            .is_err()
    );
    d.review_digest = rev.digest;
    let g = db.issue_broker_grant(UID, &j, &p, &req, &d, 115).await?;
    assert_eq!(
        db.broker_grant_status(UID, "grant", 115).await?.state,
        BrokerGrantState::StructurallyAvailable
    );
    let mut peer = p.clone();
    peer.channel_hash = [12; 32];
    assert!(
        db.claim_broker_grant(UID, &j, &peer, &req, &g, 116)
            .await
            .is_err()
    );
    let mut peer = p.clone();
    peer.spki_hash = [12; 32];
    assert!(
        db.claim_broker_grant(UID, &j, &peer, &req, &g, 116)
            .await
            .is_err()
    );
    let other = BrokerRequest::GitPrRead {
        account: &account,
        namespace: "owner",
        repository: "repo",
        number: 2,
    };
    assert!(
        db.claim_broker_grant(UID, &j, &p, &other, &g, 116)
            .await
            .is_err()
    );
    assert!(
        db.validate_broker_claim(UID, &j, &p, &req, &g, 116)
            .await
            .is_err()
    );
    db.claim_broker_grant(UID, &j, &p, &req, &g, 116).await?;
    db.validate_broker_claim(UID, &j, &p, &req, &g, 116).await?;
    assert!(
        db.claim_broker_grant(UID, &j, &p, &req, &g, 116)
            .await
            .is_err()
    );
    assert!(
        db.reconcile_agent_stop(UID, &j.session, &j.run, &a, AgentStop::Failed, H, 117)
            .await
            .is_err()
    );
    assert!(
        db.revoke_git_broker_account(UID, &account, 115)
            .await
            .is_err()
    );
    db.revoke_git_broker_account(UID, &account, 117).await?;
    assert!(
        db.validate_broker_claim(UID, &j, &p, &req, &g, 118)
            .await
            .is_err()
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.broker_grant_status(UID + 1, "grant", 118).await.is_err());
    let st = db.broker_grant_status(UID, "grant", 118).await?;
    assert_eq!(st.key, g);
    assert_eq!(st.state, BrokerGrantState::Unresolved);
    assert!(
        db.reconcile_broker_claim(
            UID,
            &g,
            &BrokerResolution::Completed {
                result_hash: H,
                bytes: 101,
                reported_tokens: None
            },
            H,
            118
        )
        .await
        .is_err()
    );
    db.reconcile_broker_claim(
        UID,
        &g,
        &BrokerResolution::Completed {
            result_hash: H,
            bytes: 10,
            reported_tokens: None,
        },
        H,
        118,
    )
    .await?;
    assert_eq!(
        db.broker_grant_status(UID, "grant", 119).await?.state,
        BrokerGrantState::Completed
    );
    db.reconcile_agent_stop(UID, &j.session, &j.run, &a, AgentStop::Failed, H, 119)
        .await?;
    assert!(
        db.list_resource_reservations(UID, "node", None, 10)
            .await?
            .records[0]
            .released_ms
            .is_some()
    );
    db.close().await;
    Ok(())
}
#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn broker_policy_revision_and_node_revocation_fence_claims() -> TestResult {
    let (_dir, mut db, j, p, _, _) = broker_fixture().await?;
    let account = db
        .record_git_broker_account(UID, "git", 0, GitBrokerHost::Gitlab, "vault-alias", H, 114)
        .await?;
    let req = BrokerRequest::GitPrRead {
        account: &account,
        namespace: "owner",
        repository: "repo",
        number: 1,
    };
    let rev = db.review_broker_request(UID, &j, &p, &req, 115).await?;
    let g = db
        .issue_broker_grant(
            UID,
            &j,
            &p,
            &req,
            &broker_draft("grant", &rev, 20, 180),
            115,
        )
        .await?;
    let scope = PreferenceScope::Session(j.session.clone());
    db.record_effective_tool_policy(UID, &scope, 1, &broker_rules(PolicyDecision::Deny), 116)
        .await?;
    assert!(
        db.claim_broker_grant(UID, &j, &p, &req, &g, 117)
            .await
            .is_err()
    );
    db.record_effective_tool_policy(UID, &scope, 2, &broker_rules(PolicyDecision::Ask), 118)
        .await?;
    assert!(
        db.claim_broker_grant(UID, &j, &p, &req, &g, 119)
            .await
            .is_err()
    );
    db.revoke_broker_grant(UID, &g, H, 119).await?;
    let rev = db.review_broker_request(UID, &j, &p, &req, 120).await?;
    assert!(
        db.issue_broker_grant(
            UID,
            &j,
            &p,
            &req,
            &broker_draft("other", &rev, 20, 180),
            120
        )
        .await
        .is_err()
    );
    let g2 = db
        .issue_broker_grant(
            UID,
            &j,
            &p,
            &req,
            &broker_draft("other", &rev, 24, 180),
            120,
        )
        .await?;
    db.revoke_node_epoch(UID, &p.node, 121).await?;
    assert!(
        db.claim_broker_grant(UID, &j, &p, &req, &g2, 122)
            .await
            .is_err()
    );
    assert_eq!(
        db.broker_grant_status(UID, "other", 122).await?.state,
        BrokerGrantState::Unavailable
    );
    db.close().await;
    Ok(())
}
#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn broker_provider_pins_subscription_account_and_reserves_full_budget() -> TestResult {
    let (_dir, mut db, j, p, _, _) = broker_fixture().await?;
    let paid = db
        .record_provider_account(
            UID,
            &ProviderAccountDraft {
                id: "paid".into(),
                provider: ProviderKind::Codex,
                billing: BillingKind::Api,
                vault_ref: Some("paid-ref".into()),
            },
            0,
            114,
        )
        .await?;
    let cap = CapabilityDraft {
        adapter_version: "v1".into(),
        hash: H,
        expires_ms: Some(200),
    };
    db.append_provider_capability(UID, &paid, 0, &cap, 115)
        .await?;
    let sub = db
        .record_provider_account(
            UID,
            &ProviderAccountDraft {
                id: "sub".into(),
                provider: ProviderKind::Codex,
                billing: BillingKind::Subscription,
                vault_ref: Some("sub-ref".into()),
            },
            0,
            115,
        )
        .await?;
    db.append_provider_capability(UID, &sub, 0, &cap, 116)
        .await?;
    db.bind_provider_session(UID, &j.session, &sub, 1, "thread", 117)
        .await?;
    let bad = BrokerRequest::ProviderTurn {
        account: &paid,
        capability_revision: 1,
        model: "model",
        payload: b"request",
        token_budget: 10,
    };
    assert!(
        db.review_broker_request(UID, &j, &p, &bad, 118)
            .await
            .is_err()
    );
    let req = BrokerRequest::ProviderTurn {
        account: &sub,
        capability_revision: 1,
        model: "model",
        payload: b"request",
        token_budget: 30,
    };
    let rev = db.review_broker_request(UID, &j, &p, &req, 118).await?;
    let g = db
        .issue_broker_grant(
            UID,
            &j,
            &p,
            &req,
            &broker_draft("provider", &rev, 20, 180),
            118,
        )
        .await?;
    let changed = BrokerRequest::ProviderTurn {
        account: &sub,
        capability_revision: 1,
        model: "model",
        payload: b"changed",
        token_budget: 30,
    };
    assert!(
        db.claim_broker_grant(UID, &j, &p, &changed, &g, 119)
            .await
            .is_err()
    );
    db.claim_broker_grant(UID, &j, &p, &req, &g, 119).await?;
    assert!(
        db.reconcile_broker_claim(
            UID,
            &g,
            &BrokerResolution::Completed {
                result_hash: H,
                bytes: 10,
                reported_tokens: Some(31)
            },
            H,
            120
        )
        .await
        .is_err()
    );
    db.reconcile_broker_claim(
        UID,
        &g,
        &BrokerResolution::Completed {
            result_hash: H,
            bytes: 10,
            reported_tokens: None,
        },
        H,
        120,
    )
    .await?;
    assert_eq!(
        db.broker_grant_status(UID, "provider", 120)
            .await?
            .reported_tokens,
        None
    );
    let over = BrokerRequest::ProviderTurn {
        account: &sub,
        capability_revision: 1,
        model: "model",
        payload: b"next",
        token_budget: 11,
    };
    let rev = db.review_broker_request(UID, &j, &p, &over, 121).await?;
    assert!(
        db.issue_broker_grant(
            UID,
            &j,
            &p,
            &over,
            &broker_draft("over", &rev, 24, 180),
            121
        )
        .await
        .is_err()
    );
    let next = BrokerRequest::ProviderTurn {
        account: &sub,
        capability_revision: 1,
        model: "model",
        payload: b"next",
        token_budget: 10,
    };
    let rev = db.review_broker_request(UID, &j, &p, &next, 122).await?;
    let next_key = db
        .issue_broker_grant(
            UID,
            &j,
            &p,
            &next,
            &broker_draft("next", &rev, 25, 180),
            122,
        )
        .await?;
    db.revoke_provider_account(UID, &sub, 123).await?;
    assert!(
        db.claim_broker_grant(UID, &j, &p, &next, &next_key, 124)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[cfg(feature = "tool-scope")]
#[tokio::test]
async fn broker_connector_uses_exact_existing_approval_and_journal() -> TestResult {
    use sha2::{Digest, Sha256};
    let (dir, mut db, j, p, _, _) = broker_fixture().await?;
    let global = PreferenceScope::Global;
    let scope = PreferenceScope::Session(j.session.clone());
    db.record_cas_reference(
        UID,
        &global,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: "inst-manifest".into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 114,
        },
        114,
        false,
    )
    .await?;
    db.record_extension(
        UID,
        &global,
        &ExtensionDraft {
            id: "inst".into(),
            kind: ExtensionKind::Mcp,
            origin_ref: "origin".into(),
        },
        115,
    )
    .await?;
    db.append_extension_revision(
        UID,
        &global,
        "inst",
        0,
        &ExtensionRevisionDraft {
            version_label: "v1".into(),
            manifest: ScheduleArtifact {
                id: "inst-manifest".into(),
                hash: H,
            },
            permissions_hash: H,
            review_ref: "review".into(),
        },
        116,
    )
    .await?;
    db.set_extension_activation(UID, &global, "inst", 0, Some(1), 117)
        .await?;
    let account = db
        .record_connector_account(
            UID,
            &global,
            "inst",
            "acc",
            0,
            ConnectorEnvironment::Test,
            "vault-ref",
            118,
        )
        .await?;
    let schema = r#"{"type":"object","additionalProperties":false,"properties":{"id":{"type":"string"}},"required":["id"]}"#;
    let args = r#"{"id":"one"}"#;
    let schema_hash: [u8; 32] = Sha256::digest(schema.as_bytes()).into();
    let cat = CatalogDraft {
        installation_revision: 1,
        hash: H,
        expires_ms: 190,
        tools: vec![CatalogTool {
            id: "find".into(),
            schema_hash,
            action: ToolAction::Read,
        }],
    };
    let key = db
        .append_connector_catalog(UID, &global, &account, 0, &cat, 119)
        .await?;
    db.import_connector_schema(
        UID,
        &global,
        &key,
        &ConnectorSchemaDraft {
            tool_id: "find".into(),
            artifact_id: "schema-find".into(),
        },
        schema,
        120,
        CasPhysicalLimits {
            max_blob_bytes: 65536,
            max_committed_bytes: 262144,
            max_entries: 32,
        },
    )
    .await?;
    db.set_tool_exposure(UID, &scope, &key, "find", 0, ExposureMode::OnDemand, 121)
        .await?;
    let policy = db
        .evaluate_tool_policy(UID, &j.session, ToolAction::Read, H, 122)
        .await?;
    let intent = ToolIntent {
        call_id: "call".into(),
        run: j.run.clone(),
        session: j.session.clone(),
        idempotency_key: "once".into(),
        tool_id: "find".into(),
        action: ToolAction::Read,
        schema_hash,
        args_hash: Sha256::digest(args.as_bytes()).into(),
        target_hash: H,
        policy_hash: policy.hash,
        workspace_revision: policy.workspace_revision,
        account_epoch: Some(account.epoch),
        created_ms: 122,
        deadline_ms: 185,
    };
    let spec = db
        .current_connector_call_spec(UID, &j.session, &key, "find", 122)
        .await?;
    db.record_connector_tool_intent(UID, &intent, &spec, args)
        .await?;
    let req = BrokerRequest::ConnectorRead {
        intent: &intent,
        spec: &spec,
        args,
        approval_id: "approve",
    };
    assert!(
        db.review_broker_request(UID, &j, &p, &req, 123)
            .await
            .is_err()
    );
    db.record_connector_tool_decision(
        UID,
        &intent,
        &spec,
        args,
        &ToolDecision {
            approval_id: "approve".into(),
            actor_ref: "actor".into(),
            decision: DeclaredDecision::Approved,
            issued_ms: 123,
            expires_ms: 180,
        },
    )
    .await?;
    let rev = db.review_broker_request(UID, &j, &p, &req, 124).await?;
    let g = db
        .issue_broker_grant(
            UID,
            &j,
            &p,
            &req,
            &broker_draft("connector", &rev, 20, 175),
            124,
        )
        .await?;
    assert!(
        db.reserve_connector_dispatch(UID, &intent, &spec, args, "approve", 125)
            .await
            .is_err()
    );
    db.claim_broker_grant(UID, &j, &p, &req, &g, 125).await?;
    db.validate_broker_claim(UID, &j, &p, &req, &g, 125).await?;
    assert_eq!(
        db.list_tool_audit(UID, &j.session, "call").await?[0].state,
        ToolJournalState::DispatchIntent
    );
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.recover_tool_journal(UID, &j.session, 126, 8)
            .await?
            .quarantined,
        1
    );
    assert!(
        db.validate_broker_claim(UID, &j, &p, &req, &g, 126)
            .await
            .is_err()
    );
    db.revoke_connector_account(UID, &global, &account, 127)
        .await?;
    assert_eq!(
        db.broker_grant_status(UID, "connector", 127).await?.state,
        BrokerGrantState::Unresolved
    );
    db.reconcile_broker_claim(UID, &g, &BrokerResolution::Failed, H, 128)
        .await?;
    assert_eq!(
        db.list_tool_audit(UID, &j.session, "call").await?[2].state,
        ToolJournalState::Failed
    );
    assert_eq!(
        db.broker_grant_status(UID, "connector", 128).await?.state,
        BrokerGrantState::Failed
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn bound_remote_stop_releases_both_holds_only_for_original_job_after_revocation() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(UID, &s, &r, 0, &[task("a", 30, vec![])], 107).await?;
    let node = db.record_node_epoch(UID, "node", 0, H, "review", 108, 300).await?;
    db.append_node_inventory(UID, &node, 0, &inventory(), 109).await?;
    let f = fence(&db, &s).await?;
    let k = db.reserve_agent_attempt(UID, &s, &r, "a", &f, &placement(&node, true),
        "attempt-a", "lease-a", 110, 140, 30).await?;
    let binding = remote_binding(&k, &f, "snapshot-a", "transfer-a", H, 110, 135)?;
    let alternate = remote_binding(&k, &f, "snapshot-b", "transfer-b", H, 110, 135)?;
    for b in [&binding, &alternate] {
        db.record_snapshot_lease(UID, &b.snapshot).await?;
        db.record_transfer_receipt(UID, &b.snapshot, &b.transfer, 111).await?;
    }
    db.record_remote_agent_started(UID, &s, &r, &k, &f, &binding, 112).await?;
    assert!(db.running_remote_agent_lease(UID, &s, &r, &k, &f, &alternate, 112).await.is_err());
    db.request_agent_cancel(UID, &s, &r, &k, 113).await?;
    db.revoke_node_epoch(UID, &node, 114).await?;
    db.close_session(UID, &s, 115).await?;
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.running_remote_agent_lease(UID, &s, &r, &k, &f, &binding, 140).await.is_err());
    assert!(db.reconcile_agent_stop(UID, &s, &r, &k, AgentStop::Cancelled, H, 141).await.is_err());
    assert!(db.reconcile_remote_agent_stop(UID, &s, &r, &k, &alternate, AgentStop::Cancelled, H, 141).await.is_err());
    assert!(db.reconcile_remote_agent_stop(UID, &s, &r, &k, &binding, AgentStop::Cancelled, [0; 32], 141).await.is_err());
    let leases = db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?;
    assert!(leases.records.iter().all(|l| l.released_ms.is_none()));
    assert_eq!(db.list_resource_reservations(UID, "node", None, 10).await?.records[0].released_ms, None);
    let locator = recovery_ref(&k, &binding);
    assert_eq!(db.inspect_remote_agent_recovery(UID, &s, &r, &locator, 141).await?,
        RemoteAgentRecoveryStatus::Held { bound: true });
    assert!(db.inspect_remote_agent_recovery(UID + 1, &s, &r, &locator, 141).await.is_err());
    assert!(db.inspect_remote_agent_recovery(UID, &s, &r, &recovery_ref(&k, &alternate), 141).await.is_err());
    let mut wrong = locator.clone();
    wrong.protocol_binding = [3; 32];
    assert!(db.inspect_remote_agent_recovery(UID, &s, &r, &wrong, 141).await.is_err());
    let settled = db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Cancelled, H, 142).await?;
    assert_eq!(settled, RemoteAgentRecoveryStatus::Stopped { bound: true, stop: AgentStop::Cancelled, evidence: H, recorded_ms: 142 });
    assert_eq!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Cancelled, H, 143).await?, settled);
    assert!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Cancelled, [4;32], 143).await.is_err());
    let leases = db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?;
    assert_eq!(leases.records[0].released_ms, Some(142));
    assert_eq!(leases.records[1].released_ms, None);
    assert_eq!(db.list_resource_reservations(UID, "node", None, 10).await?.records[0].released_ms, Some(142));
    assert!(db.reconcile_remote_agent_stop(UID, &s, &r, &k, &binding, AgentStop::Cancelled, H, 143).await.is_err());
    db.record_snapshot_release(UID, &alternate.snapshot, H, 143).await?;
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn recovery_of_reserved_remote_attempt_without_start_is_explicit_and_never_replayed() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let r = RunId::parse("run")?;
    budget(&mut db, &s, &r).await?;
    db.append_delegated_tasks(UID, &s, &r, 0, &[task("a", 30, vec![])], 107).await?;
    let node = db.record_node_epoch(UID, "node", 0, H, "review", 108, 300).await?;
    db.append_node_inventory(UID, &node, 0, &inventory(), 109).await?;
    let f = fence(&db, &s).await?;
    let k = db.reserve_agent_attempt(UID, &s, &r, "a", &f, &placement(&node, true),
        "attempt-a", "lease-a", 110, 140, 30).await?;
    let binding = remote_binding(&k, &f, "snapshot-a", "transfer-a", H, 110, 135)?;
    db.record_snapshot_lease(UID, &binding.snapshot).await?;
    db.record_transfer_receipt(UID, &binding.snapshot, &binding.transfer, 111).await?;
    let locator = recovery_ref(&k, &binding);
    assert_eq!(db.inspect_remote_agent_recovery(UID, &s, &r, &locator, 112).await?,
        RemoteAgentRecoveryStatus::Held { bound: false });
    assert!(db.running_remote_agent_lease(UID, &s, &r, &k, &f, &binding, 112).await.is_err());
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert_eq!(db.recover_delegation(UID, &s, &r, 141, 2).await?.unknown, 1);
    assert!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Failed, [0;32], 142).await.is_err());
    assert_eq!(db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?.records[0].released_ms, None);
    let status = db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Failed, H, 142).await?;
    assert!(matches!(&status, RemoteAgentRecoveryStatus::Stopped { bound: false, stop: AgentStop::Failed, recorded_ms: 142, .. }));
    let mut wrong = locator.clone();
    wrong.protocol_binding = [3;32];
    assert!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &wrong, AgentStop::Failed, H, 143).await.is_err());
    assert_eq!(db.reconcile_remote_agent_recovery_stop(UID, &s, &r, &locator, AgentStop::Failed, H, 143).await?, status);
    assert_eq!(db.list_resource_reservations(UID, "node", None, 10).await?.records[0].released_ms, Some(142));
    assert_eq!(db.list_snapshot_leases(UID, &binding.snapshot.workspace, None, 10).await?.records[0].released_ms, Some(142));
    db.close().await;
    Ok(())
}
