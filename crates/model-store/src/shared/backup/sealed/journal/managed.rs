//! Durable local policy and explicitly dispatched encrypted backups.
//! The host supplies clock, consent and a key broker. No timer, OS broker,
//! revocation, automatic deletion or plaintext archive. The backup parent
//! is dedicated to this policy and cooperative writers only.
use super::super::super::incremental::{RetentionEntry, RetentionPlan, retention_preview};
use super::*;
const MAX_POLICIES: u64 = 256;
const MAX_INTENTS: usize = 4096;
const MAX_FILE: u64 = 32768;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackupKeyPurpose {
    Encrypt,
    Read,
}
/// Broker contract only. Actual OS custody, authentication and policy are
/// obligations of the host implementation. Do not log or persist key bytes.
pub trait BackupKeyBroker {
    fn load(&mut self, key_id: &str, purpose: BackupKeyPurpose) -> Result<BackupKey>;
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupPolicySettings {
    pub schedule: BackupSchedule,
    pub active_key_id: String,
    pub max_plaintext_bytes: u64,
    pub free_margin_bytes: u64,
    pub plaintext_scratch_authorized: bool,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ManagedBackupPolicy {
    pub revision: u64,
    pub previous_sha256: Option<String>,
    pub recorded_ms: u64,
    pub source_root_sha256: String,
    pub backup_parent_sha256: String,
    pub scratch_sha256: String,
    pub journal_sha256: String,
    pub settings: BackupPolicySettings,
    pub policy_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum ManagedBackupMode {
    Full,
    Differential { base_run_id: String },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    policy_sha256: String,
    run_id: String,
    source_root_sha256: String,
    key_id: String,
    recorded_ms: u64,
    mode: ManagedBackupMode,
    logical_sha256: String,
    base_bundle_id: Option<String>,
    base_key_id: Option<String>,
    sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedBackupReceipt {
    pub run_id: String,
    pub directory_name: String,
    pub journal: BackupJournalView,
    pub policy_sha256: String,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ManagedRetentionReview {
    pub policy_sha256: String,
    pub journal_head: Option<String>,
    pub verified_bundles: usize,
    pub archived_bundles: Vec<String>,
    pub purged_bundles: Vec<String>,
    pub reviewed_ms: u64,
    pub review_sha256: String,
    pub plan: RetentionPlan,
    pub required_key_ids: Vec<String>,
    pub deletion_authorized: bool,
}
pub struct BackupManager {
    root: PathBuf,
    _lock: File,
}
pub(in crate::shared) mod purge;
pub(in crate::shared) mod rotation;
fn root_hash(p: &Path) -> String {
    digest(p.as_os_str().as_encoded_bytes())
}
fn path(p: &Path) -> Result<PathBuf> {
    private_dir(p)?;
    Ok(p.canonicalize()?)
}
fn key(
    broker: &mut impl BackupKeyBroker,
    id: &str,
    purpose: BackupKeyPurpose,
) -> Result<BackupKey> {
    let k = broker.load(id, purpose)?;
    if k.id() != id {
        return Err(Error::Scope);
    }
    Ok(k)
}
fn policy_hash(p: &ManagedBackupPolicy) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-backup-policy-v1",
        p.revision,
        &p.previous_sha256,
        p.recorded_ms,
        &p.source_root_sha256,
        &p.backup_parent_sha256,
        &p.scratch_sha256,
        &p.journal_sha256,
        &p.settings,
    ))?))
}
fn valid_policy(p: &ManagedBackupPolicy) -> Result<()> {
    for h in [
        &p.source_root_sha256,
        &p.backup_parent_sha256,
        &p.scratch_sha256,
        &p.journal_sha256,
    ] {
        require_id(h)?;
    }
    super::super::super::super::id(&p.settings.active_key_id)?;
    if p.revision == 0
        || p.revision > MAX_POLICIES
        || p.settings.schedule.minute_utc >= 1440
        || p.settings.max_plaintext_bytes == 0
        || (p.settings.schedule.enabled && !p.settings.plaintext_scratch_authorized)
        || p.policy_sha256 != policy_hash(p)?
    {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn policy_name(n: u64) -> String {
    format!("policy-{n:04}.json")
}
fn intent_name(run: &str) -> Result<String> {
    require_id(run)?;
    Ok(format!("intent-{run}.json"))
}
fn directory_name(run: &str) -> Result<String> {
    require_id(run)?;
    Ok(format!("backup-{run}"))
}
fn intent_hash(i: &Intent) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-managed-backup-intent-v1",
        &i.policy_sha256,
        &i.run_id,
        &i.source_root_sha256,
        &i.key_id,
        i.recorded_ms,
        &i.mode,
        &i.logical_sha256,
        &i.base_bundle_id,
        &i.base_key_id,
    ))?))
}
fn valid_intent(i: &Intent) -> Result<()> {
    for h in [
        &i.policy_sha256,
        &i.run_id,
        &i.source_root_sha256,
        &i.logical_sha256,
    ] {
        require_id(h)?;
    }
    super::super::super::super::id(&i.key_id)?;
    match &i.mode {
        ManagedBackupMode::Full if i.base_bundle_id.is_none() && i.base_key_id.is_none() => {}
        ManagedBackupMode::Differential { base_run_id } => {
            require_id(base_run_id)?;
            if base_run_id == &i.run_id {
                return Err(Error::Integrity);
            }
            require_id(i.base_bundle_id.as_deref().ok_or(Error::Integrity)?)?;
            super::super::super::super::id(i.base_key_id.as_deref().ok_or(Error::Integrity)?)?;
        }
        _ => return Err(Error::Integrity),
    }
    if i.sha256 != intent_hash(i)? {
        return Err(Error::Integrity);
    }
    Ok(())
}
fn read<T: serde::de::DeserializeOwned>(p: &Path) -> Result<T> {
    if existing(p)?.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    let mut raw = Vec::new();
    File::open(p)?.take(MAX_FILE + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > MAX_FILE {
        return Err(Error::Limit);
    }
    Ok(serde_json::from_slice(&raw)?)
}
fn write(root: &Path, name: &str, v: &impl Serialize) -> Result<()> {
    let raw = serde_json::to_vec(v)?;
    if raw.len() as u64 > MAX_FILE {
        return Err(Error::Limit);
    }
    let mut f = NamedTempFile::new_in(root)?;
    f.write_all(&raw)?;
    publish(f, &root.join(name))
}
fn roots(
    manager: &BackupManager,
    source: &SharedCas,
    journal: &BackupJournal,
    parent: &Path,
    scratch: &Path,
) -> Result<()> {
    let paths = [
        manager.root.as_path(),
        source.root.as_path(),
        journal.root.as_path(),
        parent,
        scratch,
    ];
    for (i, p) in paths.iter().enumerate() {
        for q in &paths[i + 1..] {
            separate(p, q)?;
        }
    }
    Ok(())
}
fn same_roots(a: &ManagedBackupPolicy, b: &ManagedBackupPolicy) -> bool {
    a.source_root_sha256 == b.source_root_sha256
        && a.backup_parent_sha256 == b.backup_parent_sha256
        && a.scratch_sha256 == b.scratch_sha256
        && a.journal_sha256 == b.journal_sha256
}
fn create_child(p: &Path) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        fs::DirBuilder::new().mode(0o700).create(p)?;
    }
    #[cfg(not(unix))]
    fs::create_dir(p)?;
    private_dir(p)?;
    #[cfg(unix)]
    File::open(p.parent().ok_or(Error::UnsafePath)?)?.sync_all()?;
    Ok(())
}
impl BackupManager {
    pub fn open(root: &Path) -> Result<Self> {
        let (root, guard) = lock(root)?;
        let m = Self { root, _lock: guard };
        m.policy()?;
        Ok(m)
    }
    /// Exact policy history, immutable roots and bounded intent records.
    /// No default enabling, and no secret or plaintext path in a record.
    pub fn policy(&self) -> Result<Option<ManagedBackupPolicy>> {
        let mut policies = BTreeSet::new();
        let mut intents = Vec::new();
        for e in fs::read_dir(&self.root)? {
            let e = e?;
            existing(&e.path())?;
            let n = e.file_name().into_string().map_err(|_| Error::UnsafePath)?;
            if n == "shared-cas.lock" {
                continue;
            }
            if n.starts_with("policy-") && n.ends_with(".json") {
                if policies.len() >= MAX_POLICIES as usize {
                    return Err(Error::Limit);
                }
                policies.insert(n);
            } else if n.starts_with("intent-") && n.ends_with(".json") {
                if intents.len() >= MAX_INTENTS {
                    return Err(Error::Limit);
                }
                let i: Intent = read(&e.path())?;
                valid_intent(&i)?;
                if n != intent_name(&i.run_id)? {
                    return Err(Error::Integrity);
                }
                intents.push(i);
            } else if purge::record_name(&n) {
                continue;
            } else {
                return Err(Error::UnsafePath);
            }
        }
        let mut previous: Option<ManagedBackupPolicy> = None;
        let mut hashes = BTreeSet::new();
        for (n, name) in policies.into_iter().enumerate() {
            let seq = n as u64 + 1;
            if name != policy_name(seq) {
                return Err(Error::Integrity);
            }
            let p: ManagedBackupPolicy = read(&self.root.join(name))?;
            valid_policy(&p)?;
            if p.revision != seq
                || p.previous_sha256 != previous.as_ref().map(|p| p.policy_sha256.clone())
                || previous
                    .as_ref()
                    .is_some_and(|old| !same_roots(old, &p) || old.recorded_ms > p.recorded_ms)
            {
                return Err(Error::Integrity);
            }
            hashes.insert(p.policy_sha256.clone());
            previous = Some(p);
        }
        for i in intents {
            if !hashes.contains(&i.policy_sha256)
                || previous
                    .as_ref()
                    .is_none_or(|p| p.source_root_sha256 != i.source_root_sha256)
            {
                return Err(Error::Integrity);
            }
        }
        for state in purge::records(self)?.values() {
            if !hashes.contains(&state.plan.policy_sha256)
                || previous
                    .as_ref()
                    .is_none_or(|p| p.source_root_sha256 != state.plan.source_root_sha256)
            {
                return Err(Error::Integrity);
            }
        }
        Ok(previous)
    }
    /// Change schedule/active encryption key/limits explicitly. Historical
    /// keys remain required by their receipts. Do not rotate while a claim
    /// is unresolved. Moving roots needs an explicit new registry policy.
    pub fn configure(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        expected: Option<&ManagedBackupPolicy>,
        settings: BackupPolicySettings,
        at: u64,
        confirmed: bool,
    ) -> Result<ManagedBackupPolicy> {
        if !confirmed {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        roots(self, source, journal, &parent, &scratch)?;
        if journal.view()?.active.is_some()
            || purge::records(self)?.values().any(|s| s.receipt.is_none())
        {
            return Err(Error::Busy);
        }
        let old = self.policy()?;
        if old.as_ref() != expected {
            return Err(Error::Stale);
        }
        let revision = old.as_ref().map_or(1, |p| p.revision + 1);
        let mut p = ManagedBackupPolicy {
            revision,
            previous_sha256: old.as_ref().map(|p| p.policy_sha256.clone()),
            recorded_ms: at,
            source_root_sha256: root_hash(&source.root),
            backup_parent_sha256: root_hash(&parent),
            scratch_sha256: root_hash(&scratch),
            journal_sha256: root_hash(&journal.root),
            settings,
            policy_sha256: String::new(),
        };
        p.policy_sha256 = policy_hash(&p)?;
        valid_policy(&p)?;
        if old
            .as_ref()
            .is_some_and(|x| !same_roots(x, &p) || x.recorded_ms > at)
        {
            return Err(Error::Stale);
        }
        write(&self.root, &policy_name(revision), &p)?;
        if self.policy()?.as_ref() != Some(&p) {
            return Err(Error::Integrity);
        }
        Ok(p)
    }
    fn check(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
    ) -> Result<()> {
        self.check_binding(source, journal, parent, scratch, p)?;
        if purge::records(self)?.values().any(|s| s.receipt.is_none()) {
            return Err(Error::Busy);
        }
        Ok(())
    }
    fn check_binding(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
    ) -> Result<()> {
        roots(self, source, journal, parent, scratch)?;
        if self.policy()?.as_ref() != Some(p)
            || p.source_root_sha256 != root_hash(&source.root)
            || p.backup_parent_sha256 != root_hash(parent)
            || p.scratch_sha256 != root_hash(scratch)
            || p.journal_sha256 != root_hash(&journal.root)
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Evaluate current slot using only the verified journal and exact
    /// configured roots. An unresolved claim never becomes a new job.
    pub fn due(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        at: u64,
    ) -> Result<BackupDue> {
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        if at < p.recorded_ms {
            return Err(Error::Stale);
        }
        let v = journal.view()?;
        if v.active.is_some() {
            return Err(Error::Busy);
        }
        let last = v
            .runs
            .iter()
            .filter(|r| r.source_root_sha256 == p.source_root_sha256)
            .filter_map(|r| match &r.state {
                BackupRunState::Verified { capture_ms, .. } => Some(*capture_ms),
                _ => None,
            })
            .max();
        backup_due(p.settings.schedule, at, last)
    }
    fn intent(&self, id: &str) -> Result<Intent> {
        let i: Intent = read(&self.root.join(intent_name(id)?))?;
        valid_intent(&i)?;
        if i.run_id != id {
            return Err(Error::Integrity);
        }
        Ok(i)
    }
    fn base_run<'a>(
        &self,
        v: &'a BackupJournalView,
        source: &str,
        id: &str,
    ) -> Result<&'a BackupRun> {
        require_id(id)?;
        if purge::records(self)?.contains_key(id) {
            return Err(Error::State);
        }
        let r = v
            .runs
            .iter()
            .find(|r| r.run_id == id && r.source_root_sha256 == source)
            .ok_or(Error::Missing)?;
        let i = self.intent(id)?;
        if i.mode != ManagedBackupMode::Full
            || i.key_id != r.key_id
            || i.source_root_sha256 != source
        {
            return Err(Error::State);
        }
        match &r.state {
            BackupRunState::Verified {
                base_bundle_id: None,
                base_key_id: None,
                logical_sha256,
                ..
            } if logical_sha256 == &i.logical_sha256 => Ok(r),
            _ => Err(Error::State),
        }
    }
    fn match_active(
        &self,
        v: &BackupJournalView,
        p: &ManagedBackupPolicy,
    ) -> Result<(BackupRun, Intent)> {
        let r = v.active.clone().ok_or(Error::Missing)?;
        let i = self.intent(&r.run_id)?;
        if i.policy_sha256 != p.policy_sha256
            || i.source_root_sha256 != r.source_root_sha256
            || i.key_id != r.key_id
            || i.recorded_ms != r.claimed_ms
            || r.key_id != p.settings.active_key_id
        {
            return Err(Error::Stale);
        }
        Ok((r, i))
    }
    /// One explicitly dispatched slot. Prepare exact plan before claiming;
    /// persist intent before creating any backup directory. Failure leaves
    /// the claim and partial destination for explicit reconciliation.
    pub async fn dispatch(
        &self,
        source: &mut SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        expected: &BackupJournalView,
        mode: ManagedBackupMode,
        broker: &mut impl BackupKeyBroker,
        at: u64,
        mut finish_time: impl FnMut() -> u64,
        confirmed: bool,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ManagedBackupReceipt> {
        if !confirmed
            || !p.settings.schedule.enabled
            || !p.settings.plaintext_scratch_authorized
            || at < p.recorded_ms
        {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        if journal.view()? != *expected || expected.active.is_some() {
            return Err(Error::Stale);
        }
        let k = key(broker, &p.settings.active_key_id, BackupKeyPurpose::Encrypt)?;
        let max = p.settings.max_plaintext_bytes;
        let mut base = None;
        let mut delta = None;
        let mut full = None;
        let (logical_sha256, base_bundle_id, base_key_id) = match &mode {
            ManagedBackupMode::Full => {
                let plan = source.preview_backup(at, max, &mut progress).await?;
                let hash = plan.plan_sha256.clone();
                full = Some(plan);
                (hash, None, None)
            }
            ManagedBackupMode::Differential { base_run_id } => {
                let r = self.base_run(expected, &p.source_root_sha256, base_run_id)?;
                let BackupRunState::Verified {
                    bundle_id,
                    logical_sha256,
                    ..
                } = &r.state
                else {
                    return Err(Error::State);
                };
                let old = key(broker, &r.key_id, BackupKeyPurpose::Read)?;
                let base_path = parent.join(directory_name(base_run_id)?);
                let verified =
                    SharedCas::verify_encrypted_backup(&base_path, &old, max, &mut progress)?;
                if &verified.bundle_id != bundle_id
                    || &verified.logical_plan_sha256 != logical_sha256
                    || verified.source_root_sha256 != p.source_root_sha256
                {
                    return Err(Error::Stale);
                }
                let plan = source
                    .preview_encrypted_delta(&base_path, &old, &k, at, max, &mut progress)
                    .await?;
                if plan.base_bundle_id != *bundle_id {
                    return Err(Error::Stale);
                }
                let hash = plan.plan_sha256.clone();
                let id = plan.base_bundle_id.clone();
                let kid = plan.base_key_id.clone();
                base = Some((base_path, old));
                delta = Some(plan);
                (hash, Some(id), Some(kid))
            }
        };
        let claimed = journal.claim(source, expected, p.settings.schedule, &k, at, true)?;
        let r = claimed.active.as_ref().ok_or(Error::Integrity)?;
        let mut i = Intent {
            policy_sha256: p.policy_sha256.clone(),
            run_id: r.run_id.clone(),
            source_root_sha256: p.source_root_sha256.clone(),
            key_id: r.key_id.clone(),
            recorded_ms: at,
            mode,
            logical_sha256,
            base_bundle_id,
            base_key_id,
            sha256: String::new(),
        };
        i.sha256 = intent_hash(&i)?;
        valid_intent(&i)?;
        let mut count = 0_usize;
        for e in fs::read_dir(&self.root)? {
            if e?.file_name().to_string_lossy().starts_with("intent-") {
                count += 1;
            }
        }
        if count >= MAX_INTENTS {
            return Err(Error::Limit);
        }
        write(&self.root, &intent_name(&r.run_id)?, &i)?;
        let name = directory_name(&r.run_id)?;
        let bundle = parent.join(&name);
        create_child(&bundle)?;
        if let Some(plan) = full {
            source
                .export_encrypted_backup(
                    &bundle,
                    &plan,
                    &k,
                    max,
                    p.settings.free_margin_bytes,
                    true,
                    &mut progress,
                )
                .await?;
        } else if let (Some(plan), Some((base, old))) = (delta, base) {
            source
                .export_encrypted_delta(
                    &base,
                    &bundle,
                    &scratch,
                    &old,
                    &k,
                    &plan,
                    max,
                    p.settings.free_margin_bytes,
                    true,
                    &mut progress,
                )
                .await?;
        } else {
            return Err(Error::Integrity);
        }
        self.finish_observed(
            source,
            journal,
            &parent,
            &scratch,
            p,
            &claimed,
            broker,
            finish_time(),
            &mut progress,
        )
        .await
    }
    /// Reconcile completed files after a crash. Never retry I/O, recreate
    /// missing backups, or infer success from the existence of a directory.
    pub async fn recover_completed(
        &self,
        source: &mut SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        expected: &BackupJournalView,
        broker: &mut impl BackupKeyBroker,
        at: u64,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ManagedBackupReceipt> {
        if !confirmed || !p.settings.plaintext_scratch_authorized {
            return Err(Error::State);
        }
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        self.finish_observed(
            source, journal, &parent, &scratch, p, expected, broker, at, progress,
        )
        .await
    }
    async fn finish_observed(
        &self,
        source: &mut SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        expected: &BackupJournalView,
        broker: &mut impl BackupKeyBroker,
        at: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ManagedBackupReceipt> {
        if journal.view()? != *expected {
            return Err(Error::Stale);
        }
        let (r, i) = self.match_active(expected, p)?;
        let k = key(broker, &r.key_id, BackupKeyPurpose::Read)?;
        let directory_name = directory_name(&r.run_id)?;
        let bundle = parent.join(&directory_name);
        let max = p.settings.max_plaintext_bytes;
        let v = match &i.mode {
            ManagedBackupMode::Full => {
                let review = source
                    .preview_encrypted_restore_against(
                        &bundle,
                        scratch,
                        &k,
                        max,
                        true,
                        &mut progress,
                    )
                    .await?;
                let b = review.backup;
                if !review.authority.known_tombstones_preserved
                    || b.logical_plan_sha256 != i.logical_sha256
                    || b.recorded_ms != i.recorded_ms
                {
                    return Err(Error::Stale);
                }
                journal.finish(
                    expected,
                    source,
                    &k,
                    &b.source_root_sha256,
                    &b.bundle_id,
                    &b.logical_plan_sha256,
                    b.recorded_ms,
                    None,
                    at,
                )?
            }
            ManagedBackupMode::Differential { base_run_id } => {
                let r = self.base_run(expected, &p.source_root_sha256, base_run_id)?;
                let old = key(broker, &r.key_id, BackupKeyPurpose::Read)?;
                let base = parent.join(self::directory_name(base_run_id)?);
                let review = source
                    .preview_encrypted_delta_restore(
                        &base,
                        &bundle,
                        scratch,
                        &old,
                        &k,
                        max,
                        true,
                        &mut progress,
                    )
                    .await?;
                let b = review.backup;
                if !review.authority.known_tombstones_preserved
                    || b.plan.plan_sha256 != i.logical_sha256
                    || b.plan.logical.current.recorded_ms != i.recorded_ms
                    || i.base_bundle_id.as_deref() != Some(b.plan.base_bundle_id.as_str())
                    || i.base_key_id.as_deref() != Some(b.plan.base_key_id.as_str())
                {
                    return Err(Error::Stale);
                }
                journal.finish(
                    expected,
                    source,
                    &k,
                    &b.plan.logical.current.source_root_sha256,
                    &b.bundle_id,
                    &b.plan.plan_sha256,
                    b.plan.logical.current.recorded_ms,
                    Some((&b.plan.base_bundle_id, &b.plan.base_key_id)),
                    at,
                )?
            }
        };
        Ok(ManagedBackupReceipt {
            run_id: i.run_id,
            directory_name,
            journal: v,
            policy_sha256: p.policy_sha256.clone(),
        })
    }
    /// Inventory of actually verified ciphertext and journal receipts, not
    /// arbitrary caller metadata. A missing, foreign, unfinished, unverified
    /// or extra directory suppresses rotation. No deletion or key revocation.
    pub fn review_retention(
        &self,
        source: &SharedCas,
        journal: &BackupJournal,
        parent: &Path,
        scratch: &Path,
        p: &ManagedBackupPolicy,
        broker: &mut impl BackupKeyBroker,
        manual_holds: &[String],
        now: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ManagedRetentionReview> {
        let parent = path(parent)?;
        let scratch = path(scratch)?;
        self.check(source, journal, &parent, &scratch, p)?;
        let (_parent, _lock) = lock(&parent)?;
        self.review_retention_locked(
            journal,
            &parent,
            p,
            broker,
            manual_holds,
            now,
            &mut progress,
        )
    }
    fn review_retention_locked(
        &self,
        journal: &BackupJournal,
        parent: &Path,
        p: &ManagedBackupPolicy,
        broker: &mut impl BackupKeyBroker,
        manual_holds: &[String],
        now: u64,
        mut progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<ManagedRetentionReview> {
        let v = journal.view()?;
        if v.active.is_some() {
            return Err(Error::Busy);
        }
        let mut known = BTreeSet::new();
        let mut entries = Vec::new();
        let mut archived_bundles = Vec::new();
        let mut purged_bundles = Vec::new();
        let mut purges = purge::records(self)?;
        let mut all_ids = BTreeSet::new();
        let held: BTreeSet<&str> = manual_holds.iter().map(String::as_str).collect();
        if held.len() != manual_holds.len() || held.len() > 512 {
            return Err(Error::Limit);
        }
        for r in v
            .runs
            .iter()
            .filter(|r| r.source_root_sha256 == p.source_root_sha256)
        {
            let BackupRunState::Verified {
                bundle_id,
                logical_sha256,
                base_bundle_id,
                base_key_id,
                capture_ms,
            } = &r.state
            else {
                continue;
            };
            let intent = self.intent(&r.run_id)?;
            if intent.logical_sha256 != *logical_sha256
                || intent.key_id != r.key_id
                || intent.recorded_ms != *capture_ms
            {
                return Err(Error::Integrity);
            }
            if let Some(state) = purges.remove(&r.run_id) {
                purge::validate_completed(&state, r, parent)?;
                purged_bundles.push(bundle_id.clone());
                continue;
            }
            let (name, bundle, archived) = rotation::locate(parent, &r.run_id)?;
            let k = key(broker, &r.key_id, BackupKeyPurpose::Read)?;
            match &intent.mode {
                ManagedBackupMode::Full => {
                    let b = SharedCas::verify_encrypted_backup(
                        &bundle,
                        &k,
                        p.settings.max_plaintext_bytes,
                        &mut progress,
                    )?;
                    if &b.bundle_id != bundle_id
                        || &b.logical_plan_sha256 != logical_sha256
                        || b.source_root_sha256 != p.source_root_sha256
                        || b.recorded_ms != *capture_ms
                        || base_bundle_id.is_some()
                        || base_key_id.is_some()
                    {
                        return Err(Error::Stale);
                    }
                }
                ManagedBackupMode::Differential { base_run_id } => {
                    let old = self.base_run(&v, &p.source_root_sha256, base_run_id)?;
                    let old_key = key(broker, &old.key_id, BackupKeyPurpose::Read)?;
                    let (_, base, base_archived) = rotation::locate(parent, base_run_id)?;
                    if !archived && base_archived {
                        return Err(Error::Integrity);
                    }
                    let b = SharedCas::verify_encrypted_delta(
                        &base,
                        &bundle,
                        &old_key,
                        &k,
                        p.settings.max_plaintext_bytes,
                        &mut progress,
                    )?;
                    if &b.bundle_id != bundle_id
                        || &b.plan.plan_sha256 != logical_sha256
                        || b.plan.logical.current.source_root_sha256 != p.source_root_sha256
                        || b.plan.logical.current.recorded_ms != *capture_ms
                        || base_bundle_id.as_ref() != Some(&b.plan.base_bundle_id)
                        || base_key_id.as_ref() != Some(&b.plan.base_key_id)
                    {
                        return Err(Error::Stale);
                    }
                }
            }
            if !known.insert(name) {
                return Err(Error::Integrity);
            }
            if !all_ids.insert(bundle_id.clone()) || all_ids.len() > 512 {
                return Err(Error::Limit);
            }
            if archived {
                archived_bundles.push(bundle_id.clone());
            } else {
                entries.push(RetentionEntry {
                    backup_sha256: bundle_id.clone(),
                    source_root_sha256: p.source_root_sha256.clone(),
                    recorded_ms: *capture_ms,
                    base_sha256: base_bundle_id.clone(),
                    manually_protected: held.contains(bundle_id.as_str()),
                });
            }
        }
        for e in fs::read_dir(&parent)? {
            let e = e?;
            let name = e.file_name().into_string().map_err(|_| Error::UnsafePath)?;
            if name == "shared-cas.lock" {
                existing(&e.path())?;
                continue;
            }
            private_dir(&e.path())?;
            if !known.remove(&name) {
                return Err(Error::State);
            }
        }
        if !purges.is_empty()
            || !known.is_empty()
            || manual_holds.iter().any(|id| !all_ids.contains(id))
        {
            return Err(Error::Missing);
        }
        if entries.is_empty() {
            return Err(Error::State);
        }
        archived_bundles.sort();
        purged_bundles.sort();
        let plan = retention_preview(&entries, now)?;
        let mut required = journal.required_key_ids()?;
        if !required.contains(&p.settings.active_key_id) {
            required.push(p.settings.active_key_id.clone());
            required.sort();
        }
        let review_sha256 = digest(&serde_json::to_vec(&(
            "rust-ai-managed-retention-v3",
            &p.policy_sha256,
            &v.head,
            now,
            &plan,
            &archived_bundles,
            &purged_bundles,
            &required,
            &held,
        ))?);
        Ok(ManagedRetentionReview {
            policy_sha256: p.policy_sha256.clone(),
            journal_head: v.head,
            verified_bundles: entries.len(),
            archived_bundles,
            purged_bundles,
            reviewed_ms: now,
            review_sha256,
            plan,
            required_key_ids: required,
            deletion_authorized: false,
        })
    }
}
