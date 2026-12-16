//! Explicit irreversible local purge of an already archived encrypted
//! bundle. Intent precedes unlink, receipt follows absence. Never removes
//! a base with a surviving dependent, or a file not in the exact inventory.
//! Cooperating parent/manager/journal locks, not a sandbox or secure erase.
use super::*;
const MAX_FILES: usize = 128;
const MAX_PURGES: usize = 4096;
const LOCK: &str = "shared-cas.lock";
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgePlan {
    pub policy_sha256: String,
    pub source_root_sha256: String,
    pub journal_head: Option<String>,
    pub review_sha256: String,
    pub reviewed_ms: u64,
    pub run_id: String,
    pub bundle_id: String,
    pub logical_sha256: String,
    pub files: Vec<PurgeFile>,
    pub total_bytes: u64,
    pub plan_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PurgeReceipt {
    pub run_id: String,
    pub plan_sha256: String,
    pub completed_ms: u64,
    pub receipt_sha256: String,
    pub secure_erasure_claimed: bool,
}
pub(super) struct State {
    pub plan: PurgePlan,
    pub receipt: Option<PurgeReceipt>,
}
fn name(run: &str, done: bool) -> Result<String> {
    require_id(run)?;
    Ok(format!(
        "{}-{run}.json",
        if done { "purged" } else { "purge" }
    ))
}
pub(super) fn record_name(n: &str) -> bool {
    (n.starts_with("purge-") || n.starts_with("purged-")) && n.ends_with(".json")
}
fn allowed(n: &str) -> bool {
    matches!(n, "manifest.enc" | "delta.enc")
        || n.strip_prefix("object-")
            .and_then(|s| s.strip_suffix(".enc"))
            .is_some_and(|s| s.len() == 5 && s.bytes().all(|b| b.is_ascii_digit()))
}
fn hash(p: &PurgePlan) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-backup-purge-v1",
        &p.policy_sha256,
        &p.source_root_sha256,
        &p.journal_head,
        &p.review_sha256,
        p.reviewed_ms,
        &p.run_id,
        &p.bundle_id,
        &p.logical_sha256,
        &p.files,
        p.total_bytes,
    ))?))
}
fn receipt_hash(r: &PurgeReceipt) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-backup-purge-receipt-v1",
        &r.run_id,
        &r.plan_sha256,
        r.completed_ms,
        r.secure_erasure_claimed,
    ))?))
}
fn validate(p: &PurgePlan) -> Result<()> {
    for h in [
        &p.policy_sha256,
        &p.source_root_sha256,
        &p.review_sha256,
        &p.run_id,
        &p.bundle_id,
        &p.logical_sha256,
    ] {
        require_id(h)?;
    }
    require_id(p.journal_head.as_deref().ok_or(Error::Integrity)?)?;
    if p.files.is_empty()
        || p.files.len() > MAX_FILES
        || p.files.windows(2).any(|w| w[0].name >= w[1].name)
    {
        return Err(Error::Limit);
    }
    let mut total = 0_u64;
    let manifests = p
        .files
        .iter()
        .filter(|x| matches!(x.name.as_str(), "manifest.enc" | "delta.enc"))
        .count();
    if manifests != 1 {
        return Err(Error::Integrity);
    }
    for file in &p.files {
        if !allowed(&file.name) || file.bytes == 0 {
            return Err(Error::Integrity);
        }
        require_id(&file.sha256)?;
        total = total.checked_add(file.bytes).ok_or(Error::Limit)?;
    }
    if total != p.total_bytes || p.plan_sha256 != hash(p)? {
        return Err(Error::Integrity);
    }
    Ok(())
}
pub(super) fn records(m: &BackupManager) -> Result<BTreeMap<String, State>> {
    let mut plans = BTreeMap::new();
    let mut done = BTreeMap::new();
    for x in fs::read_dir(&m.root)? {
        let x = x?;
        let n = x.file_name().into_string().map_err(|_| Error::UnsafePath)?;
        if !record_name(&n) {
            continue;
        }
        if n.starts_with("purged-") {
            if done.len() >= MAX_PURGES {
                return Err(Error::Limit);
            }
            let r: PurgeReceipt = read(&x.path())?;
            if n != name(&r.run_id, true)?
                || r.secure_erasure_claimed
                || r.receipt_sha256 != receipt_hash(&r)?
                || done.insert(r.run_id.clone(), r).is_some()
            {
                return Err(Error::Integrity);
            }
        } else {
            if plans.len() >= MAX_PURGES {
                return Err(Error::Limit);
            }
            let p: PurgePlan = read(&x.path())?;
            validate(&p)?;
            if n != name(&p.run_id, false)? || plans.insert(p.run_id.clone(), p).is_some() {
                return Err(Error::Integrity);
            }
        }
    }
    let mut states = BTreeMap::new();
    for (id, p) in plans {
        let receipt = done.remove(&id);
        if receipt
            .as_ref()
            .is_some_and(|r| r.plan_sha256 != p.plan_sha256 || r.completed_ms < p.reviewed_ms)
        {
            return Err(Error::Integrity);
        }
        states.insert(id, State { plan: p, receipt });
    }
    if !done.is_empty() {
        return Err(Error::Integrity);
    }
    Ok(states)
}
fn run_matches(p: &PurgePlan, r: &BackupRun) -> Result<()> {
    if p.run_id != r.run_id
        || p.source_root_sha256 != r.source_root_sha256
        || !matches!(&r.state,BackupRunState::Verified{bundle_id,logical_sha256,..} if bundle_id==&p.bundle_id&&logical_sha256==&p.logical_sha256)
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
pub(super) fn validate_completed(s: &State, r: &BackupRun, parent: &Path) -> Result<()> {
    run_matches(&s.plan, r)?;
    if s.receipt.is_none()
        || rotation::present(&parent.join(directory_name(&r.run_id)?))?
        || rotation::present(&parent.join(rotation::retired_name(&r.run_id)?))?
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn ensure_no_dependents(
    m: &BackupManager,
    v: &BackupJournalView,
    parent: &Path,
    p: &PurgePlan,
) -> Result<()> {
    let states = records(m)?;
    for r in &v.runs {
        if r.source_root_sha256 == p.source_root_sha256
            && matches!(&r.state,BackupRunState::Verified{base_bundle_id:Some(b),..} if b==&p.bundle_id)
        {
            let done = states.get(&r.run_id).ok_or(Error::Busy)?;
            validate_completed(done, r, parent)?;
        }
    }
    Ok(())
}
fn fingerprint_dir(
    root: &Path,
    mut progress: impl FnMut(usize, u64) -> bool,
) -> Result<Vec<PurgeFile>> {
    let mut files = Vec::new();
    for x in fs::read_dir(root)? {
        let x = x?;
        let name = x.file_name().into_string().map_err(|_| Error::UnsafePath)?;
        let size = existing(&x.path())?.len();
        if name == LOCK {
            if size != 0 {
                return Err(Error::Integrity);
            }
            continue;
        }
        if !allowed(&name) || files.len() >= MAX_FILES {
            return Err(Error::Limit);
        }
        let n = files.len();
        let p = fingerprint(&x.path(), size, |b| progress(n, b))?;
        files.push(PurgeFile {
            name,
            bytes: p.bytes,
            sha256: p.sha256,
        });
    }
    files.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(files)
}
impl BackupManager {
    fn preview_purge_locked(
        &self,
        journal: &BackupJournal,
        parent: &Path,
        p: &ManagedBackupPolicy,
        expected: &ManagedRetentionReview,
        bundle: &str,
        broker: &mut impl BackupKeyBroker,
        holds: &[String],
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PurgePlan> {
        let fresh = self.review_retention_locked(
            journal,
            parent,
            p,
            broker,
            holds,
            expected.reviewed_ms,
            &mut progress,
        )?;
        if &fresh != expected
            || !fresh.archived_bundles.iter().any(|b| b == bundle)
            || holds.iter().any(|b| b == bundle)
        {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        let r = rotation::run_for(&v, &p.source_root_sha256, bundle)?;
        let BackupRunState::Verified { logical_sha256, .. } = &r.state else {
            return Err(Error::State);
        };
        let mut plan = PurgePlan {
            policy_sha256: p.policy_sha256.clone(),
            source_root_sha256: p.source_root_sha256.clone(),
            journal_head: v.head.clone(),
            review_sha256: fresh.review_sha256,
            reviewed_ms: fresh.reviewed_ms,
            run_id: r.run_id.clone(),
            bundle_id: bundle.into(),
            logical_sha256: logical_sha256.clone(),
            files: Vec::new(),
            total_bytes: 0,
            plan_sha256: String::new(),
        };
        ensure_no_dependents(self, &v, parent, &plan)?;
        let (_, root, archived) = rotation::locate(parent, &r.run_id)?;
        if !archived {
            return Err(Error::State);
        }
        let (_root, _lock) = lock(&root)?;
        plan.files = fingerprint_dir(&root, progress)?;
        plan.total_bytes = sum(plan.files.iter().map(|f| f.bytes))?;
        plan.plan_sha256 = hash(&plan)?;
        validate(&plan)?;
        if serde_json::to_vec(&plan)?.len() as u64 > MAX_FILE {
            return Err(Error::Limit);
        }
        Ok(plan)
    }
    pub fn preview_backup_purge(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        expected: &ManagedRetentionReview,
        bundle: &str,
        broker: &mut impl BackupKeyBroker,
        holds: &[String],
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PurgePlan> {
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        self.preview_purge_locked(
            journal, &parent, p, expected, bundle, broker, holds, progress,
        )
    }
    /// Exact review, explicit consent, durable intent before any unlink.
    pub fn purge_archived_backup(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        review: &ManagedRetentionReview,
        expected: &PurgePlan,
        broker: &mut impl BackupKeyBroker,
        holds: &[String],
        at: u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PurgeReceipt> {
        if !confirmed || at < expected.reviewed_ms {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        let plan = self.preview_purge_locked(
            journal,
            &parent,
            p,
            review,
            &expected.bundle_id,
            broker,
            holds,
            &mut progress,
        )?;
        if &plan != expected {
            return Err(Error::Stale);
        }
        if records(self)?.len() >= MAX_PURGES {
            return Err(Error::Limit);
        }
        write(&self.root, &name(&plan.run_id, false)?, &plan)?;
        self.finish_purge_locked(journal, &parent, p, &plan, at, progress)
    }
    /// A pending intent freezes ordinary policy/dispatch/rotation. The
    /// operator can resume exactly that irreversible intent, even if a
    /// crash already removed some/all ciphertext. Never recreate files.
    pub fn resume_backup_purge(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        expected: &PurgePlan,
        at: u64,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PurgeReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check_binding(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        self.finish_purge_locked(journal, &parent, p, expected, at, progress)
    }
    pub fn pending_backup_purge(&self) -> Result<Option<PurgePlan>> {
        let mut pending = records(self)?.into_values().filter(|s| s.receipt.is_none());
        let plan = pending.next().map(|s| s.plan);
        if pending.next().is_some() {
            return Err(Error::Integrity);
        }
        Ok(plan)
    }
    fn finish_purge_locked(
        &self,
        journal: &BackupJournal,
        parent: &Path,
        p: &ManagedBackupPolicy,
        expected: &PurgePlan,
        at: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<PurgeReceipt> {
        let state = records(self)?
            .remove(&expected.run_id)
            .ok_or(Error::Missing)?;
        let plan = state.plan;
        if &plan != expected || at < plan.reviewed_ms || p.policy_sha256 != plan.policy_sha256 {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        let r = v
            .runs
            .iter()
            .find(|r| r.run_id == plan.run_id)
            .ok_or(Error::Missing)?;
        run_matches(&plan, r)?;
        if let Some(receipt) = state.receipt {
            validate_completed(
                &State {
                    plan,
                    receipt: Some(receipt.clone()),
                },
                r,
                parent,
            )?;
            return Ok(receipt);
        }
        if v.active.is_some() || v.head != plan.journal_head {
            return Err(Error::Stale);
        }
        ensure_no_dependents(self, &v, parent, &plan)?;
        let active = parent.join(directory_name(&plan.run_id)?);
        if rotation::present(&active)? {
            return Err(Error::Integrity);
        }
        let root = parent.join(rotation::retired_name(&plan.run_id)?);
        if rotation::present(&root)? {
            let (_root, guard) = lock(&root)?;
            // Verify every remaining file before removing anything else.
            // Missing expected files are allowed only after durable intent.
            let files = fingerprint_dir(&root, &mut progress)?;
            for item in &files {
                if !plan.files.iter().any(|f| f == item) {
                    return Err(Error::Integrity);
                }
            }
            // Manifest last, then remove only our lock and empty directory.
            for (i, file) in files
                .iter()
                .filter(|f| f.name.starts_with("object-"))
                .chain(files.iter().filter(|f| !f.name.starts_with("object-")))
                .enumerate()
            {
                if !progress(i, 0) {
                    return Err(Error::Cancelled);
                }
                crate::verify_file(&root.join(&file.name), file.bytes, &file.sha256)?;
                fs::remove_file(root.join(&file.name))?;
                #[cfg(unix)]
                File::open(&root)?.sync_all()?;
            }
            drop(guard);
            if existing(&root.join(LOCK))?.len() != 0 {
                return Err(Error::Integrity);
            }
            fs::remove_file(root.join(LOCK))?;
            fs::remove_dir(&root)?;
        }
        #[cfg(unix)]
        File::open(parent)?.sync_all()?;
        let mut receipt = PurgeReceipt {
            run_id: plan.run_id.clone(),
            plan_sha256: plan.plan_sha256.clone(),
            completed_ms: at,
            receipt_sha256: String::new(),
            secure_erasure_claimed: false,
        };
        receipt.receipt_sha256 = receipt_hash(&receipt)?;
        write(&self.root, &name(&plan.run_id, true)?, &receipt)?;
        Ok(receipt)
    }
}
