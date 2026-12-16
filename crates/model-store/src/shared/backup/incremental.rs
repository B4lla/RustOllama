//! Differential backup against one verified full base. Complete current
//! database + new blobs; no chain of deltas, no union restore or implicit GC.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

const MAX_RETENTION: usize = 512;
const DAY: u64 = 86_400_000;
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IncrementalPlan {
    pub version: u32,
    pub base_sha256: String,
    pub current: BackupPlan,
    pub added: Vec<Payload>,
    pub reused: Vec<Payload>,
    pub absent_from_current: Vec<Payload>,
    pub stored_bytes: u64,
    pub plan_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct IncrementalReceipt {
    pub plan: IncrementalPlan,
    pub source_retained: bool,
    pub base_required: bool,
    pub routing_reactivated: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub enum RestoreConflict {
    RetiredReferenceMissing {
        scope_sha256: String,
        namespace: String,
        id: String,
    },
    RetiredReferenceChanged {
        scope_sha256: String,
        namespace: String,
        id: String,
    },
    PurgeTombstoneMissing {
        sha256: String,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RestoreReview {
    pub backup_sha256: String,
    pub authority_database_sha256: String,
    pub conflicts: Vec<RestoreConflict>,
    pub known_tombstones_preserved: bool,
    pub authority_is_authenticated: bool,
    pub routing_reactivated: bool,
    pub review_sha256: String,
}
fn delta_hash(p: &IncrementalPlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-cas-differential-v1",
        p.version,
        &p.base_sha256,
        &p.current,
        &p.added,
        &p.reused,
        &p.absent_from_current,
        p.stored_bytes,
    ))?))
}
pub(super) fn derive(
    base: &BackupPlan,
    current: &BackupPlan,
    max_bytes: u64,
) -> Result<IncrementalPlan> {
    validate(base, max_bytes)?;
    validate(current, max_bytes)?;
    if base.source_root_sha256 != current.source_root_sha256
        || base.recorded_ms > current.recorded_ms
        || current.schema_version != SCHEMA_VERSION
    {
        return Err(Error::Stale);
    }
    let old: BTreeMap<_, _> = base.blobs.iter().map(|p| (&p.sha256, p.bytes)).collect();
    let new: BTreeMap<_, _> = current.blobs.iter().map(|p| (&p.sha256, p.bytes)).collect();
    let mut added = Vec::new();
    let mut reused = Vec::new();
    let mut absent = Vec::new();
    for p in &current.blobs {
        match old.get(&p.sha256) {
            Some(n) if *n == p.bytes => reused.push(p.clone()),
            Some(_) => return Err(Error::Integrity),
            None => added.push(p.clone()),
        }
    }
    for p in &base.blobs {
        if !new.contains_key(&p.sha256) {
            absent.push(p.clone());
        }
    }
    let stored_bytes = sum(added.iter().map(|p| p.bytes))?
        .checked_add(current.database.bytes)
        .ok_or(Error::Limit)?;
    let mut p = IncrementalPlan {
        version: 1,
        base_sha256: base.plan_sha256.clone(),
        current: current.clone(),
        added,
        reused,
        absent_from_current: absent,
        stored_bytes,
        plan_sha256: String::new(),
    };
    p.plan_sha256 = delta_hash(&p)?;
    Ok(p)
}
fn delta_receipt(p: IncrementalPlan) -> IncrementalReceipt {
    IncrementalReceipt {
        plan: p,
        source_retained: true,
        base_required: true,
        routing_reactivated: false,
    }
}
pub(super) async fn readonly(path: &Path) -> Result<SqliteConnection> {
    existing(path)?;
    SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(path)
            .read_only(true)
            .create_if_missing(false)
            .foreign_keys(true),
    )
    .await
    .map_err(db)
}
async fn verify_delta(
    root: &Path,
    base: &BackupPlan,
    max_bytes: u64,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<IncrementalPlan> {
    for item in fs::read_dir(root)? {
        let item = item?;
        match item.file_name().to_str().ok_or(Error::UnsafePath)? {
            "shared-cas.lock" | "delta.json" | "index.sqlite" => {
                existing(&item.path())?;
            }
            "blobs" => private_dir(&item.path())?,
            _ => return Err(Error::UnsafePath),
        }
    }
    let path = root.join("delta.json");
    if existing(&path)?.len() > MAX_MANIFEST {
        return Err(Error::Limit);
    }
    let mut raw = Vec::new();
    File::open(path)?
        .take(MAX_MANIFEST + 1)
        .read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_MANIFEST {
        return Err(Error::Limit);
    }
    let plan: IncrementalPlan = serde_json::from_slice(&raw)?;
    if derive(base, &plan.current, max_bytes)? != plan {
        return Err(Error::Integrity);
    }
    verify(&root.join("index.sqlite"), &plan.current.database, |n| {
        progress(0, n)
    })?;
    let mut conn = readonly(&root.join("index.sqlite")).await?;
    quiescent(&mut conn, plan.current.schema_version).await?;
    if registered_blobs(&mut conn).await? != plan.current.blobs {
        return Err(Error::Integrity);
    }
    conn.close().await.map_err(db)?;
    let physical: BTreeMap<_, _> = plan
        .added
        .iter()
        .map(|p| (p.sha256.clone(), p.bytes))
        .collect();
    if disk_blobs(root)? != physical {
        return Err(Error::Integrity);
    }
    for (i, p) in plan.added.iter().enumerate() {
        verify(&blob_path(root, &p.sha256)?, p, |n| progress(i + 1, n))?;
    }
    Ok(plan)
}
pub(super) async fn tombstones(
    authority: &mut SqliteConnection,
    candidate: &mut SqliteConnection,
) -> Result<Vec<RestoreConflict>> {
    let retired: Vec<(String, String, String, String, i64, i64)> = sqlx::query_as(
        "SELECT scope,namespace,id,sha256,created_ms,retired_ms FROM cas_ref
        WHERE retired_ms IS NOT NULL ORDER BY scope,namespace,id LIMIT 16385",
    )
    .fetch_all(&mut *authority)
    .await
    .map_err(db)?;
    if retired.len() > MAX_ROWS as usize {
        return Err(Error::Limit);
    }
    let mut conflicts = Vec::new();
    for (s, ns, id, sha, created, retired_at) in retired {
        let r:Option<(String,i64,Option<i64>)>=sqlx::query_as("SELECT sha256,created_ms,retired_ms FROM cas_ref WHERE scope=? AND namespace=? AND id=?")
            .bind(&s).bind(&ns).bind(&id).fetch_optional(&mut *candidate).await.map_err(db)?;
        let scope_sha256 = digest(s.as_bytes());
        match r {
            None => conflicts.push(RestoreConflict::RetiredReferenceMissing {
                scope_sha256,
                namespace: ns,
                id,
            }),
            Some((h, c, Some(t))) if h == sha && c == created && t == retired_at => {}
            _ => conflicts.push(RestoreConflict::RetiredReferenceChanged {
                scope_sha256,
                namespace: ns,
                id,
            }),
        }
    }
    let purged:Vec<(String,i64)>=sqlx::query_as("SELECT sha256,bytes FROM cas_recovery WHERE kind='retired' AND phase='completed' ORDER BY sha256 LIMIT 16385")
        .fetch_all(&mut *authority).await.map_err(db)?;
    if purged.len() > MAX_ROWS as usize {
        return Err(Error::Limit);
    }
    for (sha, n) in purged {
        let found:i64=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM cas_recovery WHERE sha256=? AND bytes=? AND kind='retired' AND phase='completed')")
            .bind(&sha).bind(n).fetch_one(&mut *candidate).await.map_err(db)?;
        if found == 0 {
            conflicts.push(RestoreConflict::PurgeTombstoneMissing { sha256: sha });
        }
    }
    Ok(conflicts)
}
pub(super) async fn review_restore(
    authority: &mut SharedCas,
    candidate: &Path,
    version: i64,
    backup_sha: &str,
    mut progress: impl FnMut(u64) -> bool,
) -> Result<RestoreReview> {
    require_id(backup_sha)?;
    // Authority may have active jobs/leases but must be a cooperating locked
    // valid root. No claim that it contains all deletions across all nodes.
    schema(&mut authority.conn, SCHEMA_VERSION).await?;
    let dbpath = authority.root.join("index.sqlite");
    let authority_database_sha256 =
        fingerprint(&dbpath, existing(&dbpath)?.len(), &mut progress)?.sha256;
    let mut c = readonly(candidate).await?;
    quiescent(&mut c, version).await?;
    let conflicts = tombstones(&mut authority.conn, &mut c).await?;
    c.close().await.map_err(db)?;
    let review_sha256 = digest(&serde_json::to_vec(&(
        "rust-ai-restore-review-v1",
        backup_sha,
        &authority_database_sha256,
        &conflicts,
    ))?);
    Ok(RestoreReview {
        backup_sha256: backup_sha.into(),
        authority_database_sha256,
        known_tombstones_preserved: conflicts.is_empty(),
        conflicts,
        authority_is_authenticated: false,
        routing_reactivated: false,
        review_sha256,
    })
}
impl SharedCas {
    pub async fn preview_incremental_backup(
        &mut self,
        base: &Path,
        at: u64,
        max_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<IncrementalPlan> {
        let (base, _lock) = lock(base)?;
        separate(&self.root, &base)?;
        let old = verify_locked(&base, max_bytes, &mut progress).await?;
        let current = self.preview_backup(at, max_bytes, progress).await?;
        derive(&old, &current, max_bytes)
    }
    pub async fn export_incremental_backup(
        &mut self,
        base: &Path,
        destination: &Path,
        expected: &IncrementalPlan,
        max_bytes: u64,
        margin: u64,
        confirmed_plaintext: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<IncrementalReceipt> {
        if !confirmed_plaintext {
            return Err(Error::State);
        }
        private_dir(base)?;
        private_dir(destination)?;
        let base = base.canonicalize()?;
        let dst = destination.canonicalize()?;
        separate(&self.root, &base)?;
        separate(&self.root, &dst)?;
        separate(&base, &dst)?;
        let (base, _bl) = lock(&base)?;
        let (dst, _dl) = lock(&dst)?;
        empty_locked(&dst)?;
        let old = verify_locked(&base, max_bytes, &mut progress).await?;
        let current = self
            .preview_backup(expected.current.recorded_ms, max_bytes, &mut progress)
            .await?;
        let fresh = derive(&old, &current, max_bytes)?;
        if &fresh != expected {
            return Err(Error::Stale);
        }
        if fs2::available_space(&dst)?
            < fresh
                .stored_bytes
                .checked_add(MAX_MANIFEST)
                .and_then(|n| n.checked_add(margin))
                .ok_or(Error::Limit)?
        {
            return Err(Error::Quota);
        }
        // Never create a differential backup that omits an already known
        // deletion from its own base. Do not repair divergent histories.
        let mut base_db = readonly(&base.join("index.sqlite")).await?;
        if !tombstones(&mut base_db, &mut self.conn).await?.is_empty() {
            return Err(Error::Stale);
        }
        base_db.close().await.map_err(db)?;
        ensure_dir(&dst.join("blobs"))?;
        copy_exact(
            &self.root.join("index.sqlite"),
            &dst.join("index.sqlite"),
            &fresh.current.database,
            |n| progress(0, n),
        )?;
        for (i, p) in fresh.added.iter().enumerate() {
            copy_exact(
                &blob_path(&self.root, &p.sha256)?,
                &create_blob_dir(&dst, &p.sha256)?,
                p,
                |n| progress(i + 1, n),
            )?;
        }
        #[cfg(unix)]
        File::open(dst.join("blobs"))?.sync_all()?;
        let raw = serde_json::to_vec(&fresh)?;
        if raw.len() as u64 > MAX_MANIFEST {
            return Err(Error::Limit);
        }
        let mut temp = NamedTempFile::new_in(&dst)?;
        temp.write_all(&raw)?;
        publish(temp, &dst.join("delta.json"))?;
        let verified = verify_delta(&dst, &old, max_bytes, |_, _| true).await?;
        if verified != fresh {
            return Err(Error::Integrity);
        }
        Ok(delta_receipt(verified))
    }
    pub async fn verify_incremental_backup(
        base: &Path,
        delta: &Path,
        max_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<IncrementalReceipt> {
        private_dir(base)?;
        private_dir(delta)?;
        let base = base.canonicalize()?;
        let delta = delta.canonicalize()?;
        separate(&base, &delta)?;
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let old = verify_locked(&base, max_bytes, &mut progress).await?;
        let p = verify_delta(&delta, &old, max_bytes, progress).await?;
        let mut a = readonly(&base.join("index.sqlite")).await?;
        let mut b = readonly(&delta.join("index.sqlite")).await?;
        if !tombstones(&mut a, &mut b).await?.is_empty() {
            return Err(Error::Stale);
        }
        a.close().await.map_err(db)?;
        b.close().await.map_err(db)?;
        Ok(delta_receipt(p))
    }
    /// Compare a fully verified backup with a currently selected authority.
    /// Missing tombstones (not just resurrected live refs) fail closed.
    pub async fn preview_full_restore_against(
        &mut self,
        bundle: &Path,
        max_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<RestoreReview> {
        let (root, _l) = lock(bundle)?;
        separate(&self.root, &root)?;
        let p = verify_locked(&root, max_bytes, &mut progress).await?;
        review_restore(
            self,
            &root.join("index.sqlite"),
            p.schema_version,
            &p.plan_sha256,
            |n| progress(0, n),
        )
        .await
    }
    /// Guarded full restore with authority and source locks held through
    /// publication. Legacy archive-only restore is not a product activation.
    pub async fn restore_full_against(
        &mut self,
        bundle: &Path,
        destination: &Path,
        expected: &RestoreReview,
        max_bytes: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.known_tombstones_preserved {
            return Err(Error::State);
        }
        private_dir(bundle)?;
        private_dir(destination)?;
        let src = bundle.canonicalize()?;
        let dst = destination.canonicalize()?;
        separate(&self.root, &src)?;
        separate(&self.root, &dst)?;
        separate(&src, &dst)?;
        let (src, _sl) = lock(&src)?;
        let (dst, dest_lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let p = verify_locked(&src, max_bytes, &mut progress).await?;
        if p.schema_version != SCHEMA_VERSION {
            return Err(Error::Schema);
        }
        let fresh = review_restore(
            self,
            &src.join("index.sqlite"),
            p.schema_version,
            &p.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        if &fresh != expected || !fresh.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        capacity(&dst, &p, margin)?;
        ensure_dir(&dst.join("blobs"))?;
        ensure_dir(&dst.join("staging"))?;
        for (i, b) in p.blobs.iter().enumerate() {
            copy_exact(
                &blob_path(&src, &b.sha256)?,
                &create_blob_dir(&dst, &b.sha256)?,
                b,
                |n| progress(i + 1, n),
            )?;
        }
        #[cfg(unix)]
        {
            File::open(dst.join("blobs"))?.sync_all()?;
            File::open(&dst)?.sync_all()?;
        }
        copy_exact(
            &src.join("index.sqlite"),
            &dst.join("index.sqlite"),
            &p.database,
            |n| progress(0, n),
        )?;
        let mut conn = connect(&dst).await?;
        quiescent(&mut conn, SCHEMA_VERSION).await?;
        if expected_blobs(&mut conn, &dst).await? != p.blobs {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: dest_lock,
            root: dst,
            conn,
        })
    }
    pub async fn preview_incremental_restore_against(
        &mut self,
        base: &Path,
        delta: &Path,
        max_bytes: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<RestoreReview> {
        private_dir(base)?;
        private_dir(delta)?;
        let base = base.canonicalize()?;
        let delta = delta.canonicalize()?;
        separate(&base, &delta)?;
        separate(&self.root, &base)?;
        separate(&self.root, &delta)?;
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let old = verify_locked(&base, max_bytes, &mut progress).await?;
        let p = verify_delta(&delta, &old, max_bytes, &mut progress).await?;
        let mut a = readonly(&base.join("index.sqlite")).await?;
        let mut b = readonly(&delta.join("index.sqlite")).await?;
        if !tombstones(&mut a, &mut b).await?.is_empty() {
            return Err(Error::Stale);
        }
        a.close().await.map_err(db)?;
        b.close().await.map_err(db)?;
        review_restore(
            self,
            &delta.join("index.sqlite"),
            p.current.schema_version,
            &p.plan_sha256,
            |n| progress(0, n),
        )
        .await
    }
    /// Guarded differential restore: retain authority, base, and delta locks
    /// through exact review and publication. Copy current set only, never
    /// resurrect blobs merely because they occur in a prior backup.
    pub async fn restore_incremental_against(
        &mut self,
        base: &Path,
        delta: &Path,
        destination: &Path,
        expected: &RestoreReview,
        max_bytes: u64,
        margin: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<Self> {
        if !confirmed || !expected.known_tombstones_preserved {
            return Err(Error::State);
        }
        private_dir(base)?;
        private_dir(delta)?;
        private_dir(destination)?;
        let base = base.canonicalize()?;
        let delta = delta.canonicalize()?;
        let dst = destination.canonicalize()?;
        for (a, b) in [
            (&self.root, &base),
            (&self.root, &delta),
            (&self.root, &dst),
            (&base, &delta),
            (&base, &dst),
            (&delta, &dst),
        ] {
            separate(a, b)?;
        }
        let (base, _bl) = lock(&base)?;
        let (delta, _dl) = lock(&delta)?;
        let (dst, dest_lock) = lock(&dst)?;
        empty_locked(&dst)?;
        let old = verify_locked(&base, max_bytes, &mut progress).await?;
        let p = verify_delta(&delta, &old, max_bytes, &mut progress).await?;
        let mut a = readonly(&base.join("index.sqlite")).await?;
        let mut b = readonly(&delta.join("index.sqlite")).await?;
        if !tombstones(&mut a, &mut b).await?.is_empty() {
            return Err(Error::Stale);
        }
        a.close().await.map_err(db)?;
        b.close().await.map_err(db)?;
        let fresh = review_restore(
            self,
            &delta.join("index.sqlite"),
            p.current.schema_version,
            &p.plan_sha256,
            |n| progress(0, n),
        )
        .await?;
        if &fresh != expected || !fresh.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        capacity(&dst, &p.current, margin)?;
        ensure_dir(&dst.join("blobs"))?;
        ensure_dir(&dst.join("staging"))?;
        let added: BTreeSet<_> = p.added.iter().map(|b| &b.sha256).collect();
        for (i, b) in p.current.blobs.iter().enumerate() {
            let from = if added.contains(&b.sha256) {
                &delta
            } else {
                &base
            };
            copy_exact(
                &blob_path(from, &b.sha256)?,
                &create_blob_dir(&dst, &b.sha256)?,
                b,
                |n| progress(i + 1, n),
            )?;
        }
        #[cfg(unix)]
        {
            File::open(dst.join("blobs"))?.sync_all()?;
            File::open(&dst)?.sync_all()?;
        }
        copy_exact(
            &delta.join("index.sqlite"),
            &dst.join("index.sqlite"),
            &p.current.database,
            |n| progress(0, n),
        )?;
        let mut conn = connect(&dst).await?;
        quiescent(&mut conn, SCHEMA_VERSION).await?;
        if expected_blobs(&mut conn, &dst).await? != p.current.blobs {
            return Err(Error::Integrity);
        }
        Ok(Self {
            _lock: dest_lock,
            root: dst,
            conn,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RetentionEntry {
    pub backup_sha256: String,
    pub source_root_sha256: String,
    pub recorded_ms: u64,
    pub base_sha256: Option<String>,
    pub manually_protected: bool,
}
impl RetentionEntry {
    pub fn from_full(p: &BackupPlan, manually_protected: bool) -> Result<Self> {
        validate(p, u64::MAX)?;
        Ok(Self {
            backup_sha256: p.plan_sha256.clone(),
            source_root_sha256: p.source_root_sha256.clone(),
            recorded_ms: p.recorded_ms,
            base_sha256: None,
            manually_protected,
        })
    }
    pub fn from_incremental(p: &IncrementalPlan, manually_protected: bool) -> Result<Self> {
        validate(&p.current, u64::MAX)?;
        require_id(&p.base_sha256)?;
        if p.plan_sha256 != delta_hash(p)? {
            return Err(Error::Integrity);
        }
        Ok(Self {
            backup_sha256: p.plan_sha256.clone(),
            source_root_sha256: p.current.source_root_sha256.clone(),
            recorded_ms: p.current.recorded_ms,
            base_sha256: Some(p.base_sha256.clone()),
            manually_protected,
        })
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetentionPlan {
    pub keep: Vec<String>,
    pub candidates: Vec<String>,
    pub dependency_protected: Vec<String>,
    pub review_sha256: String,
    pub deletion_authorized: bool,
}
/// Pure proposal from host-reviewed inventory, latest seven distinct UTC
/// days and four distinct UTC Monday weeks, plus manual holds and all bases
/// of retained deltas. No filesystem operation, no inferred verified state.
pub fn retention_preview(entries: &[RetentionEntry], now: u64) -> Result<RetentionPlan> {
    if entries.is_empty() || entries.len() > MAX_RETENTION {
        return Err(Error::Limit);
    }
    let mut by_id = BTreeMap::new();
    let root = &entries[0].source_root_sha256;
    require_id(root)?;
    for e in entries {
        require_id(&e.backup_sha256)?;
        if &e.source_root_sha256 != root
            || e.recorded_ms > now
            || by_id.insert(e.backup_sha256.clone(), e).is_some()
        {
            return Err(Error::Stale);
        }
    }
    for e in entries {
        if let Some(b) = &e.base_sha256 {
            let base = by_id.get(b).ok_or(Error::Missing)?;
            if base.base_sha256.is_some()
                || base.recorded_ms > e.recorded_ms
                || b == &e.backup_sha256
            {
                return Err(Error::Integrity);
            }
        }
    }
    let mut sorted: Vec<_> = entries.iter().collect();
    sorted.sort_by(|a, b| {
        b.recorded_ms
            .cmp(&a.recorded_ms)
            .then_with(|| a.backup_sha256.cmp(&b.backup_sha256))
    });
    let mut days = BTreeSet::new();
    let mut weeks = BTreeSet::new();
    let mut keep = BTreeSet::new();
    for e in sorted {
        let day = e.recorded_ms / DAY;
        let week = (day + 3) / 7;
        let daily = days.len() < 7 && days.insert(day);
        let weekly = weeks.len() < 4 && weeks.insert(week);
        if daily || weekly || e.manually_protected {
            keep.insert(e.backup_sha256.clone());
        }
    }
    let dependencies: Vec<_> = keep
        .iter()
        .filter_map(|id| by_id.get(id).and_then(|e| e.base_sha256.clone()))
        .collect();
    let mut dependency_protected = BTreeSet::new();
    for d in dependencies {
        if keep.insert(d.clone()) {
            dependency_protected.insert(d);
        }
    }
    let candidates: Vec<_> = by_id
        .keys()
        .filter(|id| !keep.contains(*id))
        .cloned()
        .collect();
    let keep: Vec<_> = keep.into_iter().collect();
    let dependency_protected: Vec<_> = dependency_protected.into_iter().collect();
    let review_sha256 = digest(&serde_json::to_vec(&(
        "rust-ai-backup-retention-v1",
        now,
        &by_id,
        &keep,
        &candidates,
        &dependency_protected,
    ))?);
    Ok(RetentionPlan {
        keep,
        candidates,
        dependency_protected,
        review_sha256,
        deletion_authorized: false,
    })
}
