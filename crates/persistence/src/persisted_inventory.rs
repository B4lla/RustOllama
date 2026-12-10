//! Bounded SQLite views of previously saved references, not filesystem scans.
use crate::cas_metadata::{decode_hash, valid_id};
use crate::scheduled_jobs::{int, owner, uint};
use crate::{AttachmentMedia, Instance, PreferenceScope, Result, ScheduleArtifact, StoreError};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledModelCursor {
    pub id: String,
    pub revision: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledModelReference {
    pub key: InstalledModelCursor,
    pub manifest: ScheduleArtifact,
    pub weights: ScheduleArtifact,
    pub weights_bytes: u64,
    pub bound_ms: u64,
}
pub struct InstalledModelPage {
    pub records: Vec<InstalledModelReference>,
    pub next: Option<InstalledModelCursor>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedAttachmentReference {
    pub id: String,
    pub media: AttachmentMedia,
    pub bytes: u64,
    pub created_ms: u64,
    pub revoked_ms: Option<u64>,
    /// Revoked entries retain their history; the reference cannot grant access.
    pub content: ScheduleArtifact,
}
pub struct SavedAttachmentPage {
    pub records: Vec<SavedAttachmentReference>,
    pub next: Option<String>,
}

fn artifact(id: String, hash: Vec<u8>) -> Result<ScheduleArtifact> {
    if !valid_id(&id) {
        return Err(StoreError::Integrity);
    }
    Ok(ScheduleArtifact {
        id,
        hash: decode_hash(hash)?,
    })
}

type ModelRow = (String, i64, String, Vec<u8>, String, Vec<u8>, i64, i64);
type AttachmentRow = (String, String, i64, i64, Option<i64>, String, Vec<u8>);

impl Instance {
    /// Includes only revisions with a recorded exact weight binding; disk verification
    /// and runtime eligibility still require the existing dedicated checks.
    pub async fn list_installed_model_references(
        &self,
        uid: u32,
        after: Option<&InstalledModelCursor>,
        limit: u32,
    ) -> Result<InstalledModelPage> {
        if !(1..=16).contains(&limit)
            || after.is_some_and(|cursor| !valid_id(&cursor.id) || cursor.revision == 0)
        {
            return Err(StoreError::InvalidCatalogPage);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, &PreferenceScope::Global).await?;
        let rows: Vec<ModelRow> =
            sqlx::query_as(include_str!("../queries/installed_model_inventory.sql"))
                .bind(owner)
                .bind(after.map_or("", |cursor| cursor.id.as_str()))
                .bind(int(after.map_or(0, |cursor| cursor.revision))?)
                .bind(i64::from(limit) + 1)
                .fetch_all(&mut *tx)
                .await?;
        let mut records = Vec::with_capacity(rows.len());
        for (id, revision, manifest, manifest_hash, weights, weights_hash, bytes, bound) in rows {
            if !valid_id(&id) || revision <= 0 || bytes < 25 || manifest == weights {
                return Err(StoreError::Integrity);
            }
            records.push(InstalledModelReference {
                key: InstalledModelCursor {
                    id,
                    revision: uint(revision)?,
                },
                manifest: artifact(manifest, manifest_hash)?,
                weights: artifact(weights, weights_hash)?,
                weights_bytes: uint(bytes)?,
                bound_ms: uint(bound)?,
            });
        }
        let next = if records.len() > limit as usize {
            records.pop();
            records.last().map(|record| record.key.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(InstalledModelPage { records, next })
    }

    /// Lists only the exact live scope, never inherited or sibling attachments.
    pub async fn list_saved_attachment_references(
        &self,
        uid: u32,
        scope: &PreferenceScope,
        after: Option<&str>,
        limit: u32,
    ) -> Result<SavedAttachmentPage> {
        if matches!(scope, PreferenceScope::Global) {
            return Err(StoreError::InvalidScope);
        }
        if !(1..=16).contains(&limit) || after.is_some_and(|id| !valid_id(id)) {
            return Err(StoreError::InvalidCatalogPage);
        }
        let mut tx = self.pool.begin().await?;
        let owner = owner(&mut tx, uid, scope).await?;
        let (kind, id) = scope.parts();
        let rows: Vec<AttachmentRow> = sqlx::query_as(include_str!(
            "../queries/attachment_reference_inventory.sql"
        ))
        .bind(owner)
        .bind(kind)
        .bind(id)
        .bind(after.unwrap_or(""))
        .bind(i64::from(limit) + 1)
        .fetch_all(&mut *tx)
        .await?;
        let mut records = Vec::with_capacity(rows.len());
        for (id, media, bytes, created, revoked, object, hash) in rows {
            if !valid_id(&id) || revoked.is_some_and(|time| time < created) {
                return Err(StoreError::Integrity);
            }
            records.push(SavedAttachmentReference {
                id,
                media: AttachmentMedia::parse(&media)?,
                bytes: uint(bytes)?,
                created_ms: uint(created)?,
                revoked_ms: revoked.map(uint).transpose()?,
                content: artifact(object, hash)?,
            });
        }
        let next = if records.len() > limit as usize {
            records.pop();
            records.last().map(|record| record.id.clone())
        } else {
            None
        };
        tx.commit().await?;
        Ok(SavedAttachmentPage { records, next })
    }
}
