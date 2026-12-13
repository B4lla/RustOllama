use ai_domain::{ConversationId, OwnerId, SessionId};
use ai_persistence::*;
use sha2::{Digest, Sha256};
use std::error::Error;
type TestResult = std::result::Result<(), Box<dyn Error>>;
const UID: u32 = 42;
fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}
fn limits() -> CasPhysicalLimits {
    CasPhysicalLimits {
        max_blob_bytes: 65536,
        max_committed_bytes: 262144,
        max_entries: 32,
    }
}
fn payload_limits() -> ContextPayloadLimits {
    ContextPayloadLimits {
        max_item_bytes: 100,
        max_total_bytes: 200,
        max_attachment_source_bytes: 0,
    }
}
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
    let session = SessionId::parse("s")?;
    db.create_conversation(UID, &chat, 100).await?;
    db.create_session(UID, &session, &chat, 101).await?;
    db.create_session(UID, &SessionId::parse("other")?, &chat, 101)
        .await?;
    Ok((dir, db, session))
}
fn item(id: &str, category: ContextCategory, text: &[u8]) -> ContextItemDraft {
    ContextItemDraft {
        id: id.into(),
        origin_ref: "origin".into(),
        category,
        content: ScheduleArtifact {
            id: format!("blob-{id}"),
            hash: hash(text),
        },
        bytes: text.len() as u64,
        confidentiality: ContextConfidentiality::LocalOnly,
        critical: false,
        summary_sources: vec![],
    }
}
fn revision(ids: &[&str], prompt: &[u8], count: TokenObservation) -> ContextRevisionDraft {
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
        prompt_hash: hash(prompt),
        total_tokens: count,
        evidence_ref: "evidence".into(),
    }
}
#[tokio::test]
async fn ordered_payload_and_exact_receipt_without_tokenizer_claim() -> TestResult {
    let (dir, mut db, s) = fixture().await?;
    let policy = item("policy", ContextCategory::Policy, b"keep requirements");
    let user = item("user", ContextCategory::User, "pregunta ñ".as_bytes());
    db.import_context_text(UID, &s, &user, "pregunta ñ", 102, limits())
        .await?;
    db.import_context_text(UID, &s, &policy, "keep requirements", 103, limits())
        .await?;
    let mut d = revision(
        &["policy", "user"],
        b"fixture render",
        TokenObservation::Measured(20),
    );
    d.members[0].pinned = true;
    db.append_context_revision(UID, &s, 0, &d, None, 104)
        .await?;
    let p = db
        .read_context_payload(UID, &s, 1, d.snapshot_hash, None, payload_limits())
        .await?;
    assert_eq!(p.revision(), 1);
    assert!(p.workspace().is_none());
    assert_eq!(p.items().len(), 2);
    assert_eq!(p.items()[0].id, "policy");
    assert!(p.items()[0].pinned);
    assert_eq!(p.items()[1].text(), "pregunta ñ");
    assert_eq!(p.available_tokens(), 890);
    assert_eq!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture render",
            TokenObservation::Measured(20),
            100
        )?,
        870
    );
    assert!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture render",
            TokenObservation::Estimated(20),
            100
        )
        .is_err()
    );
    assert!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture render",
            TokenObservation::Measured(21),
            100
        )
        .is_err()
    );
    assert!(
        p.check_rendered_receipt(p.binding(), b"other", TokenObservation::Measured(20), 100)
            .is_err()
    );
    let mut binding = p.binding();
    binding.tokenizer_hash = [9; 32];
    assert!(
        p.check_rendered_receipt(
            binding,
            b"fixture render",
            TokenObservation::Measured(20),
            100
        )
        .is_err()
    );
    assert!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture render",
            TokenObservation::Measured(20),
            1
        )
        .is_err()
    );
    assert!(
        db.read_context_payload(UID, &s, 1, [9; 32], None, payload_limits())
            .await
            .is_err()
    );
    assert!(
        db.read_context_payload(UID + 1, &s, 1, d.snapshot_hash, None, payload_limits())
            .await
            .is_err()
    );
    assert!(
        db.read_context_payload(
            UID,
            &SessionId::parse("other")?,
            1,
            d.snapshot_hash,
            None,
            payload_limits()
        )
        .await
        .is_err()
    );
    let small = ContextPayloadLimits {
        max_item_bytes: 20,
        max_total_bytes: 20,
        max_attachment_source_bytes: 0,
    };
    assert!(
        db.read_context_payload(UID, &s, 1, d.snapshot_hash, None, small)
            .await
            .is_err()
    );
    drop(p);
    d.total_tokens = TokenObservation::Unknown;
    db.append_context_revision(UID, &s, 1, &d, None, 105)
        .await?;
    assert!(
        db.read_context_payload(UID, &s, 1, d.snapshot_hash, None, payload_limits())
            .await
            .is_err()
    );
    db.close().await;
    let db = Instance::open(dir.path()).await?;
    let p = db
        .read_context_payload(UID, &s, 2, d.snapshot_hash, None, payload_limits())
        .await?;
    assert!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture render",
            TokenObservation::Measured(20),
            100
        )
        .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn context_payload_rejects_missing_invalid_and_corrupt_physical_content() -> TestResult {
    let (dir, mut db, s) = fixture().await?;
    let scope = PreferenceScope::Session(s.clone());
    let missing = item("missing", ContextCategory::History, b"missing");
    db.record_cas_reference(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: missing.content.id.clone(),
        },
        BlobMetadata {
            hash: missing.content.hash,
            bytes: missing.bytes,
            committed_ms: 102,
        },
        102,
        false,
    )
    .await?;
    db.record_context_item(UID, &s, &missing, 103).await?;
    let d = revision(&["missing"], b"fixture", TokenObservation::Measured(5));
    db.append_context_revision(UID, &s, 0, &d, None, 104)
        .await?;
    assert!(
        db.read_context_payload(UID, &s, 1, d.snapshot_hash, None, payload_limits())
            .await
            .is_err()
    );
    let invalid = item("invalid", ContextCategory::History, &[0xff]);
    db.import_cas_bytes(
        UID,
        &scope,
        &CasObject {
            namespace: CasNamespace::Artifact,
            id: invalid.content.id.clone(),
        },
        VerifiedBlob {
            hash: invalid.content.hash,
            bytes: 1,
        },
        105,
        false,
        limits(),
        &[0xff][..],
        |_| true,
    )
    .await?;
    db.record_context_item(UID, &s, &invalid, 106).await?;
    let d = revision(&["invalid"], b"fixture", TokenObservation::Measured(5));
    db.append_context_revision(UID, &s, 1, &d, None, 107)
        .await?;
    assert!(
        db.read_context_payload(UID, &s, 2, d.snapshot_hash, None, payload_limits())
            .await
            .is_err()
    );
    let valid = item("valid", ContextCategory::User, b"hello");
    db.import_context_text(UID, &s, &valid, "hello", 108, limits())
        .await?;
    let d = revision(&["valid"], b"fixture", TokenObservation::Measured(1000));
    db.append_context_revision(UID, &s, 2, &d, None, 109)
        .await?;
    let p = db
        .read_context_payload(UID, &s, 3, d.snapshot_hash, None, payload_limits())
        .await?;
    assert!(
        p.check_rendered_receipt(
            p.binding(),
            b"fixture",
            TokenObservation::Measured(1000),
            100
        )
        .is_err()
    );
    drop(p);
    let name = valid
        .content
        .hash
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .concat();
    std::fs::write(dir.path().join("cas-v1/blobs").join(name), b"wrong")?;
    assert!(
        db.read_context_payload(UID, &s, 3, d.snapshot_hash, None, payload_limits())
            .await
            .is_err()
    );
    db.close().await;
    Ok(())
}
#[tokio::test]
async fn context_text_import_rolls_back_metadata_on_bad_lineage() -> TestResult {
    let (_dir, mut db, s) = fixture().await?;
    let scope = PreferenceScope::Session(s.clone());
    let history = item("history", ContextCategory::History, b"original");
    assert!(
        db.import_context_text(UID, &s, &history, "changed!", 102, limits())
            .await
            .is_err()
    );
    db.import_context_text(UID, &s, &history, "original", 102, limits())
        .await?;
    let mut summary = item("summary", ContextCategory::Summary, b"short");
    summary.summary_sources = vec!["missing".into()];
    assert!(
        db.import_context_text(UID, &s, &summary, "short", 103, limits())
            .await
            .is_err()
    );
    let refs = db
        .list_cas_references(UID, &scope, CasNamespace::Artifact, None, 10)
        .await?;
    assert_eq!(refs.records.len(), 1);
    summary.summary_sources = vec!["history".into()];
    db.import_context_text(UID, &s, &summary, "short", 104, limits())
        .await?;
    assert!(
        db.import_context_text(UID, &s, &summary, "short", 104, limits())
            .await
            .is_err()
    );
    let d = revision(&["summary"], b"fixture", TokenObservation::Unknown);
    db.append_context_revision(UID, &s, 0, &d, None, 105)
        .await?;
    assert_eq!(
        db.read_context_payload(UID, &s, 1, d.snapshot_hash, None, payload_limits())
            .await?
            .items()[0]
            .text(),
        "short"
    );
    db.close().await;
    Ok(())
}
