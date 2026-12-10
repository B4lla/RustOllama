//! Separate append-only local backup journal. No timers or secrets. One
//! active run per journal; exact head and source binding. Success is derived
//! from re-verification of actual encrypted files, never caller assertions.
use super::super::schedule::{BackupDue, BackupSchedule, backup_due};
use super::*;
use std::collections::BTreeMap;
pub(in crate::shared) mod managed;
const MAX_EVENTS: usize = 8192;
const MAX_EVENT: u64 = 16384;
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackupFailure {
    Interrupted,
    Cancelled,
    Storage,
    Verification,
    KeyUnavailable,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum BackupRunState {
    Claimed,
    Failed(BackupFailure),
    Verified {
        bundle_id: String,
        logical_sha256: String,
        base_bundle_id: Option<String>,
        base_key_id: Option<String>,
        capture_ms: u64,
    },
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupRun {
    pub run_id: String,
    pub source_root_sha256: String,
    pub key_id: String,
    pub slot_ms: u64,
    pub claimed_ms: u64,
    pub updated_ms: u64,
    pub state: BackupRunState,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BackupJournalView {
    pub head: Option<String>,
    pub sequence: u64,
    pub active: Option<BackupRun>,
    pub runs: Vec<BackupRun>,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Event {
    sequence: u64,
    previous: Option<String>,
    run: BackupRun,
    sha256: String,
}
pub struct BackupJournal {
    root: PathBuf,
    _lock: File,
}
fn event_hash(e: &Event) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-backup-journal-v1",
        e.sequence,
        &e.previous,
        &e.run,
    ))?))
}
fn run_id(r: &BackupRun) -> Result<String> {
    Ok(digest(&serde_json::to_vec(&(
        "rust-ai-backup-run-v1",
        &r.source_root_sha256,
        &r.key_id,
        r.slot_ms,
        r.claimed_ms,
    ))?))
}
fn name(n: u64) -> String {
    format!("run-{n:08}.json")
}
fn apply(
    e: &Event,
    view: &mut BackupJournalView,
    runs: &mut BTreeMap<String, BackupRun>,
    last_ms: &mut u64,
) -> Result<()> {
    let r = &e.run;
    require_id(&r.source_root_sha256)?;
    super::super::super::id(&r.key_id)?;
    if e.sequence != view.sequence + 1
        || e.previous != view.head
        || e.sha256 != event_hash(e)?
        || r.run_id != run_id(r)?
        || r.claimed_ms < r.slot_ms
        || r.updated_ms < r.claimed_ms
        || r.updated_ms < *last_ms
    {
        return Err(Error::Integrity);
    }
    match &r.state {
        BackupRunState::Claimed => {
            if view.active.is_some() || runs.contains_key(&r.run_id) || r.claimed_ms != r.updated_ms
            {
                return Err(Error::Integrity);
            }
            // Exactly one successful receipt per source/slot. Failed runs
            // may be retried explicitly, with a new timestamp and ID.
            if runs.values().any(|old| {
                old.source_root_sha256 == r.source_root_sha256
                    && old.slot_ms == r.slot_ms
                    && matches!(&old.state, BackupRunState::Verified { .. })
            }) {
                return Err(Error::State);
            }
            view.active = Some(r.clone());
        }
        _ => {
            let active = view.active.as_ref().ok_or(Error::Integrity)?;
            if active.run_id != r.run_id
                || active.key_id != r.key_id
                || active.source_root_sha256 != r.source_root_sha256
                || active.claimed_ms != r.claimed_ms
                || active.slot_ms != r.slot_ms
            {
                return Err(Error::Integrity);
            }
            if let BackupRunState::Verified {
                bundle_id,
                logical_sha256,
                base_bundle_id,
                base_key_id,
                capture_ms,
            } = &r.state
            {
                require_id(bundle_id)?;
                require_id(logical_sha256)?;
                if base_bundle_id.is_some() != base_key_id.is_some()
                    || *capture_ms < r.claimed_ms
                    || *capture_ms > r.updated_ms
                {
                    return Err(Error::Integrity);
                }
                if let Some(b) = base_bundle_id {
                    require_id(b)?;
                    if b == bundle_id {
                        return Err(Error::Integrity);
                    }
                }
                if let Some(k) = base_key_id {
                    super::super::super::id(k)?;
                }
                if runs.values().any(|old|matches!(&old.state,BackupRunState::Verified{bundle_id:b,..} if b==bundle_id)){
                    return Err(Error::Integrity);
                }
            }
            view.active = None;
        }
    }
    *last_ms = r.updated_ms;
    runs.insert(r.run_id.clone(), r.clone());
    view.sequence = e.sequence;
    view.head = Some(e.sha256.clone());
    Ok(())
}
impl BackupJournal {
    pub fn open(root: &Path) -> Result<Self> {
        let (root, guard) = lock(root)?;
        let j = Self { root, _lock: guard };
        j.view()?;
        Ok(j)
    }
    pub fn view(&self) -> Result<BackupJournalView> {
        let mut names = BTreeSet::new();
        for entry in fs::read_dir(&self.root)? {
            let entry = entry?;
            let n = entry
                .file_name()
                .into_string()
                .map_err(|_| Error::UnsafePath)?;
            existing(&entry.path())?;
            if n == "shared-cas.lock" {
                continue;
            }
            if names.len() >= MAX_EVENTS {
                return Err(Error::Limit);
            }
            if !n.starts_with("run-") || !n.ends_with(".json") {
                return Err(Error::UnsafePath);
            }
            names.insert(n);
        }
        let mut view = BackupJournalView {
            head: None,
            sequence: 0,
            active: None,
            runs: Vec::new(),
        };
        let mut runs = BTreeMap::new();
        let mut last_ms = 0;
        for (i, n) in names.into_iter().enumerate() {
            if n != name(i as u64 + 1) {
                return Err(Error::Integrity);
            }
            let path = self.root.join(n);
            if existing(&path)?.len() > MAX_EVENT {
                return Err(Error::Limit);
            }
            let mut raw = Vec::new();
            File::open(path)?
                .take(MAX_EVENT + 1)
                .read_to_end(&mut raw)?;
            if raw.len() as u64 > MAX_EVENT {
                return Err(Error::Limit);
            }
            let e: Event = serde_json::from_slice(&raw)?;
            apply(&e, &mut view, &mut runs, &mut last_ms)?;
        }
        view.runs = runs.into_values().collect();
        Ok(view)
    }
    fn append(&self, expected: &BackupJournalView, run: BackupRun) -> Result<BackupJournalView> {
        if self.view()? != *expected {
            return Err(Error::Stale);
        }
        if expected.sequence >= MAX_EVENTS as u64 {
            return Err(Error::Limit);
        }
        let mut e = Event {
            sequence: expected.sequence + 1,
            previous: expected.head.clone(),
            run,
            sha256: String::new(),
        };
        e.sha256 = event_hash(&e)?;
        let mut view = expected.clone();
        let mut runs: BTreeMap<_, _> = view
            .runs
            .iter()
            .map(|r| (r.run_id.clone(), r.clone()))
            .collect();
        let mut last = runs.values().map(|r| r.updated_ms).max().unwrap_or(0);
        apply(&e, &mut view, &mut runs, &mut last)?;
        let raw = serde_json::to_vec(&e)?;
        if raw.len() as u64 > MAX_EVENT {
            return Err(Error::Limit);
        }
        let mut tmp = NamedTempFile::new_in(&self.root)?;
        tmp.write_all(&raw)?;
        publish(tmp, &self.root.join(name(e.sequence)))?;
        self.view()
    }
    /// Only current UTC slot, explicit consent, no automatic retry or catchup.
    /// No source mutation. The host chooses policy and key through its broker.
    pub fn claim(
        &self,
        source: &SharedCas,
        expected: &BackupJournalView,
        policy: BackupSchedule,
        key: &BackupKey,
        now: u64,
        confirmed: bool,
    ) -> Result<BackupJournalView> {
        if !confirmed {
            return Err(Error::State);
        }
        separate(&source.root, &self.root)?;
        if expected.active.is_some() {
            return Err(Error::Busy);
        }
        let root = digest(source.root.as_os_str().as_encoded_bytes());
        let last = expected
            .runs
            .iter()
            .filter(|r| r.source_root_sha256 == root)
            .filter_map(|r| match &r.state {
                BackupRunState::Verified { capture_ms, .. } => Some(*capture_ms),
                _ => None,
            })
            .max();
        let BackupDue::Due { slot_ms, .. } = backup_due(policy, now, last)? else {
            return Err(Error::State);
        };
        let attempts = expected
            .runs
            .iter()
            .filter(|r| r.source_root_sha256 == root && r.slot_ms == slot_ms)
            .count();
        if attempts >= 3 {
            return Err(Error::Limit);
        }
        let mut r = BackupRun {
            run_id: String::new(),
            source_root_sha256: root,
            key_id: key.id().into(),
            slot_ms,
            claimed_ms: now,
            updated_ms: now,
            state: BackupRunState::Claimed,
        };
        r.run_id = run_id(&r)?;
        self.append(expected, r)
    }
    /// After a crash the claim remains active. Explicit reconciliation can
    /// mark failure, or verify the actual completed bundle; never infer success.
    pub fn fail(
        &self,
        expected: &BackupJournalView,
        at: u64,
        reason: BackupFailure,
        confirmed: bool,
    ) -> Result<BackupJournalView> {
        if !confirmed {
            return Err(Error::State);
        }
        let mut r = expected.active.clone().ok_or(Error::Missing)?;
        r.updated_ms = at;
        r.state = BackupRunState::Failed(reason);
        self.append(expected, r)
    }
    fn finish(
        &self,
        expected: &BackupJournalView,
        source: &SharedCas,
        key: &BackupKey,
        root_hash: &str,
        bundle_id: &str,
        logical_sha: &str,
        captured: u64,
        base: Option<(&str, &str)>,
        at: u64,
    ) -> Result<BackupJournalView> {
        let mut r = expected.active.clone().ok_or(Error::Missing)?;
        separate(&source.root, &self.root)?;
        if r.source_root_sha256 != digest(source.root.as_os_str().as_encoded_bytes())
            || r.source_root_sha256 != root_hash
            || r.key_id != key.id()
        {
            return Err(Error::Stale);
        }
        r.updated_ms = at;
        r.state = BackupRunState::Verified {
            bundle_id: bundle_id.into(),
            logical_sha256: logical_sha.into(),
            base_bundle_id: base.map(|v| v.0.to_owned()),
            base_key_id: base.map(|v| v.1.to_owned()),
            capture_ms: captured,
        };
        self.append(expected, r)
    }
    /// Verify actual ciphertext AND SQLite semantics through an explicitly
    /// authorized scratch review. A failed tombstone review never closes a run.
    pub async fn finish_full(
        &self,
        source: &mut SharedCas,
        expected: &BackupJournalView,
        bundle: &Path,
        scratch: &Path,
        key: &BackupKey,
        max: u64,
        at: u64,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<BackupJournalView> {
        if !confirmed || self.view()? != *expected {
            return Err(Error::Stale);
        }
        separate(&self.root, &bundle.canonicalize()?)?;
        separate(&self.root, &scratch.canonicalize()?)?;
        let review = source
            .preview_encrypted_restore_against(bundle, scratch, key, max, true, progress)
            .await?;
        if !review.authority.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        let b = review.backup;
        self.finish(
            expected,
            source,
            key,
            &b.source_root_sha256,
            &b.bundle_id,
            &b.logical_plan_sha256,
            b.recorded_ms,
            None,
            at,
        )
    }
    pub async fn finish_delta(
        &self,
        source: &mut SharedCas,
        expected: &BackupJournalView,
        base: &Path,
        bundle: &Path,
        scratch: &Path,
        base_key: &BackupKey,
        key: &BackupKey,
        max: u64,
        at: u64,
        confirmed: bool,
        progress: impl FnMut(usize, u64) -> bool,
    ) -> Result<BackupJournalView> {
        if !confirmed || self.view()? != *expected {
            return Err(Error::Stale);
        }
        for p in [base, bundle, scratch] {
            separate(&self.root, &p.canonicalize()?)?;
        }
        let review = source
            .preview_encrypted_delta_restore(
                base, bundle, scratch, base_key, key, max, true, progress,
            )
            .await?;
        if !review.authority.known_tombstones_preserved {
            return Err(Error::Stale);
        }
        let b = review.backup;
        self.finish(
            expected,
            source,
            key,
            &b.plan.logical.current.source_root_sha256,
            &b.bundle_id,
            &b.plan.plan_sha256,
            b.plan.logical.current.recorded_ms,
            Some((&b.plan.base_bundle_id, &b.plan.base_key_id)),
            at,
        )
    }
    /// All successful receipts are retained. This is a conservative key
    /// dependency inventory, not an instruction to destroy unused keys.
    pub fn required_key_ids(&self) -> Result<Vec<String>> {
        let v = self.view()?;
        let mut ids = BTreeSet::new();
        if let Some(r) = v.active {
            ids.insert(r.key_id);
        }
        for r in v.runs {
            if let BackupRunState::Verified { base_key_id, .. } = r.state {
                ids.insert(r.key_id);
                if let Some(k) = base_key_id {
                    ids.insert(k);
                }
            }
        }
        Ok(ids.into_iter().collect())
    }
}
