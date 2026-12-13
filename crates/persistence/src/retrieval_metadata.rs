//! Attachment and sealed range metadata. No file reads, extraction, FTS,
//! content verification, embedding, export or runtime grants.
use crate::WorkspaceSnapshot;
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentMedia {
    Text,
    Code,
    Log,
    Pdf,
    Image,
    Binary,
}
impl AttachmentMedia {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Code => "code",
            Self::Log => "log",
            Self::Pdf => "pdf",
            Self::Image => "image",
            Self::Binary => "binary",
        }
    }
    pub(super) fn parse(s: &str) -> Result<Self> {
        match s {
            "text" => Ok(Self::Text),
            "code" => Ok(Self::Code),
            "log" => Ok(Self::Log),
            "pdf" => Ok(Self::Pdf),
            "image" => Ok(Self::Image),
            "binary" => Ok(Self::Binary),
            _ => Err(StoreError::Integrity),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DerivativeKind {
    Thumbnail,
    ExtractedText,
    Ocr,
    Caption,
}
impl DerivativeKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            Self::Thumbnail => "thumbnail",
            Self::ExtractedText => "extracted_text",
            Self::Ocr => "ocr",
            Self::Caption => "caption",
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentDraft {
    pub id: String,
    pub content: ScheduleArtifact,
    pub bytes: u64,
    pub media: AttachmentMedia,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentDerivative {
    pub id: String,
    pub content: ScheduleArtifact,
    pub kind: DerivativeKind,
    pub extractor_hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentSummary {
    pub id: String,
    pub media: AttachmentMedia,
    pub bytes: u64,
    pub created_ms: u64,
    pub revoked_ms: Option<u64>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentPage {
    pub records: Vec<AttachmentSummary>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalChunk {
    pub start_byte: u64,
    pub end_byte: u64,
    pub start_line: u64,
    pub end_line: u64,
    pub hash: [u8; 32],
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalDraft {
    pub source_id: String,
    pub attachment_id: String,
    pub derivative_id: Option<String>,
    pub source_hash: [u8; 32],
    pub workspace_revision_hash: [u8; 32],
    pub bytes: u64,
    pub chunks: Vec<RetrievalChunk>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalHead {
    pub source_id: String,
    pub revision: u64,
    pub source_hash: [u8; 32],
    pub workspace_revision_hash: [u8; 32],
    pub bytes: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalPage {
    pub records: Vec<RetrievalHead>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetrievalChunkPage {
    pub records: Vec<RetrievalChunk>,
    pub next: Option<u64>,
}
fn scope_ok(scope: &PreferenceScope) -> bool {
    !matches!(scope, PreferenceScope::Global)
}
fn artifact(a: &ScheduleArtifact) -> bool {
    valid_id(&a.id) && valid_hash(&a.hash)
}
fn validate_source(d: &RetrievalDraft) -> Result<()> {
    if !valid_id(&d.source_id)
        || !valid_id(&d.attachment_id)
        || d.derivative_id.as_deref().is_some_and(|s| !valid_id(s))
        || !valid_hash(&d.source_hash)
        || !valid_hash(&d.workspace_revision_hash)
        || d.chunks.len() > 1024
        || (d.bytes == 0) != d.chunks.is_empty()
    {
        return Err(StoreError::RetrievalTransition);
    }
    for c in &d.chunks {
        if c.start_byte >= c.end_byte
            || c.end_byte > d.bytes
            || c.start_line == 0
            || c.end_line < c.start_line
            || !valid_hash(&c.hash)
        {
            return Err(StoreError::RetrievalTransition);
        }
        int(c.end_line)?;
    }
    if d.chunks
        .windows(2)
        .any(|w| w[0].end_byte > w[1].start_byte || w[0].end_line > w[1].start_line)
    {
        return Err(StoreError::RetrievalTransition);
    }
    int(d.bytes)?;
    Ok(())
}
impl Instance {
    /// Register attachment metadata against an existing same-scope CAS ref.
    pub async fn record_attachment(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        d: &AttachmentDraft,
        now: u64,
    ) -> Result<()> {
        if !scope_ok(scope) || !valid_id(&d.id) || !artifact(&d.content) {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        sqlx::query("INSERT INTO attachment_record(owner_id,scope_kind,scope_id,attachment_id,object_ref,content_hash,bytes,media_kind,created_ms) VALUES(?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(&d.id).bind(&d.content.id).bind(d.content.hash.as_slice()).bind(int(d.bytes)?).bind(d.media.as_str()).bind(int(now)?)
            .execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }
    pub async fn record_attachment_derivative(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        attachment: &str,
        d: &AttachmentDerivative,
        now: u64,
    ) -> Result<()> {
        if !scope_ok(scope)
            || !valid_id(attachment)
            || !valid_id(&d.id)
            || !artifact(&d.content)
            || !valid_hash(&d.extractor_hash)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        sqlx::query("INSERT INTO attachment_derivative(owner_id,scope_kind,scope_id,attachment_id,derivative_id,kind,object_ref,content_hash,extractor_hash,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(attachment).bind(&d.id).bind(d.kind.as_str()).bind(&d.content.id)
            .bind(d.content.hash.as_slice()).bind(d.extractor_hash.as_slice()).bind(int(now)?).execute(&mut *tx).await?;
        tx.commit().await?;
        Ok(())
    }

    /// Immutable source revision, ordered nonoverlapping ranges and seal commit
    /// together. Host supplied hashes and coordinates remain unverified.
    pub async fn append_retrieval_source(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        d: &RetrievalDraft,
        now: u64,
    ) -> Result<RetrievalHead> {
        self.append_retrieval_source_on(uid, scope, expected, d, now, None)
            .await
    }
    /// Physical index consumer only. The exact workspace is checked and
    /// persisted in the same transaction as the source, chunks and seal.
    pub(super) async fn append_bound_retrieval_source(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        d: &RetrievalDraft,
        now: u64,
        snapshot: &WorkspaceSnapshot,
    ) -> Result<RetrievalHead> {
        self.append_retrieval_source_on(uid, scope, expected, d, now, Some(snapshot))
            .await
    }
    async fn append_retrieval_source_on(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        expected: u64,
        d: &RetrievalDraft,
        now: u64,
        snapshot: Option<&WorkspaceSnapshot>,
    ) -> Result<RetrievalHead> {
        if !scope_ok(scope) {
            return Err(StoreError::RetrievalTransition);
        }
        validate_source(d)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        if let Some(s) = snapshot {
            if s.manifest_hash != d.workspace_revision_hash
                || current_workspace_snapshot_on(&mut tx, &owner, scope)
                    .await?
                    .as_ref()
                    != Some(s)
            {
                return Err(StoreError::RetrievalTransition);
            }
        }
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM retrieval_source_revision WHERE owner_id=? AND scope_kind=? AND scope_id=? AND source_id=?")
            .bind(&owner).bind(kind).bind(id).bind(&d.source_id).fetch_one(&mut *tx).await?;
        if current != int(expected)? {
            return Err(StoreError::RetrievalTransition);
        }
        let next = current.checked_add(1).ok_or(StoreError::IntegerRange)?;
        let now = int(now)?;
        sqlx::query("INSERT INTO retrieval_source_revision(owner_id,scope_kind,scope_id,source_id,revision_no,attachment_id,derivative_id,source_hash,workspace_revision_hash,bytes,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(&d.source_id).bind(next).bind(&d.attachment_id).bind(d.derivative_id.as_deref())
            .bind(d.source_hash.as_slice()).bind(d.workspace_revision_hash.as_slice()).bind(int(d.bytes)?).bind(now).execute(&mut *tx).await?;
        for (i, c) in d.chunks.iter().enumerate() {
            sqlx::query("INSERT INTO retrieval_chunk(owner_id,scope_kind,scope_id,source_id,revision_no,ordinal,start_byte,end_byte,start_line,end_line,chunk_hash) VALUES(?,?,?,?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(kind).bind(id).bind(&d.source_id).bind(next).bind((i+1) as i64).bind(int(c.start_byte)?).bind(int(c.end_byte)?)
                .bind(int(c.start_line)?).bind(int(c.end_line)?).bind(c.hash.as_slice()).execute(&mut *tx).await?;
        }
        sqlx::query("INSERT INTO retrieval_source_seal(owner_id,scope_kind,scope_id,source_id,revision_no,sealed_ms,chunk_count) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(&d.source_id).bind(next).bind(now).bind(d.chunks.len() as i64).execute(&mut *tx).await?;
        if let Some(s) = snapshot {
            sqlx::query("INSERT INTO retrieval_workspace_binding(owner_id,scope_kind,scope_id,source_id,revision_no,workspace_id,workspace_revision_id) VALUES(?,?,?,?,?,?,?)")
                .bind(&owner).bind(kind).bind(id).bind(&d.source_id).bind(next).bind(&s.workspace_id).bind(&s.head.id).execute(&mut *tx).await?;
        }
        tx.commit().await?;
        Ok(RetrievalHead {
            source_id: d.source_id.clone(),
            revision: uint(next)?,
            source_hash: d.source_hash,
            workspace_revision_hash: d.workspace_revision_hash,
            bytes: d.bytes,
        })
    }

    /// Logical revocation only, exact hash precondition. Immediately removes
    /// current sources of this attachment from the SQL view; does not purge a
    /// previously exported/cached payload or revoke a real access grant.
    pub async fn revoke_attachment(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        attachment: &str,
        expected_hash: [u8; 32],
        now: u64,
    ) -> Result<()> {
        if !scope_ok(scope) || !valid_id(attachment) || !valid_hash(&expected_hash) {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let n=sqlx::query("UPDATE attachment_record SET revoked_ms=? WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id=? AND content_hash=? AND revoked_ms IS NULL")
            .bind(int(now)?).bind(&owner).bind(kind).bind(id).bind(attachment).bind(expected_hash.as_slice()).execute(&mut *tx).await?.rows_affected();
        if n != 1 {
            return Err(StoreError::RetrievalTransition);
        }
        tx.commit().await?;
        Ok(())
    }
    pub async fn list_attachments(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<AttachmentPage> {
        if !scope_ok(scope) || !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,String,i64,i64,Option<i64>)>=sqlx::query_as("SELECT attachment_id,media_kind,bytes,created_ms,revoked_ms FROM attachment_record WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id>? ORDER BY attachment_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (id, media, bytes, created, revoked) in rows {
            if !valid_id(&id) || revoked.is_some_and(|t| t < created) {
                return Err(StoreError::Integrity);
            }
            records.push(AttachmentSummary {
                id,
                media: AttachmentMedia::parse(&media)?,
                bytes: uint(bytes)?,
                created_ms: uint(created)?,
                revoked_ms: revoked.map(uint).transpose()?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(records.last().ok_or(StoreError::Integrity)?.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(AttachmentPage { records, next })
    }

    /// Only latest sealed and nonrevoked sources of exact workspace revision.
    /// This is a metadata inventory, not a search ranking or access grant.
    pub async fn list_retrieval_sources(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        workspace_hash: [u8; 32],
        after: Option<&str>,
        limit: u32,
    ) -> Result<RetrievalPage> {
        if !scope_ok(scope)
            || !valid_hash(&workspace_hash)
            || !(1..=64).contains(&limit)
            || after.is_some_and(|s| !valid_id(s))
        {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows:Vec<(String,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT source_id,revision_no,source_hash,bytes FROM retrieval_current_source WHERE owner_id=? AND scope_kind=? AND scope_id=? AND workspace_revision_hash=? AND source_id>? ORDER BY source_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(workspace_hash.as_slice()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (source_id, rev, hash, bytes) in rows {
            if !valid_id(&source_id) || rev <= 0 {
                return Err(StoreError::Integrity);
            }
            records.push(RetrievalHead {
                source_id,
                revision: uint(rev)?,
                source_hash: decode_hash(hash)?,
                workspace_revision_hash: workspace_hash,
                bytes: uint(bytes)?,
            });
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(
                records
                    .last()
                    .ok_or(StoreError::Integrity)?
                    .source_id
                    .clone(),
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(RetrievalPage { records, next })
    }

    /// Revalidate the exact source head in the same read transaction before
    /// returning coordinates. Stale, revoked, replaced or wrong-scope heads
    /// fail; a historical revision is not a fallback. No bytes are returned.
    pub async fn list_retrieval_chunks(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        head: &RetrievalHead,
        after: u64,
        limit: u32,
    ) -> Result<RetrievalChunkPage> {
        if !scope_ok(scope)
            || !valid_id(&head.source_id)
            || head.revision == 0
            || !valid_hash(&head.source_hash)
            || !valid_hash(&head.workspace_revision_hash)
            || !(1..=64).contains(&limit)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM retrieval_current_source WHERE owner_id=? AND scope_kind=? AND scope_id=? AND source_id=? AND revision_no=? AND source_hash=? AND workspace_revision_hash=? AND bytes=?)")
            .bind(&owner).bind(kind).bind(id).bind(&head.source_id).bind(int(head.revision)?).bind(head.source_hash.as_slice()).bind(head.workspace_revision_hash.as_slice()).bind(int(head.bytes)?)
            .fetch_one(&mut *tx).await?;
        if exists != 1 {
            return Err(StoreError::RetrievalTransition);
        }
        let rows:Vec<(i64,i64,i64,i64,i64,Vec<u8>)>=sqlx::query_as("SELECT ordinal,start_byte,end_byte,start_line,end_line,chunk_hash FROM retrieval_chunk WHERE owner_id=? AND scope_kind=? AND scope_id=? AND source_id=? AND revision_no=? AND ordinal>? ORDER BY ordinal LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(&head.source_id).bind(int(head.revision)?).bind(int(after)?).bind(i64::from(limit)+1)
            .fetch_all(&mut *tx).await?;
        let mut records: Vec<RetrievalChunk> = Vec::new();
        let mut previous = after;
        for (ordinal, start, end, sl, el, hash) in rows {
            let c = RetrievalChunk {
                start_byte: uint(start)?,
                end_byte: uint(end)?,
                start_line: uint(sl)?,
                end_line: uint(el)?,
                hash: decode_hash(hash)?,
            };
            let ordinal = uint(ordinal)?;
            if previous.checked_add(1) != Some(ordinal)
                || c.start_byte >= c.end_byte
                || c.end_byte > head.bytes
                || c.start_line == 0
                || c.end_line < c.start_line
                || records
                    .last()
                    .is_some_and(|p| p.end_byte > c.start_byte || p.end_line > c.start_line)
            {
                return Err(StoreError::Integrity);
            }
            previous = ordinal;
            records.push(c);
        }
        let next = if records.len() > limit as usize {
            let _ = records.pop();
            Some(
                after
                    .checked_add(u64::from(limit))
                    .ok_or(StoreError::IntegerRange)?,
            )
        } else {
            None
        };
        tx.commit().await?;
        Ok(RetrievalChunkPage { records, next })
    }
}
