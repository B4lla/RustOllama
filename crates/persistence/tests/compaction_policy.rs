use ai_domain::{ConversationId, OwnerId, SessionId};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance, SessionId), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    let chat = ConversationId::parse("chat")?;
    let s = SessionId::parse("s")?;
    db.create_conversation(UID, &chat, 100).await?;
    db.create_session(UID, &s, &chat, 101).await?;
    Ok((dir, db, s))
}
fn policy(mode: CompactionMode) -> CompactionPolicyDraft {
    CompactionPolicyDraft {
        binding: ContextRenderBinding {
            model_hash: H,
            tokenizer_hash: H,
            template_tools_hash: H,
        },
        account: None,
        mode,
        cooldown_ms: 10,
        min_reduction_percent: 15,
        max_attempts: 2,
    }
}
fn revision(ids: &[&str], count: TokenObservation) -> ContextRevisionDraft {
    ContextRevisionDraft {
        snapshot_hash: H,
        model_hash: H,
        tokenizer_hash: H,
        template_tools_hash: H,
        window_tokens: 1000,
        output_reserve: 100,
        margin: 10,
        members: ids
            .iter()
            .map(|id| ContextMember {
                id: (*id).into(),
                pinned: false,
                tokens: TokenObservation::Unknown,
            })
            .collect(),
        prompt_hash: H,
        total_tokens: count,
        evidence_ref: "evidence".into(),
    }
}
async fn add_item(
    db: &mut Instance,
    s: &SessionId,
    id: &str,
    category: ContextCategory,
    sources: Vec<String>,
) -> TestResult {
    let scope = PreferenceScope::Session(s.clone());
    db.record_cas_reference(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: id.into(),
        },
        BlobMetadata {
            hash: H,
            bytes: 10,
            committed_ms: 102,
        },
        102,
        false,
    )
    .await?;
    db.record_context_item(
        UID,
        s,
        &ContextItemDraft {
            id: id.into(),
            origin_ref: "origin".into(),
            category,
            content: ScheduleArtifact {
                id: id.into(),
                hash: H,
            },
            bytes: 10,
            confidentiality: ContextConfidentiality::LocalOnly,
            critical: false,
            summary_sources: sources,
        },
        103,
    )
    .await?;
    Ok(())
}
#[tokio::test]
async fn thresholds_binding_and_attempt_recovery_survive_reopen() -> TestResult {
    let (dir, mut db, s) = fixture().await?;
    assert_eq!(CompactionMode::Percent(75).threshold(890)?, Some(668));
    assert!(CompactionMode::Absolute(400000).threshold(890).is_err());
    let d = revision(&[], TokenObservation::Measured(700));
    db.append_context_revision(UID, &s, 0, &d, None, 104)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 1, 105, false, true)
            .await?
            .readiness,
        CompactionReadiness::NoPolicy
    );
    let p = policy(CompactionMode::Percent(75));
    db.record_compaction_policy(UID, &s, 0, &p, 105).await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 1, 106, false, false)
            .await?
            .readiness,
        CompactionReadiness::Busy
    );
    assert_eq!(
        db.reserve_compaction(UID, &s, 1, 1, "attempt", 106, 110, false, true)
            .await?
            .readiness,
        CompactionReadiness::Ready
    );
    assert_eq!(
        db.reserve_compaction(UID, &s, 1, 1, "other", 107, 111, false, true)
            .await?
            .readiness,
        CompactionReadiness::Pending
    );
    assert!(!db.recover_compaction(UID, &s, 109).await?);
    db.close().await;
    let mut db = Instance::open(dir.path()).await?;
    assert!(db.recover_compaction(UID, &s, 110).await?);
    assert_eq!(
        db.read_compaction_attempt(UID, &s, "attempt")
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CompactionAttemptState::Unknown
    );
    assert!(db.recover_compaction(UID, &s, 109).await.is_err());
    db.append_context_revision(UID, &s, 1, &d, None, 111)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 2, 111, false, true)
            .await?
            .readiness,
        CompactionReadiness::Pending
    );
    assert!(
        db.resolve_compaction(UID, &s, "attempt", Some(2), "review", 112)
            .await
            .is_err()
    );
    db.resolve_compaction(UID, &s, "attempt", None, "checked", 112)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 2, 113, false, true)
            .await?
            .readiness,
        CompactionReadiness::Cooldown
    );
    assert_eq!(
        db.reserve_compaction(UID, &s, 2, 1, "next", 122, 130, false, true)
            .await?
            .readiness,
        CompactionReadiness::Ready
    );
    db.resolve_compaction(UID, &s, "next", None, "checked", 123)
        .await?;
    db.append_context_revision(UID, &s, 2, &d, None, 124)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 3, 140, true, true)
            .await?
            .readiness,
        CompactionReadiness::Exhausted
    );
    db.record_compaction_policy(UID, &s, 1, &policy(CompactionMode::Manual), 140)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 3, 140, false, true)
            .await?
            .readiness,
        CompactionReadiness::ManualOnly
    );
    assert_eq!(
        db.assess_compaction(UID, &s, 3, 140, true, true)
            .await?
            .readiness,
        CompactionReadiness::Ready
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn configured_compact_requires_reservation_and_minimum_reduction() -> TestResult {
    let (_dir, mut db, s) = fixture().await?;
    add_item(&mut db, &s, "old", ContextCategory::History, vec![]).await?;
    add_item(
        &mut db,
        &s,
        "summary",
        ContextCategory::Summary,
        vec!["old".into()],
    )
    .await?;
    db.append_context_revision(
        UID,
        &s,
        0,
        &revision(&["old"], TokenObservation::Measured(800)),
        None,
        104,
    )
    .await?;
    db.record_compaction_policy(UID, &s, 0, &policy(CompactionMode::Manual), 105)
        .await?;
    let change = ContextChange {
        kind: ContextChangeKind::Compact,
        idempotency_key: "attempt".into(),
        review_ref: "review".into(),
    };
    let good = revision(&["summary"], TokenObservation::Measured(600));
    assert!(
        db.append_context_revision(UID, &s, 1, &good, Some(&change), 106)
            .await
            .is_err()
    );
    assert_eq!(
        db.reserve_compaction(UID, &s, 1, 1, "attempt", 107, 120, true, true)
            .await?
            .readiness,
        CompactionReadiness::Ready
    );
    let weak = revision(&["summary"], TokenObservation::Measured(700));
    assert!(
        db.append_context_revision(UID, &s, 1, &weak, Some(&change), 108)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_context_revision(UID, &s, 1, &good, Some(&change), 109)
            .await?,
        2
    );
    assert!(
        db.resolve_compaction(UID, &s, "attempt", None, "review", 110)
            .await
            .is_err()
    );
    assert!(
        db.resolve_compaction(UID, &s, "attempt", Some(2), "wrong", 110)
            .await
            .is_err()
    );
    assert!(db.recover_compaction(UID, &s, 120).await?);
    db.resolve_compaction(UID, &s, "attempt", Some(2), "review", 121)
        .await?;
    assert_eq!(
        db.read_compaction_attempt(UID, &s, "attempt")
            .await?
            .ok_or(StoreError::Integrity)?
            .state,
        CompactionAttemptState::Succeeded
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn provider_policy_is_configuration_only_and_stale_after_capability_change() -> TestResult {
    let (_dir, mut db, s) = fixture().await?;
    let account = db
        .record_provider_account(
            UID,
            &ProviderAccountDraft {
                id: "codex".into(),
                provider: ProviderKind::Codex,
                billing: BillingKind::Subscription,
                vault_ref: Some("vault".into()),
            },
            0,
            102,
        )
        .await?;
    let cap = CapabilityDraft {
        adapter_version: "fixture".into(),
        hash: H,
        expires_ms: Some(200),
    };
    db.append_provider_capability(UID, &account, 0, &cap, 103)
        .await?;
    db.bind_provider_session(UID, &s, &account, 1, "thread", 104)
        .await?;
    db.append_context_revision(
        UID,
        &s,
        0,
        &revision(&[], TokenObservation::Measured(800)),
        None,
        105,
    )
    .await?;
    assert!(
        db.record_compaction_policy(UID, &s, 0, &policy(CompactionMode::Manual), 106)
            .await
            .is_err()
    );
    let mut p = policy(CompactionMode::Native);
    p.account = Some((account.clone(), 1));
    db.record_compaction_policy(UID, &s, 0, &p, 106).await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 1, 107, true, true)
            .await?
            .readiness,
        CompactionReadiness::NativeOnly
    );
    p.mode = CompactionMode::Absolute(700);
    db.record_compaction_policy(UID, &s, 1, &p, 108).await?;
    assert_eq!(
        db.reserve_compaction(UID, &s, 1, 2, "external", 109, 120, true, true)
            .await?
            .readiness,
        CompactionReadiness::ExternalNotIntegrated
    );
    db.append_provider_capability(UID, &account, 1, &cap, 110)
        .await?;
    assert_eq!(
        db.assess_compaction(UID, &s, 1, 111, true, true)
            .await?
            .readiness,
        CompactionReadiness::Stale
    );
    db.close().await;
    Ok(())
}
