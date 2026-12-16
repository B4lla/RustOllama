//! Session-local attachment lineage. No prompt assembly, export or grant.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, MAX_CAS_INLINE_BYTES, PreferenceScope,
    Result, RetrievalHead, StoreError, VerifiedBlob,
};
use ai_domain::SessionId;
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextAttachmentDraft {
    pub item_id: String,
    pub artifact_id: String,
    pub source: RetrievalHead,
    pub ordinal: u64,
    pub critical: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContextAttachmentStatus {
    pub item_id: String,
    /// Logical eligibility only; bytes have not been rehashed by the inventory.
    pub current: bool,
}
fn object(id: &str) -> CasObject {
    CasObject {
        namespace: CasNamespace::Artifact,
        id: id.into(),
    }
}

impl Instance {
    /// Materialize an exact, current text chunk from the same session only.
    /// No implicit project/workspace inheritance or cross-session grant.
    /// The caller explicitly selects the source head and chunk ordinal.
    /// Bytes, CAS reference, item and immutable lineage are checked; a failed
    /// SQL transaction can leave an orphan file, never a partial context item.
    pub async fn record_context_attachment(
        &mut self,
        uid: u32,
        session: &SessionId,
        d: &ContextAttachmentDraft,
        now: u64,
        limits: CasPhysicalLimits,
        max_source_bytes: u64,
    ) -> Result<()> {
        if !valid_id(&d.item_id)
            || !valid_id(&d.artifact_id)
            || !valid_id(&d.source.source_id)
            || d.ordinal == 0
            || d.source.revision == 0
        {
            return Err(StoreError::ContextTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let text = self
            .read_indexed_text_chunk(uid, &scope, &d.source, d.ordinal, max_source_bytes)
            .await?;
        let bytes = text.as_bytes();
        if bytes.is_empty() {
            return Err(StoreError::ContextTransition);
        }
        let hash: [u8; 32] = Sha256::digest(bytes).into();
        let receipt = VerifiedBlob {
            hash,
            bytes: bytes.len() as u64,
        };
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        // Never reuse an artifact identity, even when the bytes deduplicate.
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=3 AND scope_id=? AND namespace='artifact' AND object_id=?) OR EXISTS(SELECT 1 FROM context_item WHERE owner_id=? AND session_id=? AND item_id=?)")
            .bind(&owner).bind(session.as_str()).bind(&d.artifact_id).bind(&owner).bind(session.as_str()).bind(&d.item_id)
            .fetch_one(&mut *tx).await?;
        if exists != 0 {
            return Err(StoreError::ContextTransition);
        }
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &object(&d.artifact_id),
            receipt,
            now,
            false,
            limits,
            bytes,
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO context_item(owner_id,session_id,item_id,origin_ref,category,content_ref,content_hash,bytes,created_ms,confidentiality,critical) VALUES(?,?,?,?,'attachment',?,?,?,?,'local_only',?)")
            .bind(&owner).bind(session.as_str()).bind(&d.item_id).bind(&d.source.source_id).bind(&d.artifact_id)
            .bind(hash.as_slice()).bind(int(receipt.bytes)?).bind(int(now)?).bind(if d.critical{1_i64}else{0_i64})
            .execute(&mut *tx).await?;
        sqlx::query("INSERT INTO context_attachment_binding(owner_id,session_id,item_id,source_id,source_revision,ordinal) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(session.as_str()).bind(&d.item_id).bind(&d.source.source_id).bind(int(d.source.revision)?).bind(int(d.ordinal)?)
            .execute(&mut *tx).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(())
    }

    /// Inspect historical membership without exposing content. Revocation,
    /// reindex, workspace advance and legacy absence all report not current.
    pub async fn context_attachment_status(
        &self,
        uid: u32,
        session: &SessionId,
        revision: u64,
    ) -> Result<Vec<ContextAttachmentStatus>> {
        if revision == 0 {
            return Err(StoreError::ContextTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Session(session.clone())).await?;
        let sealed:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM context_receipt WHERE owner_id=? AND session_id=? AND revision_no=?)")
            .bind(&owner).bind(session.as_str()).bind(int(revision)?).fetch_one(&mut *tx).await?;
        if sealed != 1 {
            return Err(StoreError::ContextTransition);
        }
        let rows:Vec<(String,i64)>=sqlx::query_as("SELECT i.item_id,EXISTS(SELECT 1 FROM context_attachment_current c WHERE c.owner_id=i.owner_id AND c.session_id=i.session_id AND c.item_id=i.item_id) FROM context_revision_item m JOIN context_item i USING(owner_id,session_id,item_id) WHERE m.owner_id=? AND m.session_id=? AND m.revision_no=? AND i.category='attachment' ORDER BY m.ordinal LIMIT 513")
            .bind(&owner).bind(session.as_str()).bind(int(revision)?).fetch_all(&mut *tx).await?;
        if rows.len() > 512 {
            return Err(StoreError::Integrity);
        }
        let mut out = Vec::new();
        for (item_id, current) in rows {
            if !valid_id(&item_id) || !matches!(current, 0 | 1) {
                return Err(StoreError::Integrity);
            }
            out.push(ContextAttachmentStatus {
                item_id,
                current: current == 1,
            });
        }
        tx.commit().await?;
        Ok(out)
    }

    /// Return bytes only for an item in the exact latest sealed context
    /// revision, with current physical source and artifact verification.
    /// Historical receipts are not fallback access; no export is authorized.
    pub async fn read_context_attachment(
        &self,
        uid: u32,
        session: &SessionId,
        revision: u64,
        item: &str,
        max_source_bytes: u64,
        max_item_bytes: u64,
    ) -> Result<String> {
        if revision == 0 || !valid_id(item) {
            return Err(StoreError::ContextTransition);
        }
        let scope = PreferenceScope::Session(session.clone());
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let row:Option<(String,i64,i64,Vec<u8>,Vec<u8>,i64,String,Vec<u8>,i64)>=sqlx::query_as("SELECT c.source_id,c.source_revision,c.ordinal,c.source_hash,c.workspace_revision_hash,c.source_bytes,c.content_ref,c.content_hash,c.item_bytes FROM context_attachment_current c JOIN context_revision_item m ON m.owner_id=c.owner_id AND m.session_id=c.session_id AND m.item_id=c.item_id JOIN context_receipt z ON z.owner_id=m.owner_id AND z.session_id=m.session_id AND z.revision_no=m.revision_no WHERE c.owner_id=? AND c.session_id=? AND c.item_id=? AND m.revision_no=? AND m.revision_no=(SELECT max(r.revision_no) FROM context_revision r WHERE r.owner_id=c.owner_id AND r.session_id=c.session_id)")
            .bind(&owner).bind(session.as_str()).bind(item).bind(int(revision)?).fetch_optional(&mut *tx).await?;
        let (
            source,
            source_revision,
            ordinal,
            hash,
            workspace_hash,
            source_bytes,
            artifact,
            artifact_hash,
            item_bytes,
        ) = row.ok_or(StoreError::ContextTransition)?;
        let head = RetrievalHead {
            source_id: source,
            revision: uint(source_revision)?,
            source_hash: decode_hash(hash)?,
            workspace_revision_hash: decode_hash(workspace_hash)?,
            bytes: uint(source_bytes)?,
        };
        let expected = decode_hash(artifact_hash)?;
        let size = uint(item_bytes)?;
        if !valid_id(&artifact)
            || !valid_hash(&expected)
            || size == 0
            || size > max_item_bytes
            || size > MAX_CAS_INLINE_BYTES
        {
            return Err(StoreError::CasLimit);
        }
        tx.commit().await?;
        let text = self
            .read_indexed_text_chunk(uid, &scope, &head, uint(ordinal)?, max_source_bytes)
            .await?;
        let actual: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        if text.len() as u64 != size || actual != expected {
            return Err(StoreError::ContextTransition);
        }
        let verified = self
            .verify_cas_blob(uid, &scope, &object(&artifact), expected, max_item_bytes)
            .await?;
        if verified.bytes != size {
            return Err(StoreError::ContextTransition);
        }
        Ok(text)
    }
}
