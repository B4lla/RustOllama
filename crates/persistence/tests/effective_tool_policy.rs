#![cfg(feature = "tool-scope")]
use ai_domain::{
    ConversationId, CorrelationId, Origin, OwnerId, RunEvent, RunEventInput, RunId, RunState,
    SessionId, Version,
};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const HASH: [u8; 32] = [7; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let session = SessionId::parse("session")?;
    let chat = ConversationId::parse("chat")?;
    db.bind_local_owner(UID, &owner).await?;
    db.create_conversation(UID, &chat, 100).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.create_session(UID, &SessionId::parse("other")?, &chat, 101)
        .await?;
    db.append_session_start(
        UID,
        &session,
        &RunEvent::new(RunEventInput {
            owner,
            run: RunId::parse("run")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 102,
            timestamp_ms: 103,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    Ok((dir, db))
}
fn intent(id: &str) -> std::result::Result<ToolIntent, Box<dyn Error>> {
    Ok(ToolIntent {
        call_id: id.into(),
        run: RunId::parse("run")?,
        session: SessionId::parse("session")?,
        idempotency_key: format!("key-{id}"),
        tool_id: "tool".into(),
        action: ToolAction::Write,
        schema_hash: HASH,
        args_hash: HASH,
        target_hash: HASH,
        policy_hash: HASH,
        workspace_revision: None,
        account_epoch: None,
        created_ms: 110,
        deadline_ms: 200,
    })
}
fn decision(id: &str, decision: DeclaredDecision) -> ToolDecision {
    ToolDecision {
        approval_id: id.into(),
        actor_ref: "actor".into(),
        decision,
        issued_ms: 120,
        expires_ms: 150,
    }
}

fn rule(id: &str, decision: PolicyDecision, target: Option<[u8; 32]>) -> ToolPolicyRule {
    ToolPolicyRule {
        id: id.into(),
        action: ToolAction::Write,
        decision,
        target_hash: target,
    }
}
#[tokio::test]
async fn session_requires_explicit_rule_and_ancestor_can_veto() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let d = intent("a")?;
    let scope = PreferenceScope::Session(d.session.clone());
    db.record_effective_tool_policy(
        UID,
        &PreferenceScope::Global,
        0,
        &[rule("allow", PolicyDecision::Allow, None)],
        104,
    )
    .await?;
    assert_eq!(
        db.evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
            .await?
            .decision,
        PolicyDecision::Deny
    );
    db.record_effective_tool_policy(
        UID,
        &scope,
        0,
        &[rule("allow", PolicyDecision::Allow, Some(HASH))],
        105,
    )
    .await?;
    assert_eq!(
        db.evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
            .await?
            .decision,
        PolicyDecision::Ask
    );
    assert_eq!(
        db.evaluate_tool_policy(UID, &d.session, d.action, [8; 32], 110)
            .await?
            .decision,
        PolicyDecision::Deny
    );
    db.record_effective_tool_policy(
        UID,
        &PreferenceScope::Global,
        1,
        &[rule("deny", PolicyDecision::Deny, None)],
        106,
    )
    .await?;
    assert_eq!(
        db.evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
            .await?
            .decision,
        PolicyDecision::Deny
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn exact_review_expiry_and_policy_revision_fence() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let mut d = intent("a")?;
    let scope = PreferenceScope::Session(d.session.clone());
    db.record_effective_tool_policy(
        UID,
        &scope,
        0,
        &[rule("ask", PolicyDecision::Ask, None)],
        105,
    )
    .await?;
    d.policy_hash = db
        .evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
        .await?
        .hash;
    assert!(db.record_evaluated_tool_intent(UID, &d).await?);
    assert!(!db.record_evaluated_tool_intent(UID, &d).await?);
    assert_eq!(
        db.tool_review_readiness(UID, &d, 119).await?,
        ReviewReadiness::AwaitingDecision
    );
    let mut changed = d.clone();
    changed.args_hash = [8; 32];
    assert!(
        db.record_evaluated_tool_decision(
            UID,
            &changed,
            &decision("approval", DeclaredDecision::Approved)
        )
        .await
        .is_err()
    );
    db.record_evaluated_tool_decision(UID, &d, &decision("approval", DeclaredDecision::Approved))
        .await?;
    assert_eq!(
        db.tool_review_readiness(UID, &d, 121).await?,
        ReviewReadiness::DeclaredApproval
    );
    assert_eq!(
        db.tool_review_readiness(UID, &d, 150).await?,
        ReviewReadiness::Expired
    );
    assert!(
        db.list_tool_audit(UID, &d.session, &d.call_id)
            .await?
            .is_empty()
    );
    db.record_effective_tool_policy(
        UID,
        &scope,
        1,
        &[rule("ask", PolicyDecision::Ask, None)],
        125,
    )
    .await?;
    assert_eq!(
        db.tool_review_readiness(UID, &d, 126).await?,
        ReviewReadiness::Stale
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.tool_review_readiness(UID, &d, 126).await?,
        ReviewReadiness::Stale
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn legacy_hash_and_wrong_scope_fail_closed() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let d = intent("a")?;
    let scope = PreferenceScope::Session(d.session.clone());
    db.record_tool_policy(
        UID,
        &scope,
        0,
        HASH,
        &[rule("allow", PolicyDecision::Allow, None)],
        105,
    )
    .await?;
    assert!(
        db.evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
            .await
            .is_err()
    );
    assert!(
        db.evaluate_tool_policy(UID + 1, &d.session, d.action, d.target_hash, 110)
            .await
            .is_err()
    );
    db.record_effective_tool_policy(
        UID,
        &scope,
        1,
        &[rule("ask", PolicyDecision::Ask, None)],
        111,
    )
    .await?;
    assert!(
        db.evaluate_tool_policy(UID, &d.session, d.action, d.target_hash, 110)
            .await
            .is_err()
    );
    let mut external = d.clone();
    external.account_epoch = Some(1);
    assert!(
        db.record_evaluated_tool_intent(UID, &external)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn same_manifest_workspace_epoch_invalidates_approved_review() -> TestResult {
    use ai_domain::{ProjectId, WorkspaceId};
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    let owner = OwnerId::parse("alice")?;
    let w = WorkspaceId::parse("w")?;
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("session")?;
    db.bind_local_owner(UID, &owner).await?;
    db.create_workspace(UID, &w).await?;
    db.create_project(UID, &project, &w).await?;
    db.create_conversation(UID, &chat, 100).await?;
    db.bind_conversation_project(UID, &chat, &project).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.append_session_start(
        UID,
        &session,
        &RunEvent::new(RunEventInput {
            owner,
            run: RunId::parse("run")?,
            correlation: CorrelationId::parse("corr")?,
            version: Version::V1,
            sequence: 1,
            created_ms: 102,
            timestamp_ms: 103,
            origin: Origin::Local,
            state: RunState::Queued,
        })?,
    )
    .await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let s = PreferenceScope::Session(session.clone());
    let artifact = ScheduleArtifact {
        id: "manifest".into(),
        hash: HASH,
    };
    db.record_cas_reference(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Revision,
            id: artifact.id.clone(),
        },
        BlobMetadata {
            hash: HASH,
            bytes: 10,
            committed_ms: 104,
        },
        104,
        false,
    )
    .await?;
    let h1 = db
        .append_workspace_revision(UID, &w, None, "r1", false, &artifact, 105)
        .await?;
    db.record_effective_tool_policy(
        UID,
        &s,
        0,
        &[rule("allow", PolicyDecision::Allow, None)],
        106,
    )
    .await?;
    let mut d = intent("a")?;
    let p1 = db
        .evaluate_tool_policy(UID, &session, d.action, d.target_hash, 110)
        .await?;
    d.policy_hash = p1.hash;
    d.workspace_revision = p1.workspace_revision;
    assert_eq!(d.workspace_revision, Some(HASH));
    db.record_evaluated_tool_intent(UID, &d).await?;
    db.record_evaluated_tool_decision(UID, &d, &decision("approval", DeclaredDecision::Approved))
        .await?;
    assert_eq!(
        db.tool_review_readiness(UID, &d, 121).await?,
        ReviewReadiness::DeclaredApproval
    );
    let h2 = db
        .append_workspace_revision(UID, &w, Some(&h1), "r2", true, &artifact, 122)
        .await?;
    assert_eq!(h2.epoch, 2);
    let p2 = db
        .evaluate_tool_policy(UID, &session, d.action, d.target_hash, 123)
        .await?;
    assert_eq!(p2.workspace_revision, p1.workspace_revision);
    assert_ne!(p2.hash, p1.hash);
    assert_eq!(
        db.tool_review_readiness(UID, &d, 123).await?,
        ReviewReadiness::Stale
    );
    db.close().await;
    Ok(())
}
