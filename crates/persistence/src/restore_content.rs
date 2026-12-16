//! Compare two trusted local instances; never read payloads or apply changes.
use crate::{Instance, MAX_RESTORE_AUDIT_ROWS, Result, StoreError, storage::integrity_on};
use sqlx::Row;
use std::collections::BTreeMap;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct RestoreContentAudit {
    pub missing_suppressions: usize,
    pub resurrected: usize,
    pub changed: usize,
    pub candidate_only: usize,
    pub authority_only_live: usize,
}

impl RestoreContentAudit {
    pub fn metadata_clear(&self) -> bool {
        *self == Self::default()
    }

    pub fn restore_authorized(&self) -> bool {
        false
    }
}

type Identity = (i64, String, String, String);

#[derive(PartialEq, Eq)]
struct Content {
    created_ms: i64,
    terminal_ms: Option<i64>,
    scope_live: bool,
    payload: Option<([u8; 32], i64)>,
    pinned: i64,
    related_ref: String,
    media_kind: String,
}

impl Content {
    fn suppressed(&self) -> bool {
        self.terminal_ms.is_some() || !self.scope_live
    }
}

async fn inventory(
    instance: &mut Instance,
    uid: u32,
) -> Result<(String, BTreeMap<Identity, Content>)> {
    let mut tx = instance.pool.begin().await?;
    let schema: i64 = sqlx::query_scalar("PRAGMA user_version")
        .fetch_one(&mut *tx)
        .await?;
    if schema != crate::storage::SCHEMA {
        return Err(StoreError::UnsupportedSchema(schema));
    }
    crate::backup_inventory::verify_inventory(&mut tx, schema).await?;
    integrity_on(&mut tx).await?;
    let owner: String =
        sqlx::query_scalar("SELECT owner_id FROM local_owner WHERE singleton=1 AND linux_uid=?")
            .bind(i64::from(uid))
            .fetch_optional(&mut *tx)
            .await?
            .ok_or(StoreError::RestoreAuditUnavailable)?;
    ai_domain::OwnerId::parse(&owner).map_err(|_| StoreError::Integrity)?;
    let rows = sqlx::query(include_str!("../queries/restore_content_inventory.sql"))
        .bind((MAX_RESTORE_AUDIT_ROWS + 1) as i64)
        .fetch_all(&mut *tx)
        .await?;
    if rows.len() > MAX_RESTORE_AUDIT_ROWS {
        return Err(StoreError::RestoreAuditUnavailable);
    }
    let mut result = BTreeMap::new();
    for row in rows {
        if row.try_get::<String, _>("owner_id")? != owner {
            return Err(StoreError::RestoreAuditUnavailable);
        }
        let kind: i64 = row.try_get("scope_kind")?;
        let scope: String = row.try_get("scope_id")?;
        let namespace: String = row.try_get("namespace")?;
        let id: String = row.try_get("object_id")?;
        let created_ms: i64 = row.try_get("created_ms")?;
        let terminal_ms: Option<i64> = row.try_get("terminal_ms")?;
        let live: Option<i64> = row.try_get("scope_live")?;
        let is_attachment = namespace == "attachment-record";
        let hash: Option<Vec<u8>> = row.try_get("hash")?;
        let bytes: Option<i64> = row.try_get("bytes")?;
        let payload = match (hash, bytes) {
            (Some(h), Some(n)) if n >= 0 && (is_attachment || terminal_ms.is_none()) => {
                let h: [u8; 32] = h.try_into().map_err(|_| StoreError::Integrity)?;
                Some((h, n))
            }
            (None, None) if !is_attachment && terminal_ms.is_some() => None,
            _ => return Err(StoreError::Integrity),
        };
        let pinned = row.try_get("pinned")?;
        let related_ref: String = row.try_get("related_ref")?;
        let media_kind: String = row.try_get("media_kind")?;
        if !(0..=3).contains(&kind)
            || !crate::cas_metadata::valid_id(&scope)
            || !crate::cas_metadata::valid_id(&id)
            || !matches!(
                namespace.as_str(),
                "model" | "attachment" | "revision" | "artifact" | "attachment-record"
            )
            || created_ms < 0
            || terminal_ms.is_some_and(|n| n < created_ms)
            || !matches!(live, Some(0 | 1))
            || !matches!(pinned, 0 | 1)
            || (is_attachment
                && (!crate::cas_metadata::valid_id(&related_ref) || media_kind.len() > 32))
        {
            return Err(StoreError::Integrity);
        }
        let content = Content {
            created_ms,
            terminal_ms,
            scope_live: live == Some(1),
            payload,
            pinned,
            related_ref,
            media_kind,
        };
        if result
            .insert((kind, scope, namespace, id), content)
            .is_some()
        {
            return Err(StoreError::Integrity);
        }
    }
    tx.commit().await?;
    Ok((owner, result))
}

impl Instance {
    /// Compare complete bounded CAS-reference and attachment-record inventories.
    /// Both instances already hold their own cooperative directory leases.
    /// Does not authenticate lineage, read blobs, or authorize restore.
    pub async fn audit_restore_content(
        &mut self,
        candidate: &mut Instance,
        uid: u32,
    ) -> Result<RestoreContentAudit> {
        let (owner, current) = inventory(self, uid).await?;
        let (candidate_owner, staged) = inventory(candidate, uid).await?;
        if owner != candidate_owner {
            return Err(StoreError::RestoreAuditUnavailable);
        }
        let mut report = RestoreContentAudit::default();
        for (key, authoritative) in &current {
            match staged.get(key) {
                None if authoritative.suppressed() => report.missing_suppressions += 1,
                None => report.authority_only_live += 1,
                Some(other) if authoritative.suppressed() && !other.suppressed() => {
                    report.resurrected += 1
                }
                Some(other) if authoritative != other => report.changed += 1,
                Some(_) => (),
            }
        }
        report.candidate_only = staged
            .keys()
            .filter(|key| !current.contains_key(*key))
            .count();
        Ok(report)
    }
}
