//! Offline verified local GGUF import. Prefix parsing is not tensor validation.
use crate::cas_metadata::{decode_hash, valid_hash, valid_id};
use crate::physical_cas::put_physical_ref_on;
use crate::scheduled_jobs::{int, owner, uint};
use crate::{
    CasNamespace, CasObject, CasPhysicalLimits, Instance, ModelTagTarget, PreferenceScope, Result,
    ScheduleArtifact, StoreError, VerifiedBlob,
};
use ai_gguf_format::Metadata;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{BufReader, Read},
};

const MANIFEST_MAX: u64 = 64 * 1024;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GgufImportDraft {
    pub model_id: String,
    pub expected_revision: u64,
    pub weights_ref: String,
    pub manifest_ref: String,
    pub weights: VerifiedBlob,
    pub metadata_budget: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GgufManifest {
    pub schema: u32,
    pub model_id: String,
    pub revision: u64,
    pub weights_ref: String,
    pub weights_sha256: [u8; 32],
    pub weights_bytes: u64,
    pub metadata: Metadata,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedGguf {
    pub manifest_ref: ScheduleArtifact,
    pub manifest: GgufManifest,
}
fn object(id: &str) -> CasObject {
    CasObject {
        namespace: CasNamespace::Model,
        id: id.into(),
    }
}
impl Instance {
    /// CAS refs and revision commit together. Published bytes can remain
    /// orphaned after failure. No GC, download or runtime activation.
    pub async fn import_gguf_revision<R: Read, F: FnMut(u64) -> bool>(
        &mut self,
        uid: u32,
        d: &GgufImportDraft,
        now: u64,
        limits: CasPhysicalLimits,
        input: R,
        progress: F,
    ) -> Result<ImportedGguf> {
        if !valid_id(&d.model_id)
            || !valid_id(&d.weights_ref)
            || !valid_id(&d.manifest_ref)
            || d.weights_ref == d.manifest_ref
            || !valid_hash(&d.weights.hash)
            || d.weights.bytes < 25
            || !(25..=64 * 1024 * 1024).contains(&d.metadata_budget)
        {
            return Err(StoreError::ModelImport);
        }
        let scope = PreferenceScope::Global;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let current:i64=sqlx::query_scalar("SELECT coalesce(max(revision_no),0) FROM model_revision WHERE owner_id=? AND model_id=?")
            .bind(&owner).bind(&d.model_id).fetch_one(&mut *tx).await?;
        if current != int(d.expected_revision)? {
            return Err(StoreError::RevisionTransition);
        }
        let revision = uint(current.checked_add(1).ok_or(StoreError::IntegerRange)?)?;
        for id in [&d.weights_ref, &d.manifest_ref] {
            let exists:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_ref WHERE owner_id=? AND scope_kind=0 AND scope_id='global' AND namespace='model' AND object_id=?)")
                .bind(&owner).bind(id).fetch_one(&mut *tx).await?;
            if exists != 0 {
                return Err(StoreError::ModelImport);
            }
        }
        let metadata = put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &object(&d.weights_ref),
            d.weights,
            now,
            true,
            limits,
            input,
            progress,
            |path| {
                ai_gguf_format::read_metadata(BufReader::new(File::open(path)?), d.metadata_budget)
                    .map_err(|_| StoreError::ModelImport)
            },
        )
        .await?;
        let manifest = GgufManifest {
            schema: 1,
            model_id: d.model_id.clone(),
            revision,
            weights_ref: d.weights_ref.clone(),
            weights_sha256: d.weights.hash,
            weights_bytes: d.weights.bytes,
            metadata,
        };
        let data = serde_json::to_vec(&manifest).map_err(|_| StoreError::ModelImport)?;
        if data.len() as u64 > MANIFEST_MAX {
            return Err(StoreError::CasLimit);
        }
        let verified = VerifiedBlob {
            hash: Sha256::digest(&data).into(),
            bytes: data.len() as u64,
        };
        put_physical_ref_on(
            &self.directory,
            &mut tx,
            &owner,
            &scope,
            &object(&d.manifest_ref),
            verified,
            now,
            true,
            limits,
            data.as_slice(),
            |_| true,
            |_| Ok(()),
        )
        .await?;
        sqlx::query("INSERT INTO model_revision(owner_id,model_id,revision_no,created_ms,manifest_ref,manifest_hash) VALUES(?,?,?,?,?,?)")
            .bind(&owner).bind(&d.model_id).bind(int(revision)?).bind(int(now)?).bind(&d.manifest_ref).bind(verified.hash.as_slice())
            .execute(&mut *tx).await.map_err(|_|StoreError::CasMetadataCommitUnknown)?;
        sqlx::query("INSERT INTO model_weight_binding(owner_id,model_id,revision_no,weights_ref,weights_hash,weights_bytes,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(&d.model_id).bind(int(revision)?).bind(&d.weights_ref)
            .bind(d.weights.hash.as_slice()).bind(int(d.weights.bytes)?).bind(int(now)?)
            .execute(&mut *tx).await.map_err(|_|StoreError::CasMetadataCommitUnknown)?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(ImportedGguf {
            manifest_ref: ScheduleArtifact {
                id: d.manifest_ref.clone(),
                hash: verified.hash,
            },
            manifest,
        })
    }
    async fn read_gguf_manifest(
        &self,
        uid: u32,
        model: &str,
        revision: u64,
    ) -> Result<ImportedGguf> {
        if !valid_id(model) || revision == 0 {
            return Err(StoreError::ModelImport);
        }
        let scope = PreferenceScope::Global;
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &scope).await?;
        let row:Option<(String,Vec<u8>)>=sqlx::query_as("SELECT manifest_ref,manifest_hash FROM model_revision WHERE owner_id=? AND model_id=? AND revision_no=?")
            .bind(&owner).bind(model).bind(int(revision)?).fetch_optional(&mut *tx).await?;
        let (id, hash) = row.ok_or(StoreError::ModelImport)?;
        let hash = decode_hash(hash)?;
        tx.commit().await?;
        let bytes = self
            .read_cas_bytes(uid, &scope, &object(&id), hash, MANIFEST_MAX)
            .await?;
        let manifest: GgufManifest =
            serde_json::from_slice(&bytes).map_err(|_| StoreError::ModelImport)?;
        if manifest.schema != 1
            || manifest.model_id != model
            || manifest.revision != revision
            || !valid_id(&manifest.weights_ref)
            || manifest.weights_ref == id
            || !valid_hash(&manifest.weights_sha256)
            || manifest.weights_bytes < 25
            || !matches!(manifest.metadata.version, 2 | 3)
            || manifest.metadata.tensors == 0
        {
            return Err(StoreError::ModelImport);
        }
        Ok(ImportedGguf {
            manifest_ref: ScheduleArtifact { id, hash },
            manifest,
        })
    }
    async fn check_weight_binding(&self, uid: u32, m: &GgufManifest) -> Result<bool> {
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let row:Option<(String,Vec<u8>,i64)>=sqlx::query_as("SELECT weights_ref,weights_hash,weights_bytes FROM model_weight_binding WHERE owner_id=? AND model_id=? AND revision_no=?")
            .bind(&owner).bind(&m.model_id).bind(int(m.revision)?).fetch_optional(&mut *tx).await?;
        let present = match row {
            None => false,
            Some((id, hash, size))
                if id == m.weights_ref
                    && hash.as_slice() == m.weights_sha256.as_slice()
                    && uint(size)? == m.weights_bytes =>
            {
                true
            }
            Some(_) => return Err(StoreError::ModelImport),
        };
        tx.commit().await?;
        Ok(present)
    }
    async fn check_weight_bytes(
        &self,
        uid: u32,
        m: &GgufManifest,
        max_weight_bytes: u64,
    ) -> Result<()> {
        let weight = self
            .verify_cas_blob(
                uid,
                &PreferenceScope::Global,
                &object(&m.weights_ref),
                m.weights_sha256,
                max_weight_bytes,
            )
            .await?;
        if weight.bytes != m.weights_bytes {
            return Err(StoreError::ModelImport);
        }
        Ok(())
    }
    /// Exact durable binding and full physical weight digest. Metadata remains
    /// a declaration, not tensor verification or a runtime compatibility claim.
    pub async fn verify_gguf_revision(
        &self,
        uid: u32,
        model: &str,
        revision: u64,
        max_weight_bytes: u64,
    ) -> Result<ImportedGguf> {
        let imported = self.read_gguf_manifest(uid, model, revision).await?;
        if !self.check_weight_binding(uid, &imported.manifest).await? {
            return Err(StoreError::ModelImport);
        }
        self.check_weight_bytes(uid, &imported.manifest, max_weight_bytes)
            .await?;
        Ok(imported)
    }
    /// Explicit trusted offline repair of a pre-v27 revision. Caller selects
    /// exact manifest digest; nothing is inferred or migrated automatically.
    /// Both physical payloads are rehashed. Does not grant runtime access or
    /// validate tensors. An existing exact binding is an idempotent retry.
    pub async fn bind_legacy_gguf_weights(
        &mut self,
        uid: u32,
        model: &str,
        revision: u64,
        expected_manifest: [u8; 32],
        now: u64,
        max_weight_bytes: u64,
    ) -> Result<ImportedGguf> {
        let imported = self.read_gguf_manifest(uid, model, revision).await?;
        if imported.manifest_ref.hash != expected_manifest {
            return Err(StoreError::ModelImport);
        }
        let m = &imported.manifest;
        let (weight, metadata) = self
            .inspect_verified_cas_blob(
                uid,
                &PreferenceScope::Global,
                &object(&m.weights_ref),
                m.weights_sha256,
                max_weight_bytes,
                |file| {
                    ai_gguf_format::read_metadata(BufReader::new(file), 64 * 1024 * 1024)
                        .map_err(|_| StoreError::ModelImport)
                },
            )
            .await?;
        if weight.bytes != m.weights_bytes || metadata != m.metadata {
            return Err(StoreError::ModelImport);
        }
        if self.check_weight_binding(uid, m).await? {
            return Ok(imported);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        // SQL checks exact live reference, size, scope, revision and ordering.
        // Instance lease and &mut self serialize cooperating offline writes.
        sqlx::query("INSERT INTO model_weight_binding(owner_id,model_id,revision_no,weights_ref,weights_hash,weights_bytes,bound_ms) VALUES(?,?,?,?,?,?,?)")
            .bind(&owner).bind(model).bind(int(revision)?).bind(&m.weights_ref)
            .bind(m.weights_sha256.as_slice()).bind(int(m.weights_bytes)?).bind(int(now)?)
            .execute(&mut *tx).await?;
        tx.commit()
            .await
            .map_err(|_| StoreError::CasMetadataCommitUnknown)?;
        Ok(imported)
    }
    pub async fn set_verified_gguf_tag(
        &mut self,
        uid: u32,
        tag: &str,
        expected: u64,
        target: Option<&ModelTagTarget>,
        now: u64,
        max_weight_bytes: u64,
    ) -> Result<u64> {
        if let Some(t) = target {
            self.verify_gguf_revision(uid, &t.model_id, t.revision, max_weight_bytes)
                .await?;
        }
        self.append_model_tag(uid, tag, expected, target, now).await
    }
    pub async fn resolve_verified_gguf_tag(
        &self,
        uid: u32,
        tag: &str,
        max_weight_bytes: u64,
    ) -> Result<Option<ImportedGguf>> {
        let Some(t) = self
            .current_model_tag(uid, tag)
            .await?
            .and_then(|r| r.target)
        else {
            return Ok(None);
        };
        Ok(Some(
            self.verify_gguf_revision(uid, &t.model_id, t.revision, max_weight_bytes)
                .await?,
        ))
    }
}
