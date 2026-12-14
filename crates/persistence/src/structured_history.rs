//! Structured historical archives. The global migration coordinator must
//! register the pending migration and backup/integrity inventory first.
//! No caller-supplied UID is trusted by this module; daemon authenticates it.
//! Never restore active questions, provider routes or grants from these bytes.
use crate::{Instance, Result, StoreError};
use ai_domain::{ConversationId, OwnerId, ProjectId, RunId, WorkspaceId};
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const MAX_STRUCTURED_ARCHIVE_BYTES: usize = 16 * 1024 * 1024;
#[derive(Clone, PartialEq, Eq)]
pub struct StructuredArchiveKey {
    pub owner: OwnerId,
    pub conversation: ConversationId,
    pub run: RunId,
    pub workspace: WorkspaceId,
    pub project: Option<ProjectId>,
}
/// Deliberately no Debug: model-generated blocks may contain private content.
pub struct StructuredArchive {
    pub generation: u64,
    pub digest: [u8; 32],
    pub bytes: Vec<u8>,
    pub updated_ms: u64,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    owner: String,
    workspace: String,
    project: Option<String>,
    conversation: String,
    run: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    version: u32,
    identity: Identity,
    blocks: Vec<serde::de::IgnoredAny>,
}
fn digest(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"rustollama-historical-blocks-v1\0");
    h.update(bytes);
    h.finalize().into()
}
fn validate(key: &StructuredArchiveKey, bytes: &[u8], expected: [u8; 32]) -> Result<()> {
    if bytes.is_empty() || bytes.len() > MAX_STRUCTURED_ARCHIVE_BYTES || digest(bytes) != expected {
        return Err(StoreError::InvalidHistory);
    }
    let e: Envelope = serde_json::from_slice(bytes).map_err(|_| StoreError::InvalidHistory)?;
    if e.version != 1
        || e.blocks.len() > 4096
        || e.identity.owner != key.owner.as_str()
        || e.identity.workspace != key.workspace.as_str()
        || e.identity.project.as_deref() != key.project.as_ref().map(ProjectId::as_str)
        || e.identity.conversation != key.conversation.as_str()
        || e.identity.run != key.run.as_str()
    {
        return Err(StoreError::InvalidHistory);
    }
    Ok(())
}
fn integer(v: u64) -> Result<i64> {
    i64::try_from(v).map_err(|_| StoreError::IntegerRange)
}
impl Instance {
    async fn archive_available(&self) -> Result<()> {
        let mut conn = self.pool.acquire().await?;
        let version: i64 = sqlx::query_scalar("PRAGMA user_version")
            .fetch_one(&mut *conn)
            .await?;
        if version != crate::storage::SCHEMA {
            return Err(StoreError::UnsupportedSchema(version));
        }
        crate::backup_inventory::verify_inventory(&mut conn, version).await?;
        let present: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name='structured_archive'",
        )
        .fetch_one(&mut *conn)
        .await?;
        if present != 1 {
            return Err(StoreError::HistoryUnavailable);
        }
        Ok(())
    }
    /// Explicit opt-in local storage only. Host must validate the typed archive
    /// via agent-core and enforce retention/confidentiality before calling.
    /// CAS generation 0 creates; n replaces exactly n with n+1.
    pub async fn save_structured_archive(
        &mut self,
        uid: u32,
        key: &StructuredArchiveKey,
        expected_generation: u64,
        bytes: &[u8],
        hash: [u8; 32],
        now: u64,
    ) -> Result<u64> {
        validate(key, bytes, hash)?;
        self.archive_available().await?;
        let sql = if expected_generation == 0 {
            include_str!("../queries/structured_archive_insert.sql")
        } else {
            include_str!("../queries/structured_archive_update.sql")
        };
        let q = sqlx::query_scalar::<_, i64>(sql)
            .bind(i64::from(uid))
            .bind(key.owner.as_str())
            .bind(key.conversation.as_str())
            .bind(key.run.as_str())
            .bind(key.workspace.as_str())
            .bind(key.project.as_ref().map(ProjectId::as_str))
            .bind(hash.as_slice())
            .bind(bytes)
            .bind(integer(now)?);
        let q = if expected_generation == 0 {
            q
        } else {
            q.bind(integer(expected_generation)?)
        };
        let next = q
            .fetch_optional(&self.pool)
            .await?
            .ok_or(StoreError::HistoryUnavailable)?;
        u64::try_from(next).map_err(|_| StoreError::Integrity)
    }
    /// Reads only the exact live conversation/run identity. The caller must
    /// decode with Archive::decode; the SQL layer checks envelope and digest,
    /// not semantic validity of every model-generated block.
    pub async fn read_structured_archive(
        &self,
        uid: u32,
        key: &StructuredArchiveKey,
    ) -> Result<Option<StructuredArchive>> {
        self.archive_available().await?;
        let row: Option<(i64, Vec<u8>, Vec<u8>, i64)> =
            sqlx::query_as(include_str!("../queries/structured_archive_read.sql"))
                .bind(i64::from(uid))
                .bind(key.owner.as_str())
                .bind(key.conversation.as_str())
                .bind(key.run.as_str())
                .bind(key.workspace.as_str())
                .bind(key.project.as_ref().map(ProjectId::as_str))
                .fetch_optional(&self.pool)
                .await?;
        row.map(|(generation, hash, bytes, updated)| {
            let digest: [u8; 32] = hash.try_into().map_err(|_| StoreError::Integrity)?;
            validate(key, &bytes, digest).map_err(|_| StoreError::Integrity)?;
            Ok(StructuredArchive {
                generation: u64::try_from(generation).map_err(|_| StoreError::Integrity)?,
                digest,
                bytes,
                updated_ms: u64::try_from(updated).map_err(|_| StoreError::Integrity)?,
            })
        })
        .transpose()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn archive_digest_and_identity_are_both_required()
    -> std::result::Result<(), Box<dyn std::error::Error>> {
        let key = StructuredArchiveKey {
            owner: OwnerId::parse("alice")?,
            conversation: ConversationId::parse("chat")?,
            run: RunId::parse("run")?,
            workspace: WorkspaceId::parse("ws")?,
            project: None,
        };
        let raw=br#"{"version":1,"identity":{"owner":"alice","workspace":"ws","project":null,"conversation":"chat","run":"run"},"blocks":[]}"#;
        assert!(validate(&key, raw, digest(raw)).is_ok());
        assert!(validate(&key, raw, [0; 32]).is_err());
        let mut wrong = key.clone();
        wrong.run = RunId::parse("other")?;
        assert!(validate(&wrong, raw, digest(raw)).is_err());
        let raw2=br#"{"version":1,"identity":{"owner":"alice","workspace":"ws","project":null,"conversation":"chat","run":"run"},"blocks":[],"answers":{}}"#;
        assert!(validate(&key, raw2, digest(raw2)).is_err());
        Ok(())
    }
}
