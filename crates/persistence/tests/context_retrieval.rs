use ai_domain::{ConversationId, OwnerId, SessionId, WorkspaceId};
use ai_persistence::*;
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
const H: [u8; 32] = [7; 32];
const W: [u8; 32] = [8; 32];
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance), Box<dyn Error>> {
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::{fs, os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    db.create_workspace(UID, &WorkspaceId::parse("w")?).await?;
    db.create_workspace(UID, &WorkspaceId::parse("other")?)
        .await?;
    db.create_conversation(UID, &ConversationId::parse("chat")?, 100)
        .await?;
    db.create_session(
        UID,
        &SessionId::parse("s")?,
        &ConversationId::parse("chat")?,
        101,
    )
    .await?;
    Ok((dir, db))
}
fn artifact(id: &str) -> ScheduleArtifact {
    ScheduleArtifact {
        id: id.into(),
        hash: H,
    }
}
async fn register(
    db: &mut Instance,
    scope: &PreferenceScope,
    namespace: CasNamespace,
    id: &str,
) -> TestResult {
    db.record_cas_reference(
        UID,
        scope,
        &CasObject {
            namespace,
            id: id.into(),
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
    Ok(())
}
fn item(
    id: &str,
    category: ContextCategory,
    critical: bool,
    sources: Vec<String>,
) -> ContextItemDraft {
    ContextItemDraft {
        id: id.into(),
        origin_ref: "origin".into(),
        category,
        content: artifact(id),
        bytes: 10,
        confidentiality: ContextConfidentiality::LocalOnly,
        critical,
        summary_sources: sources,
    }
}
fn member(id: &str, pinned: bool) -> ContextMember {
    ContextMember {
        id: id.into(),
        pinned,
        tokens: TokenObservation::Unknown,
    }
}
fn revision(members: Vec<ContextMember>, total: TokenObservation) -> ContextRevisionDraft {
    ContextRevisionDraft {
        snapshot_hash: H,
        model_hash: H,
        tokenizer_hash: H,
        template_tools_hash: H,
        window_tokens: 1000,
        output_reserve: 100,
        margin: 10,
        members,
        prompt_hash: H,
        total_tokens: total,
        evidence_ref: "evidence".into(),
    }
}
fn change(kind: ContextChangeKind, key: &str) -> ContextChange {
    ContextChange {
        kind,
        idempotency_key: key.into(),
        review_ref: "review".into(),
    }
}

#[tokio::test]
async fn compact_undo_exact_members_and_rollback() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let session = SessionId::parse("s")?;
    let scope = PreferenceScope::Session(session.clone());
    for id in ["policy", "old", "summary"] {
        register(&mut db, &scope, CasNamespace::Artifact, id).await?;
    }
    db.record_context_item(
        UID,
        &session,
        &item("policy", ContextCategory::Policy, true, vec![]),
        105,
    )
    .await?;
    db.record_context_item(
        UID,
        &session,
        &item("old", ContextCategory::History, false, vec![]),
        105,
    )
    .await?;
    db.record_context_item(
        UID,
        &session,
        &item(
            "summary",
            ContextCategory::Summary,
            false,
            vec!["old".into()],
        ),
        106,
    )
    .await?;
    let before = revision(
        vec![member("policy", true), member("old", false)],
        TokenObservation::Measured(300),
    );
    assert_eq!(
        db.append_context_revision(UID, &session, 0, &before, None, 110)
            .await?,
        1
    );
    let compact = change(ContextChangeKind::Compact, "compact");
    let unsafe_draft = revision(
        vec![member("summary", false)],
        TokenObservation::Measured(100),
    );
    assert!(
        db.append_context_revision(UID, &session, 1, &unsafe_draft, Some(&compact), 112)
            .await
            .is_err()
    );
    let estimated = revision(
        vec![member("policy", true), member("summary", false)],
        TokenObservation::Estimated(180),
    );
    assert!(
        db.append_context_revision(UID, &session, 1, &estimated, Some(&compact), 112)
            .await
            .is_err()
    );
    let after = revision(
        vec![member("policy", true), member("summary", false)],
        TokenObservation::Measured(180),
    );
    assert_eq!(
        db.append_context_revision(UID, &session, 1, &after, Some(&compact), 112)
            .await?,
        2
    );
    assert!(
        db.append_context_revision(UID, &session, 1, &after, Some(&compact), 113)
            .await
            .is_err()
    );
    let undo = change(ContextChangeKind::Undo, "undo");
    assert!(
        db.append_context_revision(UID, &session, 2, &after, Some(&undo), 114)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_context_revision(UID, &session, 2, &before, Some(&undo), 114)
            .await?,
        3
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let latest = db
        .read_context_revision(UID, &session, None)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(latest.change, Some(ContextChangeKind::Undo));
    assert_eq!(latest.members, before.members);
    assert_eq!(latest.available_tokens, 890);
    assert_eq!(
        db.read_context_revision(UID, &session, Some(2))
            .await?
            .ok_or(StoreError::Integrity)?
            .total_tokens,
        TokenObservation::Measured(180)
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn context_lineage_confidentiality_and_unknown_receipt() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let scope = PreferenceScope::Session(s.clone());
    for id in ["history", "summary"] {
        register(&mut db, &scope, CasNamespace::Artifact, id).await?;
    }
    db.record_context_item(
        UID,
        &s,
        &item("history", ContextCategory::History, false, vec![]),
        105,
    )
    .await?;
    let mut summary = item(
        "summary",
        ContextCategory::Summary,
        false,
        vec!["history".into()],
    );
    summary.confidentiality = ContextConfidentiality::ExportAuthorized;
    assert!(
        db.record_context_item(UID, &s, &summary, 106)
            .await
            .is_err()
    );
    summary.confidentiality = ContextConfidentiality::LocalOnly;
    db.record_context_item(UID, &s, &summary, 106).await?;
    let d = revision(vec![member("summary", false)], TokenObservation::Unknown);
    assert_eq!(
        db.append_context_revision(UID, &s, 0, &d, None, 110)
            .await?,
        1
    );
    assert!(db.read_context_revision(UID + 1, &s, None).await.is_err());
    assert_eq!(
        db.read_context_revision(UID, &s, None)
            .await?
            .ok_or(StoreError::Integrity)?
            .total_tokens,
        TokenObservation::Unknown
    );
    assert!(
        db.tombstone_cas_reference(
            UID,
            &scope,
            &CasObject {
                namespace: CasNamespace::Artifact,
                id: "history".into()
            },
            H,
            120
        )
        .await
        .is_err()
    );
    db.close().await;
    Ok(())
}
fn attachment(id: &str, media: AttachmentMedia) -> AttachmentDraft {
    AttachmentDraft {
        id: id.into(),
        content: artifact(id),
        bytes: 10,
        media,
    }
}
fn chunk(start: u64, end: u64, line: u64) -> RetrievalChunk {
    RetrievalChunk {
        start_byte: start,
        end_byte: end,
        start_line: line,
        end_line: line,
        hash: H,
    }
}
fn source(id: &str, attachment: &str, derivative: Option<&str>) -> RetrievalDraft {
    RetrievalDraft {
        source_id: id.into(),
        attachment_id: attachment.into(),
        derivative_id: derivative.map(str::to_owned),
        source_hash: H,
        workspace_revision_hash: W,
        bytes: 10,
        chunks: vec![chunk(0, 5, 1), chunk(5, 10, 2)],
    }
}
#[tokio::test]
async fn retrieval_seal_paging_replacement_and_revocation() -> TestResult {
    let (dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    register(&mut db, &scope, CasNamespace::Attachment, "text").await?;
    db.record_attachment(UID, &scope, &attachment("text", AttachmentMedia::Text), 105)
        .await?;
    let mut d = source("source", "text", None);
    let first = db.append_retrieval_source(UID, &scope, 0, &d, 110).await?;
    let page = db.list_retrieval_chunks(UID, &scope, &first, 0, 1).await?;
    assert_eq!(page.next, Some(1));
    assert_eq!(page.records[0].end_byte, 5);
    assert_eq!(
        db.list_retrieval_chunks(UID, &scope, &first, 1, 1)
            .await?
            .records[0]
            .start_byte,
        5
    );
    d.chunks[1].start_byte = 4;
    assert!(
        db.append_retrieval_source(UID, &scope, 1, &d, 111)
            .await
            .is_err()
    );
    d.chunks[1].start_byte = 5;
    d.workspace_revision_hash = [9; 32];
    let second = db.append_retrieval_source(UID, &scope, 1, &d, 112).await?;
    assert!(
        db.list_retrieval_chunks(UID, &scope, &first, 0, 10)
            .await
            .is_err()
    );
    assert!(
        db.list_retrieval_sources(UID, &scope, W, None, 10)
            .await?
            .records
            .is_empty()
    );
    assert_eq!(
        db.list_retrieval_sources(UID, &scope, [9; 32], None, 10)
            .await?
            .records,
        vec![second.clone()]
    );
    assert!(
        db.revoke_attachment(UID, &scope, "text", H, 111)
            .await
            .is_err()
    );
    db.revoke_attachment(UID, &scope, "text", H, 113).await?;
    assert!(
        db.list_retrieval_chunks(UID, &scope, &second, 0, 10)
            .await
            .is_err()
    );
    assert!(
        db.append_retrieval_source(UID, &scope, 2, &d, 114)
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.list_attachments(UID, &scope, None, 10).await?.records[0].revoked_ms,
        Some(113)
    );
    assert!(
        db.list_retrieval_sources(UID, &scope, [9; 32], None, 10)
            .await?
            .records
            .is_empty()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn pdf_requires_text_derivative_and_exact_scope() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let scope = PreferenceScope::Workspace(WorkspaceId::parse("w")?);
    let other = PreferenceScope::Workspace(WorkspaceId::parse("other")?);
    for id in ["pdf", "ocr"] {
        register(&mut db, &scope, CasNamespace::Attachment, id).await?;
    }
    assert!(
        db.record_attachment(UID, &other, &attachment("pdf", AttachmentMedia::Pdf), 105)
            .await
            .is_err()
    );
    db.record_attachment(UID, &scope, &attachment("pdf", AttachmentMedia::Pdf), 105)
        .await?;
    assert!(
        db.append_retrieval_source(UID, &scope, 0, &source("src", "pdf", None), 110)
            .await
            .is_err()
    );
    let derivative = AttachmentDerivative {
        id: "ocr".into(),
        content: artifact("ocr"),
        kind: DerivativeKind::Ocr,
        extractor_hash: H,
    };
    db.record_attachment_derivative(UID, &scope, "pdf", &derivative, 106)
        .await?;
    let head = db
        .append_retrieval_source(UID, &scope, 0, &source("src", "pdf", Some("ocr")), 110)
        .await?;
    assert!(
        db.list_retrieval_chunks(UID, &other, &head, 0, 10)
            .await
            .is_err()
    );
    assert!(
        db.list_retrieval_chunks(UID + 1, &scope, &head, 0, 10)
            .await
            .is_err()
    );
    assert!(
        db.tombstone_cas_reference(
            UID,
            &scope,
            &CasObject {
                namespace: CasNamespace::Attachment,
                id: "ocr".into()
            },
            H,
            120
        )
        .await
        .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn compact_requires_exact_contiguous_summary_and_unchanged_order() -> TestResult {
    let (_dir, mut db) = fixture().await?;
    let s = SessionId::parse("s")?;
    let scope = PreferenceScope::Session(s.clone());
    for id in ["policy", "a", "b", "user", "c", "summary", "wrong", "extra"] {
        register(&mut db, &scope, CasNamespace::Artifact, id).await?;
    }
    db.record_context_item(
        UID,
        &s,
        &item("policy", ContextCategory::Policy, true, vec![]),
        105,
    )
    .await?;
    for id in ["a", "b", "c", "extra"] {
        db.record_context_item(
            UID,
            &s,
            &item(id, ContextCategory::History, false, vec![]),
            105,
        )
        .await?;
    }
    db.record_context_item(
        UID,
        &s,
        &item("user", ContextCategory::User, false, vec![]),
        105,
    )
    .await?;
    db.record_context_item(
        UID,
        &s,
        &item(
            "summary",
            ContextCategory::Summary,
            false,
            vec!["a".into(), "b".into()],
        ),
        106,
    )
    .await?;
    db.record_context_item(
        UID,
        &s,
        &item(
            "wrong",
            ContextCategory::Summary,
            false,
            vec!["a".into(), "c".into()],
        ),
        106,
    )
    .await?;
    let before = revision(
        vec![
            member("policy", true),
            member("a", false),
            member("b", false),
            member("user", false),
            member("c", false),
        ],
        TokenObservation::Measured(300),
    );
    db.append_context_revision(UID, &s, 0, &before, None, 110)
        .await?;
    let compact = change(ContextChangeKind::Compact, "compact-shape");
    for members in [
        vec![
            member("policy", true),
            member("user", false),
            member("c", false),
        ],
        vec![
            member("policy", true),
            member("wrong", false),
            member("user", false),
        ],
        vec![
            member("user", false),
            member("summary", false),
            member("policy", true),
            member("c", false),
        ],
        vec![
            member("policy", true),
            member("summary", false),
            member("user", false),
            member("c", false),
            member("extra", false),
        ],
        vec![
            member("policy", true),
            member("summary", false),
            member("user", true),
            member("c", false),
        ],
        vec![
            member("policy", true),
            member("summary", false),
            member("user", false),
        ],
    ] {
        let d = revision(members, TokenObservation::Measured(100));
        assert!(
            db.append_context_revision(UID, &s, 1, &d, Some(&compact), 111)
                .await
                .is_err()
        );
    }
    let valid = revision(
        vec![
            member("policy", true),
            member("summary", false),
            member("user", false),
            member("c", false),
        ],
        TokenObservation::Measured(100),
    );
    assert_eq!(
        db.append_context_revision(UID, &s, 1, &valid, Some(&compact), 112)
            .await?,
        2
    );
    db.close().await;
    Ok(())
}
