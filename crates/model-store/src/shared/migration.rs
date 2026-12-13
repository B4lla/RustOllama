//! Copy-only migration from the locked legacy lab. Preserve exact manifest,
//! tag and reference journal bytes as artifacts; model bytes remain separate.
//! No activation, tag replay, lease transfer, removal or implicit cutover.
use super::{
    Error, Limits, MAX_ROWS, Namespace, Payload, Receipt, RefKey, Result, Scope, SharedCas, Store,
    digest, existing, require_id,
};
use serde::Serialize;
use std::{
    collections::BTreeSet,
    fs::{self, File},
    io,
    path::PathBuf,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationItem {
    pub key: RefKey,
    pub payload: Payload,
    pub source_name: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationPlan {
    pub legacy_head: crate::catalog::ReferenceHead,
    pub items: Vec<MigrationItem>,
    pub plan_sha256: String,
    pub omitted_orphan_blobs: u64,
    pub omitted_staging_bytes: u64,
    pub source_retained: bool,
    pub cutover_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationReport {
    pub plan_sha256: String,
    pub plan_artifact: RefKey,
    pub copied: usize,
    pub already_registered: usize,
    pub source_retained: bool,
    pub cutover_authorized: bool,
}
fn record_item(key: RefKey, name: String, path: &std::path::Path) -> Result<MigrationItem> {
    let data = crate::read_record(path)?;
    Ok(MigrationItem {
        key,
        payload: Payload {
            sha256: digest(&data),
            bytes: data.len() as u64,
        },
        source_name: name,
    })
}
fn files(source: &Store, dir: &str) -> Result<Vec<String>> {
    let mut names = Vec::new();
    for e in fs::read_dir(source.root.join(dir))? {
        if names.len() >= crate::catalog::MAX_INVENTORY {
            return Err(Error::Limit);
        }
        let e = e?;
        existing(&e.path())?;
        names.push(e.file_name().into_string().map_err(|_| Error::Integrity)?);
    }
    names.sort_unstable();
    Ok(names)
}
impl Store {
    /// Semantic preview bound to the reviewed byte-copy plan. The caller may
    /// inspect current tags, rollback lineage, pins and holds; no authority
    /// or lease transfer. No target state is modified.
    pub fn semantic_migration_preview(
        &self,
        plan: &MigrationPlan,
    ) -> Result<crate::catalog::ReferenceSnapshot> {
        if &self.shared_migration_plan()? != plan {
            return Err(Error::Stale);
        }
        let snapshot = self.reference_snapshot()?;
        if snapshot.head != plan.legacy_head {
            return Err(Error::Stale);
        }
        for manifest in &snapshot.retained {
            if !plan
                .items
                .iter()
                .any(|i| i.key.namespace == Namespace::Model && i.key.id == *manifest)
            {
                return Err(Error::Integrity);
            }
        }
        Ok(snapshot)
    }
    pub fn shared_migration_plan(&self) -> Result<MigrationPlan> {
        let inv = self.inventory()?;
        if !inv.missing_or_mismatched_manifests.is_empty() {
            return Err(Error::Integrity);
        }
        let mut items = Vec::new();
        for id in self.list(crate::catalog::MAX_INVENTORY)? {
            let m = self.inspect(&id)?;
            items.push(MigrationItem {
                key: RefKey {
                    namespace: Namespace::Model,
                    id: id.clone(),
                },
                payload: Payload {
                    sha256: m.blob_sha256.clone(),
                    bytes: m.bytes,
                },
                source_name: format!("blobs/{}", m.blob_sha256),
            });
            let p = self.root.join("manifests").join(&id);
            items.push(record_item(
                RefKey {
                    namespace: Namespace::Artifact,
                    id: format!("manifest-{id}"),
                },
                format!("manifests/{id}"),
                &p,
            )?);
        }
        for dir in ["tags", "references"] {
            for name in files(self, dir)? {
                // Inventory already validates names and journal semantics.
                let path = self.root.join(dir).join(&name);
                let key = RefKey {
                    namespace: Namespace::Artifact,
                    id: format!("legacy-{}", digest(format!("{dir}/{name}").as_bytes())),
                };
                items.push(record_item(key, format!("{dir}/{name}"), &path)?);
            }
        }
        if items.len() >= MAX_ROWS as usize {
            return Err(Error::Limit);
        }
        let head = inv.head;
        let omitted = inv.blobs.iter().filter(|b| b.manifest_count == 0).count() as u64;
        let hash = digest(&serde_json::to_vec(&(
            "rust-ai-cas-migrate-v1",
            &head,
            &items,
            omitted,
            inv.staging_bytes,
        ))?);
        Ok(MigrationPlan {
            legacy_head: head,
            items,
            plan_sha256: hash,
            omitted_orphan_blobs: omitted,
            omitted_staging_bytes: inv.staging_bytes,
            source_retained: true,
            cutover_authorized: false,
        })
    }
    /// One item at a time; each reference committed atomically. An interrupted
    /// copy is resumed with the same plan, verified by exact payload and key.
    /// Scope is selected explicitly by trusted host (legacy has no owner).
    pub async fn migrate_shared(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        created_ms: u64,
        limits: Limits,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<MigrationReport> {
        if !confirmed {
            return Err(Error::State);
        }
        scope.key()?;
        if self.root.starts_with(&dst.root) || dst.root.starts_with(&self.root) {
            return Err(Error::UnsafePath);
        }
        let fresh = self.shared_migration_plan()?;
        if &fresh != plan {
            return Err(Error::Stale);
        }
        // Archive the exact reviewed mapping after the data items. If the
        // last write fails, retry with the same plan and timestamp. The
        // mapping preserves source names (including old tag names).
        let plan_bytes = serde_json::to_vec(&fresh)?;
        let plan_key = RefKey {
            namespace: Namespace::Artifact,
            id: format!("migration-{}", fresh.plan_sha256),
        };
        let plan_payload = Payload {
            sha256: digest(&plan_bytes),
            bytes: plan_bytes.len() as u64,
        };
        if plan_payload.bytes > limits.max_blob_bytes {
            return Err(Error::Quota);
        }
        let mut copied = 0;
        let mut already = 0;
        for (index, item) in fresh.items.iter().enumerate() {
            // Only paths rebuilt from the fresh validated inventory, never
            // from the supplied plan alone. No arbitrary path in public API.
            let (dir, name) = item.source_name.split_once('/').ok_or(Error::Integrity)?;
            let path: PathBuf = match dir {
                "blobs" | "manifests" => {
                    require_id(name)?;
                    self.root.join(dir).join(name)
                }
                "tags" | "references" => self.root.join(dir).join(name),
                _ => return Err(Error::Integrity),
            };
            if existing(&path)?.len() != item.payload.bytes {
                return Err(Error::Integrity);
            }
            let Receipt {
                already_registered, ..
            } = dst
                .put(
                    scope,
                    &item.key,
                    &item.payload,
                    created_ms,
                    limits,
                    File::open(path)?,
                    |n| progress(index, n),
                )
                .await?;
            if already_registered {
                already += 1;
            } else {
                copied += 1;
            }
        }
        dst.put(
            scope,
            &plan_key,
            &plan_payload,
            created_ms,
            limits,
            plan_bytes.as_slice(),
            |n| progress(fresh.items.len(), n),
        )
        .await?;
        Ok(MigrationReport {
            plan_sha256: plan.plan_sha256.clone(),
            plan_artifact: plan_key,
            copied,
            already_registered: already,
            source_retained: true,
            cutover_authorized: false,
        })
    }
}

/// Evidence of exact-scope byte verification and semantic archive, not an
/// authentication token, physical lease or cutover permission.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct MigrationVerification {
    pub plan_sha256: String,
    pub scope_sha256: String,
    pub semantic_artifact: RefKey,
    pub semantic_payload: Payload,
    pub checked_references: usize,
    pub distinct_blobs: usize,
    pub verified_bytes: u64,
    pub source_retained: bool,
    pub cutover_authorized: bool,
}
fn migration_artifact(plan: &MigrationPlan) -> Result<(RefKey, Payload)> {
    let bytes = serde_json::to_vec(plan)?;
    Ok((
        RefKey {
            namespace: Namespace::Artifact,
            id: format!("migration-{}", plan.plan_sha256),
        },
        Payload {
            sha256: digest(&bytes),
            bytes: bytes.len() as u64,
        },
    ))
}
async fn verify_migrated_ref(
    dst: &mut SharedCas,
    scope: &Scope,
    key: &RefKey,
    payload: &Payload,
    created_ms: u64,
    seen: &mut BTreeSet<String>,
    index: usize,
    progress: &mut impl FnMut(usize, u64) -> bool,
) -> Result<u64> {
    let reference = dst.reference(scope, key).await?;
    if reference.retired_ms.is_some()
        || reference.payload != *payload
        || reference.created_ms != created_ms
    {
        return Err(Error::Stale);
    }
    dst.require_recovery_idle(&payload.sha256).await?;
    if !progress(index, 0) {
        return Err(Error::Cancelled);
    }
    // Check every logical reference; stream each distinct physical blob once.
    // The exclusive cooperative root lock remains held throughout.
    if seen.contains(&payload.sha256) {
        return Ok(0);
    }
    let path = dst.path(&payload.sha256)?;
    if existing(&path)?.len() != payload.bytes {
        return Err(Error::Integrity);
    }
    let (n, hash) = super::copy_hash(File::open(path)?, io::sink(), payload.bytes, |n| {
        progress(index, n)
    })?;
    if n != payload.bytes || hash != payload.sha256 {
        return Err(Error::Integrity);
    }
    seen.insert(hash);
    Ok(n)
}
impl Store {
    /// Verify the byte-copy plan and all its target references, including the
    /// archived plan, before deriving a deterministic semantic archive.
    async fn review_migration(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        created_ms: u64,
        progress: &mut impl FnMut(usize, u64) -> bool,
    ) -> Result<(MigrationVerification, Vec<u8>, BTreeSet<String>)> {
        if self.root.starts_with(&dst.root) || dst.root.starts_with(&self.root) {
            return Err(Error::UnsafePath);
        }
        let scope_sha256 = digest(scope.key()?.as_bytes());
        let snapshot = self.semantic_migration_preview(plan)?;
        let (plan_key, plan_payload) = migration_artifact(plan)?;
        let mut seen = BTreeSet::new();
        let mut verified_bytes = 0u64;
        for (index, item) in plan.items.iter().enumerate() {
            let n = verify_migrated_ref(
                dst,
                scope,
                &item.key,
                &item.payload,
                created_ms,
                &mut seen,
                index,
                progress,
            )
            .await?;
            verified_bytes = verified_bytes.checked_add(n).ok_or(Error::Limit)?;
        }
        let n = verify_migrated_ref(
            dst,
            scope,
            &plan_key,
            &plan_payload,
            created_ms,
            &mut seen,
            plan.items.len(),
            progress,
        )
        .await?;
        verified_bytes = verified_bytes.checked_add(n).ok_or(Error::Limit)?;
        // Canonical BTreeMap/BTreeSet ordering is inherited from the verified
        // legacy replay. This archive preserves history; it activates nothing.
        let bytes = serde_json::to_vec(&(
            "rust-ai-cas-migration-semantics-v1",
            &plan.plan_sha256,
            &scope_sha256,
            created_ms,
            &snapshot,
        ))?;
        let semantic_payload = Payload {
            sha256: digest(&bytes),
            bytes: bytes.len() as u64,
        };
        let semantic_artifact = RefKey {
            namespace: Namespace::Artifact,
            id: format!("migration-semantics-{}", plan.plan_sha256),
        };
        let report = MigrationVerification {
            plan_sha256: plan.plan_sha256.clone(),
            scope_sha256,
            semantic_artifact,
            semantic_payload,
            checked_references: plan.items.len() + 1,
            distinct_blobs: seen.len(),
            verified_bytes,
            source_retained: true,
            cutover_authorized: false,
        };
        Ok((report, bytes, seen))
    }
    /// Explicit, restartable archive of the verified tag lineage, pins, holds
    /// and retained manifest set. No legacy data is altered, no tags activated.
    pub async fn archive_shared_semantics(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        created_ms: u64,
        limits: Limits,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<MigrationVerification> {
        if !confirmed {
            return Err(Error::State);
        }
        let (report, bytes, _) = self
            .review_migration(dst, scope, plan, created_ms, &mut progress)
            .await?;
        dst.put(
            scope,
            &report.semantic_artifact,
            &report.semantic_payload,
            created_ms,
            limits,
            bytes.as_slice(),
            |n| progress(plan.items.len() + 1, n),
        )
        .await?;
        // Do not return an observation based solely on a successful put.
        self.verify_shared_migration(dst, scope, plan, created_ms, progress)
            .await
    }
    /// Read-only revalidation of the entire copy and semantic archive.
    /// Missing, retired, changed or quarantined references fail closed.
    pub async fn verify_shared_migration(
        &self,
        dst: &mut SharedCas,
        scope: &Scope,
        plan: &MigrationPlan,
        created_ms: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<MigrationVerification> {
        let (mut report, _, mut seen) = self
            .review_migration(dst, scope, plan, created_ms, &mut progress)
            .await?;
        let n = verify_migrated_ref(
            dst,
            scope,
            &report.semantic_artifact,
            &report.semantic_payload,
            created_ms,
            &mut seen,
            plan.items.len() + 1,
            &mut progress,
        )
        .await?;
        report.checked_references += 1;
        report.distinct_blobs = seen.len();
        report.verified_bytes = report.verified_bytes.checked_add(n).ok_or(Error::Limit)?;
        Ok(report)
    }
}
