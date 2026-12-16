//! Reversible retention of verified encrypted bundles. Atomic same-parent
//! directory rename under cooperative locks; no delete, key destruction,
//! cross-volume copy, or runtime activation. Names are checked against
//! authenticated bundle contents and durable journal receipts on every review.
use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RotationReceipt {
    pub bundle_id: String,
    pub run_id: String,
    pub archived: bool,
    pub policy_sha256: String,
    pub journal_head: Option<String>,
    pub physical_deletion_performed: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct KeyDependencyReview {
    pub key_id: String,
    pub active_policy: bool,
    pub active_claim: bool,
    pub direct_runs: Vec<String>,
    pub dependent_runs: Vec<String>,
    pub required_by_journal: bool,
    pub destruction_authorized: bool,
}
pub(super) fn retired_name(run: &str) -> Result<String> {
    require_id(run)?;
    Ok(format!("retired-{run}"))
}
pub(super) fn present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(_) => {
            private_dir(path)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
pub(super) fn locate(parent: &Path, run: &str) -> Result<(String, PathBuf, bool)> {
    let active = directory_name(run)?;
    let retired = retired_name(run)?;
    let a = parent.join(&active);
    let b = parent.join(&retired);
    match (present(&a)?, present(&b)?) {
        (true, false) => Ok((active, a, false)),
        (false, true) => Ok((retired, b, true)),
        (true, true) => Err(Error::Exists),
        _ => Err(Error::Missing),
    }
}
pub(super) fn run_for<'a>(
    v: &'a BackupJournalView,
    root: &str,
    bundle: &str,
) -> Result<&'a BackupRun> {
    require_id(bundle)?;
    let mut found = v.runs.iter().filter(|r| {
        r.source_root_sha256 == root
            && matches!(&r.state,
        BackupRunState::Verified{bundle_id,..} if bundle_id==bundle)
    });
    let r = found.next().ok_or(Error::Missing)?;
    if found.next().is_some() {
        return Err(Error::Integrity);
    }
    Ok(r)
}
impl BackupManager {
    /// Conservative key dependency inventory. Archived bundles and all
    /// historical receipts retain their keys. Unknown external backups
    /// cannot be excluded; this method never authorizes destruction.
    pub fn review_key_dependency(
        &self,
        journal: &BackupJournal,
        p: &ManagedBackupPolicy,
        id: &str,
    ) -> Result<KeyDependencyReview> {
        super::super::super::super::super::id(id)?;
        if self.policy()?.as_ref() != Some(p) || p.journal_sha256 != root_hash(&journal.root) {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        let active_policy = p.settings.active_key_id == id;
        let active_claim = v.active.as_ref().is_some_and(|r| r.key_id == id);
        let mut direct_runs = Vec::new();
        let mut dependent_runs = Vec::new();
        for r in &v.runs {
            if let BackupRunState::Verified { base_key_id, .. } = &r.state {
                if r.key_id == id {
                    direct_runs.push(r.run_id.clone());
                }
                if base_key_id.as_deref() == Some(id) {
                    dependent_runs.push(r.run_id.clone());
                }
            }
        }
        let required_by_journal =
            active_claim || !direct_runs.is_empty() || !dependent_runs.is_empty();
        Ok(KeyDependencyReview {
            key_id: id.into(),
            active_policy,
            active_claim,
            direct_runs,
            dependent_runs,
            required_by_journal,
            destruction_authorized: false,
        })
    }
    /// Recompute exact verified inventory under parent lock and archive one
    /// candidate. Archive deltas before their bases; never move a base
    /// while an active dependent remains. No retention based on filenames.
    pub fn archive_backup(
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
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<RotationReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _guard) = lock(&parent)?;
        let fresh = self.review_retention_locked(
            journal,
            &parent,
            p,
            broker,
            holds,
            expected.reviewed_ms,
            progress,
        )?;
        if &fresh != expected || !fresh.plan.candidates.iter().any(|id| id == bundle) {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        let r = run_for(&v, &p.source_root_sha256, bundle)?;
        for other in &v.runs {
            if other.source_root_sha256 == p.source_root_sha256
                && matches!(&other.state,BackupRunState::Verified{base_bundle_id:Some(b),..} if b==bundle)
            {
                if let Some(state) = purge::records(self)?.get(&other.run_id) {
                    purge::validate_completed(state, other, &parent)?;
                } else if !locate(&parent, &other.run_id)?.2 {
                    return Err(Error::Busy);
                }
            }
        }
        let (_, src, archived) = locate(&parent, &r.run_id)?;
        if archived {
            return Err(Error::State);
        }
        let target = parent.join(retired_name(&r.run_id)?);
        if present(&target)? {
            return Err(Error::Exists);
        }
        // Acquire bundle lock while changing namespace. On Windows the
        // open lock file may prevent renaming; fail closed, do not copy.
        let (_root, _bundle_guard) = lock(&src)?;
        fs::rename(&src, &target)?;
        #[cfg(unix)]
        File::open(&parent)?.sync_all()?;
        Ok(RotationReceipt {
            bundle_id: bundle.into(),
            run_id: r.run_id.clone(),
            archived: true,
            policy_sha256: p.policy_sha256.clone(),
            journal_head: v.head.clone(),
            physical_deletion_performed: false,
        })
    }
    /// Reverse a previous retirement only after the full inventory is
    /// re-verified. A differential cannot re-enter active rotation while
    /// its base is archived. Restore base first; no ciphertext rewriting.
    pub fn reactivate_backup(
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
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<RotationReceipt> {
        if !confirmed {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _guard) = lock(&parent)?;
        let fresh = self.review_retention_locked(
            journal,
            &parent,
            p,
            broker,
            holds,
            expected.reviewed_ms,
            progress,
        )?;
        if &fresh != expected || !fresh.archived_bundles.iter().any(|id| id == bundle) {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        let r = run_for(&v, &p.source_root_sha256, bundle)?;
        if let BackupRunState::Verified {
            base_bundle_id: Some(base),
            ..
        } = &r.state
        {
            let base = run_for(&v, &p.source_root_sha256, base)?;
            if locate(&parent, &base.run_id)?.2 {
                return Err(Error::Busy);
            }
        }
        let (_, src, archived) = locate(&parent, &r.run_id)?;
        if !archived {
            return Err(Error::State);
        }
        let target = parent.join(directory_name(&r.run_id)?);
        if present(&target)? {
            return Err(Error::Exists);
        }
        let (_root, _bundle_guard) = lock(&src)?;
        fs::rename(&src, &target)?;
        #[cfg(unix)]
        File::open(&parent)?.sync_all()?;
        Ok(RotationReceipt {
            bundle_id: bundle.into(),
            run_id: r.run_id.clone(),
            archived: false,
            policy_sha256: p.policy_sha256.clone(),
            journal_head: v.head.clone(),
            physical_deletion_performed: false,
        })
    }
}
