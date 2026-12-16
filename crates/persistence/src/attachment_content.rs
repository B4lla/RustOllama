//! Offline physical attachment and exact text-range consumers.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::revision_metadata::current_workspace_snapshot_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    AttachmentDerivative, AttachmentDraft, AttachmentMedia, CasNamespace, CasObject,
    CasPhysicalLimits, DerivativeKind, Instance, MAX_CAS_INLINE_BYTES, PreferenceScope, Result,
    RetrievalChunk, RetrievalDraft, RetrievalHead, RetrievalPage, StoreError, VerifiedBlob,
    WorkspaceSnapshot,
};
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read, path::Path};
fn object(id: &str) -> CasObject {
    CasObject {
        namespace: CasNamespace::Attachment,
        id: id.into(),
    }
}
fn scope_ok(s: &PreferenceScope) -> bool {
    !matches!(s, PreferenceScope::Global)
}
fn validate_text(path: &Path, bytes: u64) -> Result<()> {
    if bytes > MAX_CAS_INLINE_BYTES {
        return Err(StoreError::CasLimit);
    }
    let mut data = Vec::new();
    File::open(path)?.take(bytes + 1).read_to_end(&mut data)?;
    if data.len() as u64 != bytes || std::str::from_utf8(&data).is_err() {
        return Err(StoreError::AttachmentContent);
    }
    Ok(())
}
fn chunks(data: &[u8], max: u64) -> Result<Vec<RetrievalChunk>> {
    if max == 0 || max > MAX_CAS_INLINE_BYTES || std::str::from_utf8(data).is_err() {
        return Err(StoreError::AttachmentContent);
    }
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut pos = 0usize;
    let mut first = 1u64;
    let mut line = 1u64;
    let push =
        |out: &mut Vec<RetrievalChunk>, s: usize, e: usize, sl: u64, el: u64| -> Result<()> {
            if out.len() >= 1024 {
                return Err(StoreError::CasLimit);
            }
            let bytes = data.get(s..e).ok_or(StoreError::AttachmentContent)?;
            out.push(RetrievalChunk {
                start_byte: s as u64,
                end_byte: e as u64,
                start_line: sl,
                end_line: el,
                hash: Sha256::digest(bytes).into(),
            });
            Ok(())
        };
    for part in data.split_inclusive(|b| *b == b'\n') {
        let n = part.len() as u64;
        if n > max {
            return Err(StoreError::CasLimit);
        }
        if pos > start && (pos - start) as u64 + n > max {
            push(&mut out, start, pos, first, line - 1)?;
            start = pos;
            first = line;
        }
        pos = pos.checked_add(part.len()).ok_or(StoreError::CasLimit)?;
        line = line.checked_add(1).ok_or(StoreError::CasLimit)?;
    }
    if pos > start {
        push(&mut out, start, pos, first, line - 1)?;
    }
    Ok(out)
}
impl Instance {
    /// Atomic CAS metadata and attachment row. Text is validated UTF-8;
    /// PDF/image/binary remain opaque declared types, no MIME verification.
    pub async fn import_attachment<R: Read, F: FnMut(u64) -> bool>(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        d: &AttachmentDraft,
        now: u64,
        limits: CasPhysicalLimits,
        input: R,
        progress: F,
    ) -> Result<()> {
        if !scope_ok(scope)
            || !valid_id(&d.id)
            || !valid_id(&d.content.id)
            || !valid_hash(&d.content.hash)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let size = int(d.bytes)?;
        let at = int(now)?;
        let prior:Option<(String,Vec<u8>,i64,String,i64,Option<i64>)>=sqlx::query_as("SELECT object_ref,content_hash,bytes,media_kind,created_ms,revoked_ms FROM attachment_record WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id=?")
            .bind(&owner).bind(kind).bind(id).bind(&d.id).fetch_optional(&mut *tx).await?;
        let retry = match prior {
            None => false,
            Some((r, h, b, m, t, None))
                if r == d.content.id
                    && h.as_slice() == d.content.hash.as_slice()
                    && b == size
                    && m == d.media.as_str()
                    && t == at =>
            {
                true
            }
            Some(_) => return Err(StoreError::RetrievalTransition),
        };
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            scope,
            &object(&d.content.id),
            VerifiedBlob {
                hash: d.content.hash,
                bytes: d.bytes,
            },
            now,
            false,
            limits,
            input,
            progress,
            |p| {
                if matches!(
                    d.media,
                    AttachmentMedia::Text | AttachmentMedia::Code | AttachmentMedia::Log
                ) {
                    validate_text(p, d.bytes)?;
                }
                Ok(())
            },
        )
        .await?;
        if !retry {
            sqlx::query("INSERT INTO attachment_record(owner_id,scope_kind,scope_id,attachment_id,object_ref,content_hash,bytes,media_kind,created_ms) VALUES(?,?,?,?,?,?,?,?,?)")
                .bind(&owner).bind(kind).bind(id).bind(&d.id).bind(&d.content.id).bind(d.content.hash.as_slice()).bind(size).bind(d.media.as_str()).bind(at)
                .execute(&mut *tx).await.map_err(|_|StoreError::CasMetadataCommitUnknown)?;
        }
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(())
    }
    /// Import explicitly supplied derivative, never run an extractor.
    pub async fn import_attachment_derivative<R: Read, F: FnMut(u64) -> bool>(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        attachment: &str,
        d: &AttachmentDerivative,
        bytes: u64,
        now: u64,
        limits: CasPhysicalLimits,
        input: R,
        progress: F,
    ) -> Result<()> {
        if !scope_ok(scope)
            || !valid_id(attachment)
            || !valid_id(&d.id)
            || !valid_id(&d.content.id)
            || !valid_hash(&d.content.hash)
            || !valid_hash(&d.extractor_hash)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let parent:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attachment_record WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id=? AND revoked_ms IS NULL AND created_ms<=?)")
            .bind(&owner).bind(kind).bind(id).bind(attachment).bind(int(now)?).fetch_one(&mut *tx).await?;
        if parent != 1 {
            return Err(StoreError::RetrievalTransition);
        }
        let prior:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM attachment_derivative WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id=? AND derivative_id=?)")
            .bind(&owner).bind(kind).bind(id).bind(attachment).bind(&d.id).fetch_one(&mut *tx).await?;
        if prior != 0 {
            return Err(StoreError::RetrievalTransition);
        }
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            scope,
            &object(&d.content.id),
            VerifiedBlob {
                hash: d.content.hash,
                bytes,
            },
            now,
            false,
            limits,
            input,
            progress,
            |p| {
                if d.kind != DerivativeKind::Thumbnail {
                    validate_text(p, bytes)?;
                }
                Ok(())
            },
        )
        .await?;
        sqlx::query("INSERT INTO attachment_derivative(owner_id,scope_kind,scope_id,attachment_id,derivative_id,kind,object_ref,content_hash,extractor_hash,created_ms) VALUES(?,?,?,?,?,?,?,?,?,?)")
            .bind(&owner).bind(kind).bind(id).bind(attachment).bind(&d.id).bind(d.kind.as_str()).bind(&d.content.id).bind(d.content.hash.as_slice()).bind(d.extractor_hash.as_slice()).bind(int(now)?)
            .execute(&mut *tx).await.map_err(|_|StoreError::CasMetadataCommitUnknown)?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(())
    }
    pub(super) async fn attachment_blob(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        attachment: &str,
        derivative: Option<&str>,
        text_only: bool,
    ) -> Result<(String, [u8; 32])> {
        if !scope_ok(scope) || !valid_id(attachment) || derivative.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row: Option<(String, Vec<u8>)> = if let Some(d) = derivative {
            sqlx::query_as("SELECT d.object_ref,d.content_hash FROM attachment_record a JOIN attachment_derivative d USING(owner_id,scope_kind,scope_id,attachment_id) WHERE a.owner_id=? AND a.scope_kind=? AND a.scope_id=? AND a.attachment_id=? AND d.derivative_id=? AND a.revoked_ms IS NULL AND (?=0 OR d.kind IN ('extracted_text','ocr','caption'))")
                .bind(&owner).bind(kind).bind(id).bind(attachment).bind(d).bind(if text_only{1_i64}else{0_i64}).fetch_optional(&mut *tx).await?
        } else {
            sqlx::query_as("SELECT object_ref,content_hash FROM attachment_record WHERE owner_id=? AND scope_kind=? AND scope_id=? AND attachment_id=? AND revoked_ms IS NULL AND (?=0 OR media_kind IN ('text','code','log'))")
                .bind(&owner).bind(kind).bind(id).bind(attachment).bind(if text_only{1_i64}else{0_i64}).fetch_optional(&mut *tx).await?
        };
        let (r, h) = row.ok_or(StoreError::RetrievalTransition)?;
        tx.commit().await?;
        Ok((r, decode_hash(h)?))
    }
    pub async fn read_attachment_content(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        attachment: &str,
        derivative: Option<&str>,
        expected_hash: [u8; 32],
        max_bytes: u64,
    ) -> Result<Vec<u8>> {
        let (r, h) = self
            .attachment_blob(uid, scope, attachment, derivative, false)
            .await?;
        if h != expected_hash {
            return Err(StoreError::RetrievalTransition);
        }
        self.read_attachment_cas_bytes(uid, scope, &object(&r), h, max_bytes)
            .await
    }
    /// Deterministic complete line chunks, exact current workspace snapshot.
    /// No semantic index or filesystem snapshot verification.
    pub async fn index_attachment_text(
        &mut self,
        uid: u32,
        scope: &PreferenceScope,
        source: &str,
        attachment: &str,
        derivative: Option<&str>,
        expected: u64,
        snapshot: &WorkspaceSnapshot,
        max_bytes: u64,
        max_chunk_bytes: u64,
        now: u64,
    ) -> Result<RetrievalHead> {
        if !valid_id(source)
            || self.current_workspace_snapshot(uid, scope).await?.as_ref() != Some(snapshot)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let (r, h) = self
            .attachment_blob(uid, scope, attachment, derivative, true)
            .await?;
        let data = self
            .read_attachment_cas_bytes(uid, scope, &object(&r), h, max_bytes)
            .await?;
        let d = RetrievalDraft {
            source_id: source.into(),
            attachment_id: attachment.into(),
            derivative_id: derivative.map(str::to_owned),
            source_hash: h,
            workspace_revision_hash: snapshot.manifest_hash,
            bytes: data.len() as u64,
            chunks: chunks(&data, max_chunk_bytes)?,
        };
        self.append_bound_retrieval_source(uid, scope, expected, &d, now, snapshot)
            .await
    }
    /// Only physically indexed, latest, nonrevoked sources bound to the exact
    /// current workspace. No arbitrary metadata-only or historical fallback.
    pub async fn list_bound_retrieval_sources(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        snapshot: &WorkspaceSnapshot,
        after: Option<&str>,
        limit: u32,
    ) -> Result<RetrievalPage> {
        if !scope_ok(scope) || !(1..=64).contains(&limit) || after.is_some_and(|s| !valid_id(s)) {
            return Err(StoreError::RetrievalTransition);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        if current_workspace_snapshot_on(&mut tx, &owner, scope)
            .await?
            .as_ref()
            != Some(snapshot)
        {
            return Err(StoreError::RetrievalTransition);
        }
        let rows:Vec<(String,i64,Vec<u8>,i64)>=sqlx::query_as("SELECT source_id,revision_no,source_hash,bytes FROM retrieval_bound_current_source WHERE owner_id=? AND scope_kind=? AND scope_id=? AND workspace_id=? AND workspace_revision_id=? AND workspace_revision_hash=? AND source_id>? ORDER BY source_id LIMIT ?")
            .bind(&owner).bind(kind).bind(id).bind(&snapshot.workspace_id).bind(&snapshot.head.id).bind(snapshot.manifest_hash.as_slice()).bind(after.unwrap_or("")).bind(i64::from(limit)+1).fetch_all(&mut *tx).await?;
        let mut records = Vec::new();
        for (source_id, revision, hash, bytes) in rows {
            if !valid_id(&source_id) || revision <= 0 {
                return Err(StoreError::Integrity);
            }
            records.push(RetrievalHead {
                source_id,
                revision: uint(revision)?,
                source_hash: decode_hash(hash)?,
                workspace_revision_hash: snapshot.manifest_hash,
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
    pub async fn read_indexed_text_chunk(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        head: &RetrievalHead,
        ordinal: u64,
        max_source_bytes: u64,
    ) -> Result<String> {
        if ordinal == 0 {
            return Err(StoreError::RetrievalTransition);
        }
        let page = self
            .list_retrieval_chunks(uid, scope, head, ordinal - 1, 1)
            .await?;
        let chunk = page
            .records
            .first()
            .ok_or(StoreError::RetrievalTransition)?;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let row:Option<(String,Option<String>)>=sqlx::query_as("SELECT r.attachment_id,r.derivative_id FROM retrieval_source_revision r JOIN retrieval_bound_current_source c USING(owner_id,scope_kind,scope_id,source_id,revision_no) WHERE r.owner_id=? AND r.scope_kind=? AND r.scope_id=? AND r.source_id=? AND r.revision_no=? AND r.source_hash=? AND r.workspace_revision_hash=? AND r.bytes=?")
            .bind(&owner).bind(kind).bind(id).bind(&head.source_id).bind(int(head.revision)?).bind(head.source_hash.as_slice()).bind(head.workspace_revision_hash.as_slice()).bind(int(head.bytes)?).fetch_optional(&mut *tx).await?;
        let (a, d) = row.ok_or(StoreError::RetrievalTransition)?;
        tx.commit().await?;
        let (r, h) = self
            .attachment_blob(uid, scope, &a, d.as_deref(), true)
            .await?;
        if h != head.source_hash {
            return Err(StoreError::RetrievalTransition);
        }
        let data = self
            .read_attachment_cas_bytes(uid, scope, &object(&r), h, max_source_bytes)
            .await?;
        if data.len() as u64 != head.bytes {
            return Err(StoreError::AttachmentContent);
        }
        let start = usize::try_from(chunk.start_byte).map_err(|_| StoreError::AttachmentContent)?;
        let end = usize::try_from(chunk.end_byte).map_err(|_| StoreError::AttachmentContent)?;
        let bytes = data.get(start..end).ok_or(StoreError::AttachmentContent)?;
        let digest: [u8; 32] = Sha256::digest(bytes).into();
        if digest != chunk.hash {
            return Err(StoreError::AttachmentContent);
        }
        let text = std::str::from_utf8(&data).map_err(|_| StoreError::AttachmentContent)?;
        let selected = text.get(start..end).ok_or(StoreError::AttachmentContent)?;
        if (start > 0 && data.get(start - 1) != Some(&b'\n'))
            || (end < data.len() && end.checked_sub(1).and_then(|i| data.get(i)) != Some(&b'\n'))
        {
            return Err(StoreError::AttachmentContent);
        }
        let start_line = data[..start].iter().filter(|b| **b == b'\n').count() as u64 + 1;
        let lines = bytes.split_inclusive(|b| *b == b'\n').count() as u64;
        if lines == 0 || chunk.start_line != start_line || chunk.end_line != start_line + lines - 1
        {
            return Err(StoreError::AttachmentContent);
        }
        Ok(selected.to_owned())
    }
}
