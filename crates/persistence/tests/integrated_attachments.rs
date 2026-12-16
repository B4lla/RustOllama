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
fn artifact(id: &str, data: &[u8]) -> ScheduleArtifact {
    ScheduleArtifact {
        id: id.into(),
        hash: blob(data).hash,
    }
}
fn limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    }
}
async fn fixture() -> std::result::Result<(tempfile::TempDir, Instance, WorkspaceId), Box<dyn Error>>
{
    let dir = tempfile::tempdir()?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
    }
    let mut db = Instance::initialize(dir.path()).await?;
    db.bind_local_owner(UID, &OwnerId::parse("alice")?).await?;
    let w = WorkspaceId::parse("w")?;
    db.create_workspace(UID, &w).await?;
    Ok((dir, db, w))
}
async fn revision(
    db: &mut Instance,
    w: &WorkspaceId,
) -> std::result::Result<WorkspaceSnapshot, Box<dyn Error>> {
    let data = b"workspace manifest";
    let b = blob(data);
    let scope = PreferenceScope::Workspace(w.clone());
    db.import_cas_bytes(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Revision,
            id: "rev".into(),
        },
        b,
        100,
        false,
        limits(),
        &data[..],
        |_| true,
    )
    .await?;
    db.append_workspace_revision(UID, w, None, "r1", false, &artifact("rev", data), 101)
        .await?;
    Ok(db
        .current_workspace_snapshot(UID, &scope)
        .await?
        .ok_or(StoreError::Integrity)?)
}
fn attachment(data: &[u8], media: AttachmentMedia) -> AttachmentDraft {
    AttachmentDraft {
        id: "a".into(),
        content: artifact("a-content", data),
        bytes: data.len() as u64,
        media,
    }
}
#[tokio::test]
async fn text_ranges_and_revocation() -> TestResult {
    let (dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snapshot = revision(&mut db, &w).await?;
    let bad = [0xff, 0xfe];
    assert!(
        db.import_attachment(
            UID,
            &scope,
            &attachment(&bad, AttachmentMedia::Text),
            102,
            limits(),
            &bad[..],
            |_| true
        )
        .await
        .is_err()
    );
    let data = "uno\r\ndos ñ\nfin".as_bytes();
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), data, |_| true)
        .await?;
    db.import_attachment(UID, &scope, &d, 102, limits(), data, |_| true)
        .await?;
    assert!(
        db.index_attachment_text(UID, &scope, "src", "a", None, 0, &snapshot, 100, 3, 103)
            .await
            .is_err()
    );
    let head = db
        .index_attachment_text(UID, &scope, "src", "a", None, 0, &snapshot, 100, 8, 103)
        .await?;
    assert_eq!(
        db.read_indexed_text_chunk(UID, &scope, &head, 1, 100)
            .await?,
        "uno\r\n"
    );
    assert_eq!(
        db.read_indexed_text_chunk(UID, &scope, &head, 2, 100)
            .await?,
        "dos ñ\n"
    );
    let other = b"changed";
    db.import_cas_bytes(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Revision,
            id: "rev2".into(),
        },
        blob(other),
        104,
        false,
        limits(),
        &other[..],
        |_| true,
    )
    .await?;
    let old = db
        .workspace_revision_head(UID, &w)
        .await?
        .ok_or(StoreError::Integrity)?;
    db.append_workspace_revision(
        UID,
        &w,
        Some(&old),
        "r2",
        false,
        &artifact("rev2", other),
        105,
    )
    .await?;
    assert!(
        db.read_indexed_text_chunk(UID, &scope, &head, 1, 100)
            .await
            .is_err()
    );
    db.revoke_attachment(UID, &scope, "a", d.content.hash, 106)
        .await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(
        db.read_attachment_content(UID, &scope, "a", None, d.content.hash, 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn derivative_utf8_and_pdf_not_directly_indexed() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snapshot = revision(&mut db, &w).await?;
    let pdf = b"%PDF-declared opaque";
    let d = attachment(pdf, AttachmentMedia::Pdf);
    db.import_attachment(UID, &scope, &d, 102, limits(), &pdf[..], |_| true)
        .await?;
    assert!(
        db.index_attachment_text(UID, &scope, "src", "a", None, 0, &snapshot, 100, 100, 103)
            .await
            .is_err()
    );
    let text = b"extracted text\n";
    let derivative = AttachmentDerivative {
        id: "ocr".into(),
        content: artifact("ocr-content", text),
        kind: DerivativeKind::Ocr,
        extractor_hash: [7; 32],
    };
    db.import_attachment_derivative(
        UID,
        &scope,
        "a",
        &derivative,
        text.len() as u64,
        103,
        limits(),
        &text[..],
        |_| true,
    )
    .await?;
    let head = db
        .index_attachment_text(
            UID,
            &scope,
            "src",
            "a",
            Some("ocr"),
            0,
            &snapshot,
            100,
            100,
            104,
        )
        .await?;
    assert_eq!(
        db.read_indexed_text_chunk(UID, &scope, &head, 1, 100)
            .await?,
        "extracted text\n"
    );
    db.revoke_attachment(UID, &scope, "a", d.content.hash, 105)
        .await?;
    assert!(
        db.read_attachment_content(UID, &scope, "a", Some("ocr"), derivative.content.hash, 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn same_hash_revision_and_epoch_invalidate_index() -> TestResult {
    let (dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let s1 = revision(&mut db, &w).await?;
    let data = b"one\ntwo\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let h1 = db
        .index_attachment_text(UID, &scope, "src", "a", None, 0, &s1, 100, 4, 103)
        .await?;
    assert_eq!(
        db.list_bound_retrieval_sources(UID, &scope, &s1, None, 10)
            .await?
            .records,
        vec![h1.clone()]
    );
    db.append_workspace_revision(
        UID,
        &w,
        Some(&s1.head),
        "r2",
        false,
        &ScheduleArtifact {
            id: "rev".into(),
            hash: s1.manifest_hash,
        },
        104,
    )
    .await?;
    let s2 = db
        .current_workspace_snapshot(UID, &scope)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(s1.manifest_hash, s2.manifest_hash);
    assert_ne!(s1, s2);
    assert!(
        db.read_indexed_text_chunk(UID, &scope, &h1, 1, 100)
            .await
            .is_err()
    );
    assert!(
        db.list_bound_retrieval_sources(UID, &scope, &s1, None, 10)
            .await
            .is_err()
    );
    assert!(
        db.list_bound_retrieval_sources(UID, &scope, &s2, None, 10)
            .await?
            .records
            .is_empty()
    );
    assert!(
        db.index_attachment_text(UID, &scope, "src", "a", None, 1, &s1, 100, 4, 105)
            .await
            .is_err()
    );
    let h2 = db
        .index_attachment_text(UID, &scope, "src", "a", None, 1, &s2, 100, 4, 105)
        .await?;
    assert_eq!(
        db.read_indexed_text_chunk(UID, &scope, &h2, 1, 100).await?,
        "one\n"
    );
    db.append_workspace_revision(
        UID,
        &w,
        Some(&s2.head),
        "r3",
        true,
        &ScheduleArtifact {
            id: "rev".into(),
            hash: s2.manifest_hash,
        },
        106,
    )
    .await?;
    let s3 = db
        .current_workspace_snapshot(UID, &scope)
        .await?
        .ok_or(StoreError::Integrity)?;
    assert_eq!(s3.head.epoch, 2);
    let h3 = db
        .index_attachment_text(UID, &scope, "src", "a", None, 2, &s3, 100, 4, 107)
        .await?;
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert!(
        db.read_indexed_text_chunk(UID, &scope, &h2, 1, 100)
            .await
            .is_err()
    );
    assert_eq!(
        db.read_indexed_text_chunk(UID, &scope, &h3, 2, 100).await?,
        "two\n"
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn metadata_only_index_and_raw_attachment_read_are_not_payload_access() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snap = revision(&mut db, &w).await?;
    let data = b"one\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let object = CasObject {
        namespace: CasNamespace::Attachment,
        id: d.content.id.clone(),
    };
    assert!(
        db.read_cas_bytes(UID, &scope, &object, d.content.hash, 100)
            .await
            .is_err()
    );
    assert_eq!(
        db.read_attachment_content(UID, &scope, "a", None, d.content.hash, 100)
            .await?,
        data
    );
    let draft = RetrievalDraft {
        source_id: "legacy".into(),
        attachment_id: "a".into(),
        derivative_id: None,
        source_hash: d.content.hash,
        workspace_revision_hash: snap.manifest_hash,
        bytes: 4,
        chunks: vec![RetrievalChunk {
            start_byte: 0,
            end_byte: 4,
            start_line: 1,
            end_line: 1,
            hash: d.content.hash,
        }],
    };
    let legacy = db
        .append_retrieval_source(UID, &scope, 0, &draft, 103)
        .await?;
    assert!(
        db.read_indexed_text_chunk(UID, &scope, &legacy, 1, 100)
            .await
            .is_err()
    );
    assert!(
        db.list_bound_retrieval_sources(UID, &scope, &snap, None, 10)
            .await?
            .records
            .is_empty()
    );
    let h = db
        .index_attachment_text(UID, &scope, "legacy", "a", None, 1, &snap, 100, 4, 104)
        .await?;
    db.revoke_attachment(UID, &scope, "a", d.content.hash, 105)
        .await?;
    assert!(
        db.read_indexed_text_chunk(UID, &scope, &h, 1, 100)
            .await
            .is_err()
    );
    assert!(
        db.read_attachment_content(UID, &scope, "a", None, d.content.hash, 100)
            .await
            .is_err()
    );
    assert!(
        db.read_cas_bytes(UID, &scope, &object, d.content.hash, 100)
            .await
            .is_err()
    );
    assert!(
        db.list_bound_retrieval_sources(UID, &scope, &snap, None, 10)
            .await?
            .records
            .is_empty()
    );
    db.close().await;
    Ok(())
}

async fn context_session(
    db: &mut Instance,
    w: &WorkspaceId,
) -> std::result::Result<ai_domain::SessionId, Box<dyn Error>> {
    use ai_domain::{ConversationId, ProjectId, SessionId};
    let project = ProjectId::parse("project")?;
    let chat = ConversationId::parse("chat")?;
    let session = SessionId::parse("session")?;
    db.create_project(UID, &project, w).await?;
    db.create_conversation(UID, &chat, 100).await?;
    db.bind_conversation_project(UID, &chat, &project).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.create_session(UID, &SessionId::parse("other")?, &chat, 101)
        .await?;
    Ok(session)
}
fn context_revision(ids: &[&str]) -> ContextRevisionDraft {
    ContextRevisionDraft {
        snapshot_hash: [1; 32],
        model_hash: [2; 32],
        tokenizer_hash: [3; 32],
        template_tools_hash: [4; 32],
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
        prompt_hash: [5; 32],
        total_tokens: TokenObservation::Unknown,
        evidence_ref: "evidence".into(),
    }
}
fn context_chunk(head: &RetrievalHead, item: &str, artifact: &str) -> ContextAttachmentDraft {
    ContextAttachmentDraft {
        item_id: item.into(),
        artifact_id: artifact.into(),
        source: head.clone(),
        ordinal: 1,
        critical: false,
    }
}
#[tokio::test]
async fn context_attachment_revocation_preserves_history_but_blocks_payload() -> TestResult {
    let (dir, mut db, w) = fixture().await?;
    let session = context_session(&mut db, &w).await?;
    let snap = revision(&mut db, &w).await?;
    let scope = PreferenceScope::Session(session.clone());
    let data = b"one\ntwo\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let head = db
        .index_attachment_text(UID, &scope, "source", "a", None, 0, &snap, 100, 4, 103)
        .await?;
    let draft = context_chunk(&head, "item", "item-content");
    assert!(
        db.record_context_attachment(
            UID,
            &ai_domain::SessionId::parse("other")?,
            &draft,
            104,
            limits(),
            100
        )
        .await
        .is_err()
    );
    db.record_context_attachment(UID, &session, &draft, 104, limits(), 100)
        .await?;
    assert!(
        db.record_context_attachment(UID, &session, &draft, 104, limits(), 100)
            .await
            .is_err()
    );
    let mut reused = draft.clone();
    reused.item_id = "another".into();
    assert!(
        db.record_context_attachment(UID, &session, &reused, 104, limits(), 100)
            .await
            .is_err()
    );
    let artifact = CasObject {
        namespace: CasNamespace::Artifact,
        id: draft.artifact_id.clone(),
    };
    assert!(
        db.read_cas_bytes(UID, &scope, &artifact, blob(b"one\n").hash, 100)
            .await
            .is_err()
    );
    assert!(
        db.read_context_attachment(UID, &session, 1, "item", 100, 100)
            .await
            .is_err()
    );
    let rev = context_revision(&["item"]);
    assert_eq!(
        db.append_context_revision(UID, &session, 0, &rev, None, 105)
            .await?,
        1
    );
    assert_eq!(
        db.context_attachment_status(UID, &session, 1).await?,
        vec![ContextAttachmentStatus {
            item_id: "item".into(),
            current: true
        }]
    );
    assert_eq!(
        db.read_context_attachment(UID, &session, 1, "item", 100, 4)
            .await?,
        "one\n"
    );
    assert!(
        db.read_context_attachment(UID, &session, 1, "item", 100, 3)
            .await
            .is_err()
    );
    assert!(
        db.read_context_attachment(UID + 1, &session, 1, "item", 100, 100)
            .await
            .is_err()
    );
    db.revoke_attachment(UID, &scope, "a", d.content.hash, 106)
        .await?;
    assert!(
        db.read_context_attachment(UID, &session, 1, "item", 100, 100)
            .await
            .is_err()
    );
    assert_eq!(
        db.context_attachment_status(UID, &session, 1).await?,
        vec![ContextAttachmentStatus {
            item_id: "item".into(),
            current: false
        }]
    );
    assert!(
        db.append_context_revision(UID, &session, 1, &rev, None, 107)
            .await
            .is_err()
    );
    assert_eq!(
        db.append_context_revision(UID, &session, 1, &context_revision(&[]), None, 107)
            .await?,
        2
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    assert_eq!(
        db.read_context_revision(UID, &session, Some(1))
            .await?
            .ok_or(StoreError::Integrity)?
            .members
            .len(),
        1
    );
    assert!(!db.context_attachment_status(UID, &session, 1).await?[0].current);
    assert!(
        db.read_cas_bytes(UID, &scope, &artifact, blob(b"one\n").hash, 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn context_source_replacement_and_workspace_epoch_require_new_item() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let session = context_session(&mut db, &w).await?;
    let snap = revision(&mut db, &w).await?;
    let scope = PreferenceScope::Session(session.clone());
    let data = b"one\ntwo\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let h1 = db
        .index_attachment_text(UID, &scope, "source", "a", None, 0, &snap, 100, 4, 103)
        .await?;
    db.record_context_attachment(
        UID,
        &session,
        &context_chunk(&h1, "old", "old-content"),
        104,
        limits(),
        100,
    )
    .await?;
    assert_eq!(
        db.append_context_revision(UID, &session, 0, &context_revision(&["old"]), None, 105)
            .await?,
        1
    );
    let h2 = db
        .index_attachment_text(UID, &scope, "source", "a", None, 1, &snap, 100, 4, 106)
        .await?;
    assert!(
        db.read_context_attachment(UID, &session, 1, "old", 100, 100)
            .await
            .is_err()
    );
    assert!(
        db.record_context_attachment(
            UID,
            &session,
            &context_chunk(&h1, "invalid", "invalid-content"),
            107,
            limits(),
            100
        )
        .await
        .is_err()
    );
    db.record_context_attachment(
        UID,
        &session,
        &context_chunk(&h2, "new", "new-content"),
        107,
        limits(),
        100,
    )
    .await?;
    assert_eq!(
        db.append_context_revision(UID, &session, 1, &context_revision(&["new"]), None, 108)
            .await?,
        2
    );
    assert_eq!(
        db.read_context_attachment(UID, &session, 2, "new", 100, 100)
            .await?,
        "one\n"
    );
    db.append_workspace_revision(
        UID,
        &w,
        Some(&snap.head),
        "r2",
        true,
        &ScheduleArtifact {
            id: "rev".into(),
            hash: snap.manifest_hash,
        },
        109,
    )
    .await?;
    assert!(
        db.read_context_attachment(UID, &session, 2, "new", 100, 100)
            .await
            .is_err()
    );
    assert!(!db.context_attachment_status(UID, &session, 2).await?[0].current);
    assert!(
        db.append_context_revision(UID, &session, 2, &context_revision(&["new"]), None, 110)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn context_attachment_raw_writer_and_corrupt_artifact_fail_closed() -> TestResult {
    let (dir, mut db, w) = fixture().await?;
    let session = context_session(&mut db, &w).await?;
    let snap = revision(&mut db, &w).await?;
    let scope = PreferenceScope::Session(session.clone());
    let data = b"one\ntwo\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let head = db
        .index_attachment_text(UID, &scope, "source", "a", None, 0, &snap, 100, 4, 103)
        .await?;
    let draft = context_chunk(&head, "item", "item-content");
    db.record_context_attachment(UID, &session, &draft, 104, limits(), 100)
        .await?;
    let fake = ContextItemDraft {
        id: "fake".into(),
        origin_ref: "source".into(),
        category: ContextCategory::Attachment,
        content: artifact("item-content", b"one\n"),
        bytes: 4,
        confidentiality: ContextConfidentiality::ExportAuthorized,
        critical: false,
        summary_sources: vec![],
    };
    assert!(
        db.record_context_item(UID, &session, &fake, 104)
            .await
            .is_err()
    );
    let mut alias = fake.clone();
    alias.category = ContextCategory::History;
    assert!(
        db.record_context_item(UID, &session, &alias, 104)
            .await
            .is_err()
    );
    db.append_context_revision(UID, &session, 0, &context_revision(&["item"]), None, 105)
        .await?;
    let name = blob(b"one\n")
        .hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    fs::write(dir.path().join("cas-v1/blobs").join(name), b"bad\n")?;
    assert!(
        db.read_context_attachment(UID, &session, 1, "item", 100, 100)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn mixed_context_payload_requires_current_workspace_and_attachment_budget() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let s = context_session(&mut db, &w).await?;
    let snap = revision(&mut db, &w).await?;
    let scope = PreferenceScope::Session(s.clone());
    let data = b"one\ntwo\n";
    let d = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &d, 102, limits(), &data[..], |_| true)
        .await?;
    let head = db
        .index_attachment_text(UID, &scope, "source", "a", None, 0, &snap, 100, 4, 103)
        .await?;
    db.record_context_attachment(
        UID,
        &s,
        &context_chunk(&head, "item", "item-content"),
        104,
        limits(),
        100,
    )
    .await?;
    let policy = ContextItemDraft {
        id: "policy".into(),
        origin_ref: "origin".into(),
        category: ContextCategory::Policy,
        content: artifact("policy-text", b"keep"),
        bytes: 4,
        confidentiality: ContextConfidentiality::LocalOnly,
        critical: true,
        summary_sources: vec![],
    };
    db.import_context_text(UID, &s, &policy, "keep", 105, limits())
        .await?;
    let rev = context_revision(&["policy", "item"]);
    db.append_context_revision(UID, &s, 0, &rev, None, 106)
        .await?;
    let budget = ContextPayloadLimits {
        max_item_bytes: 4,
        max_total_bytes: 8,
        max_attachment_source_bytes: 8,
    };
    assert!(
        db.read_context_payload(UID, &s, 1, rev.snapshot_hash, None, budget)
            .await
            .is_err()
    );
    let too_small = ContextPayloadLimits {
        max_attachment_source_bytes: 7,
        ..budget
    };
    assert!(
        db.read_context_payload(UID, &s, 1, rev.snapshot_hash, Some(&snap), too_small)
            .await
            .is_err()
    );
    let p = db
        .read_context_payload(UID, &s, 1, rev.snapshot_hash, Some(&snap), budget)
        .await?;
    assert_eq!(p.items()[0].text(), "keep");
    assert_eq!(p.items()[1].text(), "one\n");
    drop(p);
    db.revoke_attachment(UID, &scope, "a", d.content.hash, 107)
        .await?;
    assert!(
        db.read_context_payload(UID, &s, 1, rev.snapshot_hash, Some(&snap), budget)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

fn search_limits() -> RetrievalSearchLimits {
    RetrievalSearchLimits {
        scan_bytes: 1000,
        scan_chunks: 32,
        result_bytes: 100,
        result_chunks: 8,
    }
}
async fn search_source(
    db: &mut Instance,
    scope: &PreferenceScope,
    snapshot: &WorkspaceSnapshot,
    id: &str,
    text: &[u8],
    now: u64,
) -> std::result::Result<RetrievalHead, Box<dyn Error>> {
    let draft = AttachmentDraft {
        id: id.into(),
        content: artifact(&format!("blob-{id}"), text),
        bytes: text.len() as u64,
        media: AttachmentMedia::Text,
    };
    db.import_attachment(UID, scope, &draft, now, limits(), text, |_| true)
        .await?;
    Ok(db
        .index_attachment_text(UID, scope, id, id, None, 0, snapshot, 1000, 32, now + 1)
        .await?)
}
#[tokio::test]
async fn ranked_retrieval_exact_allowlist_bm25_and_budgets() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snap = revision(&mut db, &w).await?;
    let a = search_source(&mut db, &scope, &snap, "a", b"rust rust rust\n", 102).await?;
    let b = search_source(&mut db, &scope, &snap, "b", b"rust python other\n", 104).await?;
    let c = search_source(
        &mut db,
        &scope,
        &snap,
        "c",
        b"rust rust rust rust rust\n",
        106,
    )
    .await?;
    let allowed = vec![b.clone(), a.clone()];
    let s = db
        .search_ranked_text(UID, &scope, &snap, &allowed, "RUST rust", search_limits())
        .await?;
    assert_eq!(s.scanned_chunks(), 2);
    assert_eq!(s.hits().len(), 2);
    assert_eq!(s.hits()[0].source, a);
    assert!(s.hits()[0].score > s.hits()[1].score);
    assert!(s.hits().iter().all(|h| h.source != c));
    let fragments = db
        .materialize_ranked_text(UID, &scope, &allowed, &s)
        .await?;
    assert_eq!(fragments[0].text(), "rust rust rust\n");
    assert!(
        db.materialize_ranked_text(UID, &scope, &[a.clone()], &s)
            .await
            .is_err()
    );
    let limited = RetrievalSearchLimits {
        result_chunks: 1,
        ..search_limits()
    };
    let selected = db
        .search_ranked_text(UID, &scope, &snap, &allowed, "rust", limited)
        .await?;
    assert_eq!(selected.hits().len(), 1);
    assert_eq!(selected.omitted_matches(), 1);
    let limited = RetrievalSearchLimits {
        result_bytes: 1,
        ..search_limits()
    };
    let selected = db
        .search_ranked_text(UID, &scope, &snap, &allowed, "rust", limited)
        .await?;
    assert!(selected.hits().is_empty());
    assert_eq!(selected.omitted_matches(), 2);
    let limited = RetrievalSearchLimits {
        scan_chunks: 1,
        result_chunks: 1,
        ..search_limits()
    };
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &allowed, "rust", limited)
            .await
            .is_err()
    );
    let limited = RetrievalSearchLimits {
        scan_bytes: 20,
        result_bytes: 20,
        ..search_limits()
    };
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &allowed, "rust", limited)
            .await
            .is_err()
    );
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &[a.clone(), a], "rust", search_limits())
            .await
            .is_err()
    );
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &allowed, " ", search_limits())
            .await
            .is_err()
    );
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &[], "rust", search_limits())
            .await?
            .hits()
            .is_empty()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn ranked_retrieval_revocation_replacement_and_workspace_identity() -> TestResult {
    let (_dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snap = revision(&mut db, &w).await?;
    let a = search_source(&mut db, &scope, &snap, "a", b"alpha rust\n", 102).await?;
    let b = search_source(&mut db, &scope, &snap, "b", b"beta only\n", 104).await?;
    let allowed = vec![a.clone(), b.clone()];
    let s = db
        .search_ranked_text(UID, &scope, &snap, &allowed, "rust", search_limits())
        .await?;
    assert_eq!(s.hits().len(), 1);
    db.revoke_attachment(UID, &scope, "b", b.source_hash, 106)
        .await?;
    assert!(
        db.materialize_ranked_text(UID, &scope, &allowed, &s)
            .await
            .is_err()
    );
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &allowed, "rust", search_limits())
            .await
            .is_err()
    );
    let s = db
        .search_ranked_text(UID, &scope, &snap, &[a.clone()], "rust", search_limits())
        .await?;
    let a2 = db
        .index_attachment_text(UID, &scope, "a", "a", None, 1, &snap, 1000, 32, 107)
        .await?;
    assert!(
        db.materialize_ranked_text(UID, &scope, &[a], &s)
            .await
            .is_err()
    );
    let s = db
        .search_ranked_text(UID, &scope, &snap, &[a2.clone()], "rust", search_limits())
        .await?;
    db.append_workspace_revision(
        UID,
        &w,
        Some(&snap.head),
        "r2",
        true,
        &ScheduleArtifact {
            id: "rev".into(),
            hash: snap.manifest_hash,
        },
        108,
    )
    .await?;
    assert!(
        db.materialize_ranked_text(UID, &scope, &[a2], &s)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn ranked_retrieval_refuses_corrupt_source_and_preserves_utf8_lines() -> TestResult {
    let (dir, mut db, w) = fixture().await?;
    let scope = PreferenceScope::Workspace(w.clone());
    let snap = revision(&mut db, &w).await?;
    let a = search_source(
        &mut db,
        &scope,
        &snap,
        "a",
        "Árbol\r\nRUST árbol\n".as_bytes(),
        102,
    )
    .await?;
    let s = db
        .search_ranked_text(UID, &scope, &snap, &[a.clone()], "ÁRBOL", search_limits())
        .await?;
    let f = db
        .materialize_ranked_text(UID, &scope, &[a.clone()], &s)
        .await?;
    assert_eq!(f[0].text(), "Árbol\r\nRUST árbol\n");
    let name = a
        .source_hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    fs::write(
        dir.path().join("cas-v1/blobs").join(name),
        vec![b'x'; a.bytes as usize],
    )?;
    assert!(
        db.materialize_ranked_text(UID, &scope, &[a.clone()], &s)
            .await
            .is_err()
    );
    assert!(
        db.search_ranked_text(UID, &scope, &snap, &[a], "árbol", search_limits())
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}

#[tokio::test]
async fn saved_attachment_references_are_exact_and_keep_revocation() -> TestResult {
    use ai_domain::ProjectId;
    let (dir, mut db, workspace) = fixture().await?;
    let p = ProjectId::parse("project")?;
    let sibling = ProjectId::parse("sibling")?;
    db.create_project(UID, &p, &workspace).await?;
    db.create_project(UID, &sibling, &workspace).await?;
    let scope = PreferenceScope::Project(p.clone());
    let data = b"file data";
    let first = attachment(data, AttachmentMedia::Text);
    db.import_attachment(UID, &scope, &first, 102, limits(), &data[..], |_| true)
        .await?;
    let mut second = first.clone();
    second.id = "b".into();
    second.content.id = "b-content".into();
    db.import_attachment(UID, &scope, &second, 103, limits(), &data[..], |_| true)
        .await?;
    db.revoke_attachment(UID, &scope, &second.id, second.content.hash, 104)
        .await?;
    db.close().await;

    let mut db = Instance::open(dir.path()).await?;
    assert!(
        db.list_saved_attachment_references(UID, &PreferenceScope::Project(sibling), None, 1)
            .await?
            .records
            .is_empty()
    );
    assert!(
        db.list_saved_attachment_references(UID + 1, &scope, None, 1)
            .await
            .is_err()
    );
    let first_page = db
        .list_saved_attachment_references(UID, &scope, None, 1)
        .await?;
    assert_eq!(first_page.records[0].content, first.content);
    assert_eq!(first_page.records[0].revoked_ms, None);
    let next = db
        .list_saved_attachment_references(UID, &scope, first_page.next.as_deref(), 1)
        .await?;
    assert_eq!(next.records[0].content, second.content);
    assert_eq!(next.records[0].revoked_ms, Some(104));
    assert!(next.next.is_none());
    assert!(
        db.read_attachment_content(UID, &scope, &second.id, None, second.content.hash, 100)
            .await
            .is_err()
    );
    db.retire_project(UID, &p).await?;
    assert!(
        db.list_saved_attachment_references(UID, &scope, None, 1)
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
