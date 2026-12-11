//! Offline configuration for the F15 lab; no process launch, network, IPC,
//! import of active work, or authority to run an agent.
use ai_agent_core::{
    delegation::orchestration::{
        Error as CoreError,
        catalog::{AgentCatalog, AgentProfile, MAX_SNAPSHOT_BYTES},
        history::{CapturedRun, CapturedTask, RunHistory},
        recovery::{CapturedIntent, DispatchIntent},
    },
    tools::ToolKind,
};
use ai_domain::Id;
use ai_tool_broker::Scope;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

mod process;
mod status;
use process::{Observation, ProcessPair};

const DATA: &str = "agent-catalog.v1.json";
const INTENTS: &str = "dispatch-intents.v1.json";
const INTENT_VERSION: u16 = 1;
const MAX_INTENTS: usize = 1024;
const MAX_INTENT_BYTES: usize = 1024 * 1024;
const HISTORY: &str = "delegation-history.v1.json";
const HISTORY_VERSION: u16 = 1;
const MAX_HISTORY_BYTES: usize = 2 * 1024 * 1024;
const MAX_RUNS: usize = 128;
const LOCK: &str = "agent-catalog.lock";
const STAGING_PREFIX: &str = ".agent-catalog-stage-";
const MAX_DIR_ENTRIES: usize = 64;
const PROFILE_LIMIT: usize = 4096;
const HELP: &str = "ai-daemon lab-agent-catalog init <private-dir> <owner> <workspace> <project> <chat>
ai-daemon lab-agent-catalog show <private-dir> <owner> <workspace> <project> <chat>
ai-daemon lab-agent-catalog history <private-dir> <owner> <workspace> <project> <chat>
ai-daemon lab-agent-catalog recovery <private-dir> <owner> <workspace> <project> <chat>
ai-daemon lab-agent-catalog status <private-dir> <owner> <workspace> <project> <chat> [--after <run-key> | --run <run-key> [--task <task-id>]]
ai-daemon lab-agent-catalog reconcile-reboot <private-dir> <owner> <workspace> <project> <chat> <challenge> --confirm-previous-host-stopped
ai-daemon lab-agent-catalog create|update <private-dir> <owner> <workspace> <project> <chat> <expected-revision>
ai-daemon lab-agent-catalog remove <private-dir> <owner> <workspace> <project> <chat> <expected-revision> <agent-id> --confirm
create and update accept one AgentProfile JSON on stdin. Linux only; no tasks are started.
";

#[derive(Debug)]
pub enum Error {
    Invalid,
    UnsafePath,
    Busy,
    Limit,
    Catalog(CoreError),
    Io(io::Error),
    PublicationUnknown,
    HistoryConflict,
    IntentConflict,
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<CoreError> for Error {
    fn from(e: CoreError) -> Self {
        Self::Catalog(e)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::IntentConflict => {
                f.write_str("dispatch intent does not match the saved record or terminal history")
            }
            Self::HistoryConflict => {
                f.write_str("history already contains a different record for this run")
            }
            Self::Invalid => f.write_str("invalid catalog command or profile"),
            Self::UnsafePath => f.write_str("catalog needs a dedicated private local directory"),
            Self::Busy => f.write_str("catalog is busy"),
            Self::Limit => f.write_str("catalog input or directory exceeds its limit"),
            Self::Catalog(e) => write!(f, "catalog rejected operation: {e:?}"),
            Self::Io(e) => write!(f, "catalog filesystem I/O: {e}"),
            Self::PublicationUnknown => f.write_str(
                "catalog publication durability unknown; inspect current revision before retrying",
            ),
        }
    }
}
impl std::error::Error for Error {}

fn kernel_uid() -> u32 {
    rustix::process::geteuid().as_raw()
}

fn private_directory(path: &Path, uid: u32) -> Result<(), Error> {
    let absolute = std::path::absolute(path)?;
    if absolute
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(Error::UnsafePath);
    }
    let leaf = fs::symlink_metadata(&absolute)?;
    if !leaf.is_dir() || leaf.uid() != uid || leaf.mode() & 0o077 != 0 {
        return Err(Error::UnsafePath);
    }
    for ancestor in absolute.ancestors() {
        let m = fs::symlink_metadata(ancestor)?;
        let shared_temp = m.uid() == 0 && m.mode() & 0o1000 != 0;
        if !m.is_dir()
            || (m.uid() != uid && m.uid() != 0)
            || (m.mode() & 0o022 != 0 && !shared_temp)
        {
            return Err(Error::UnsafePath);
        }
    }
    Ok(())
}

fn private_file(m: &Metadata, uid: u32) -> Result<(), Error> {
    if !m.is_file() || m.uid() != uid || m.nlink() != 1 || m.mode() & 0o077 != 0 {
        return Err(Error::UnsafePath);
    }
    Ok(())
}

fn exists_private(path: &Path, uid: u32) -> Result<bool, Error> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            private_file(&meta, uid)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}

fn verify_handle(file: &File, path: &Path, uid: u32) -> Result<Metadata, Error> {
    let name = fs::symlink_metadata(path)?;
    let handle = file.metadata()?;
    private_file(&name, uid)?;
    private_file(&handle, uid)?;
    if name.ino() != handle.ino() || name.dev() != handle.dev() {
        return Err(Error::UnsafePath);
    }
    Ok(handle)
}

fn check_layout(dir: &Path, uid: u32) -> Result<(), Error> {
    for (n, entry) in fs::read_dir(dir)?.enumerate() {
        if n >= MAX_DIR_ENTRIES {
            return Err(Error::Limit);
        }
        let entry = entry?;
        let name = entry.file_name();
        if name != DATA
            && name != HISTORY
            && name != INTENTS
            && name != LOCK
            && !name.to_str().is_some_and(|s| s.starts_with(STAGING_PREFIX))
        {
            return Err(Error::UnsafePath);
        }
        private_file(&fs::symlink_metadata(entry.path())?, uid)?;
    }
    Ok(())
}

struct CatalogLease(File);

impl Drop for CatalogLease {
    fn drop(&mut self) {
        // Release even if another thread briefly inherited the description
        // while spawning a subprocess. Closing this descriptor alone may
        // leave its cooperative flock held until that subprocess execs.
        let _ = FileExt::unlock(&self.0);
    }
}

fn lock(dir: &Path, uid: u32) -> Result<CatalogLease, Error> {
    private_directory(dir, uid)?;
    check_layout(dir, uid)?;
    let path = dir.join(LOCK);
    exists_private(&path, uid)?;
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(&path)?;
    verify_handle(&file, &path, uid)?;
    FileExt::try_lock_exclusive(&file).map_err(|e| {
        if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
            Error::Busy
        } else {
            e.into()
        }
    })?;
    let lease = CatalogLease(file);
    check_layout(dir, uid)?;
    Ok(lease)
}

fn bounded_read(reader: impl Read, max: usize) -> Result<Vec<u8>, Error> {
    let mut result = Vec::new();
    reader.take(max as u64 + 1).read_to_end(&mut result)?;
    if result.len() > max {
        return Err(Error::Limit);
    }
    Ok(result)
}

fn read_private(path: &Path, uid: u32, max: usize) -> Result<Option<Vec<u8>>, Error> {
    if !exists_private(path, uid)? {
        return Ok(None);
    }
    let file = File::open(path)?;
    let meta = verify_handle(&file, path, uid)?;
    if meta.len() > max as u64 {
        return Err(Error::Limit);
    }
    let bytes = bounded_read(&file, max)?;
    let after = verify_handle(&file, path, uid)?;
    if after.len() != bytes.len() as u64
        || meta.modified()? != after.modified()?
        || meta.len() != after.len()
    {
        return Err(Error::UnsafePath);
    }
    Ok(Some(bytes))
}

fn load(dir: &Path, uid: u32, scope: &Scope) -> Result<AgentCatalog, Error> {
    let bytes = read_private(&dir.join(DATA), uid, MAX_SNAPSHOT_BYTES)?
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))?;
    Ok(AgentCatalog::decode(scope.clone(), ceiling(), &bytes)?)
}

fn publish(dir: &Path, path: &Path, uid: u32, bytes: &[u8], create: bool) -> Result<(), Error> {
    let parent = File::open(dir)?;
    let mut temporary = tempfile::Builder::new()
        .prefix(STAGING_PREFIX)
        .tempfile_in(dir)?;
    verify_handle(temporary.as_file(), temporary.path(), uid)?;
    temporary.write_all(bytes)?;
    temporary.as_file().sync_all()?;
    if create {
        temporary.persist_noclobber(path).map_err(|e| e.error)?;
    } else {
        if !exists_private(path, uid)? {
            return Err(Error::UnsafePath);
        }
        temporary.persist(path).map_err(|e| e.error)?;
    }
    parent.sync_all().map_err(|_| Error::PublicationUnknown)
}

fn save(
    dir: &Path,
    uid: u32,
    catalog: &AgentCatalog,
    scope: &Scope,
    create: bool,
) -> Result<(), Error> {
    publish(dir, &dir.join(DATA), uid, &catalog.encode(scope)?, create)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HistoryFile {
    version: u16,
    runs: Vec<RunHistory>,
}

fn read_history(dir: &Path, uid: u32, scope: &Scope) -> Result<Option<HistoryFile>, Error> {
    let Some(bytes) = read_private(&dir.join(HISTORY), uid, MAX_HISTORY_BYTES)? else {
        return Ok(None);
    };
    let history: HistoryFile = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if history.version != HISTORY_VERSION || history.runs.len() > MAX_RUNS {
        return Err(Error::Invalid);
    }
    let mut keys = BTreeSet::new();
    for run in &history.runs {
        run.validate_for(scope)?;
        if !keys.insert(run.key()) {
            return Err(Error::HistoryConflict);
        }
    }
    Ok(Some(history))
}

/// Trusted supervisor entry point. Newly submitted JSON cannot invoke this
/// write. A completed record never becomes an executable job on reopen.
pub fn record_history(dir: &Path, scope: &Scope, captured: &CapturedRun) -> Result<(), Error> {
    let record = captured.history();
    record.validate_for(scope)?;
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    load(dir, uid, scope)?;
    if let Some(intents) = read_intents(dir, uid, scope)? {
        for intent in intents
            .entries
            .iter()
            .filter(|intent| intent.run_key() == record.key())
        {
            if !intent.covered_by(record) {
                return Err(Error::IntentConflict);
            }
            if let Some(task) = task_record(&intents, intent) {
                agrees_with_archive(task, record)?;
            }
        }
    }
    let stored = read_history(dir, uid, scope)?;
    let create = stored.is_none();
    let mut history = stored.unwrap_or_else(|| HistoryFile {
        version: HISTORY_VERSION,
        runs: Vec::new(),
    });
    if let Some(old) = history.runs.iter().find(|old| old.key() == record.key()) {
        if old != record {
            return Err(Error::HistoryConflict);
        }
        // A prior call may have published the same bytes but failed to sync
        // the parent. Do not claim durable success without retrying its sync.
        return File::open(dir)?
            .sync_all()
            .map_err(|_| Error::PublicationUnknown);
    }
    if history.runs.len() >= MAX_RUNS {
        return Err(Error::Limit);
    }
    history.runs.push(record.clone());
    let bytes = serde_json::to_vec(&history).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_HISTORY_BYTES {
        return Err(Error::Limit);
    }
    publish(dir, &dir.join(HISTORY), uid, &bytes, create)
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct IntentFile {
    version: u16,
    entries: Vec<DispatchIntent>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    closed: Vec<RunHistory>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    launches: Vec<LocalLaunch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    reboot_receipts: Vec<RebootReceipt>,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct LocalLaunch {
    intent: DispatchIntent,
    process: ProcessPair,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct RebootReceipt {
    run_key: [u8; 32],
    task: String,
    new_boot: String,
    challenge: String,
}

fn reboot_challenge(launch: &LocalLaunch, new_boot: &str) -> Result<String, Error> {
    let mut digest = Sha256::new();
    digest.update(b"rustollama/f15/confirmed-local-reboot/v1");
    digest.update(new_boot.as_bytes());
    digest.update(serde_json::to_vec(launch).map_err(|_| Error::Invalid)?);
    let mut hex = String::new();
    for byte in digest.finalize() {
        use std::fmt::Write as _;
        write!(&mut hex, "{byte:02x}").map_err(|_| Error::Invalid)?;
    }
    Ok(hex)
}

fn read_intents(dir: &Path, uid: u32, scope: &Scope) -> Result<Option<IntentFile>, Error> {
    let Some(bytes) = read_private(&dir.join(INTENTS), uid, MAX_INTENT_BYTES)? else {
        return Ok(None);
    };
    let store: IntentFile = serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
    if store.version != INTENT_VERSION
        || store.entries.len() > MAX_INTENTS
        || store.closed.len() > store.entries.len()
        || store.launches.len() > store.entries.len()
        || store.reboot_receipts.len() > store.launches.len()
    {
        return Err(Error::Invalid);
    }
    let mut keys = BTreeSet::new();
    for intent in &store.entries {
        intent.validate_for(scope)?;
        if !keys.insert((intent.run_key(), intent.task())) {
            return Err(Error::IntentConflict);
        }
    }
    let mut closed_keys = BTreeSet::new();
    for terminal in &store.closed {
        terminal.validate_for(scope)?;
        let task = only_task(terminal)?;
        if !closed_keys.insert((terminal.key(), task))
            || !store
                .entries
                .iter()
                .any(|intent| intent.covered_by(terminal))
        {
            return Err(Error::IntentConflict);
        }
    }
    let mut launch_keys = BTreeSet::new();
    for launch in &store.launches {
        if !launch.process.valid()
            || !launch_keys.insert((launch.intent.run_key(), launch.intent.task()))
            || !store.entries.contains(&launch.intent)
        {
            return Err(Error::IntentConflict);
        }
    }
    let mut reboot_keys = BTreeSet::new();
    for receipt in &store.reboot_receipts {
        let launch = store
            .launches
            .iter()
            .find(|row| {
                row.intent.run_key() == receipt.run_key && row.intent.task() == receipt.task
            })
            .ok_or(Error::IntentConflict)?;
        if !reboot_keys.insert((receipt.run_key, receipt.task.as_str()))
            || !launch.process.valid_replacement_boot(&receipt.new_boot)
            || reboot_challenge(launch, &receipt.new_boot)? != receipt.challenge
        {
            return Err(Error::IntentConflict);
        }
    }
    Ok(Some(store))
}

fn local_launch<'a>(store: &'a IntentFile, intent: &DispatchIntent) -> Option<&'a LocalLaunch> {
    store.launches.iter().find(|row| row.intent == *intent)
}

fn reboot_receipt<'a>(store: &'a IntentFile, intent: &DispatchIntent) -> Option<&'a RebootReceipt> {
    store
        .reboot_receipts
        .iter()
        .find(|row| row.run_key == intent.run_key() && row.task == intent.task())
}

fn local_observation(store: &IntentFile, launch: &LocalLaunch) -> Observation {
    if reboot_receipt(store, &launch.intent).is_some() && launch.process.different_boot().is_some()
    {
        Observation::OperatorAttestedExit
    } else {
        launch.process.observe()
    }
}

// Call only after scope authentication with the catalog lease held. This
// is an operator attestation, not automatic detection of host identity.
fn reconcile_reboot(dir: &Path, uid: u32, scope: &Scope, challenge: &str) -> Result<(), Error> {
    let history = read_history(dir, uid, scope)?;
    let mut store = read_intents(dir, uid, scope)?.ok_or(Error::IntentConflict)?;
    let mut receipt = None;
    for launch in &store.launches {
        let Some(new_boot) = launch.process.different_boot() else {
            continue;
        };
        if reboot_challenge(launch, &new_boot)? != challenge {
            continue;
        }
        let intent = &launch.intent;
        if receipt.is_some() || settled(&store, &history, intent)? {
            return Err(Error::IntentConflict);
        }
        if let Some(old) = reboot_receipt(&store, intent) {
            if old.challenge != challenge {
                return Err(Error::IntentConflict);
            }
            return File::open(dir)?
                .sync_all()
                .map_err(|_| Error::PublicationUnknown);
        }
        receipt = Some(RebootReceipt {
            run_key: intent.run_key(),
            task: intent.task().into(),
            new_boot,
            challenge: challenge.into(),
        });
    }
    store
        .reboot_receipts
        .push(receipt.ok_or(Error::IntentConflict)?);
    write_intents(dir, uid, &store, false)
}

/// Store the exact direct child before the inference adapter can send any
/// prompt. A caller never receives a handle if process identity or fsync fails.
pub(crate) fn record_local_launch(
    dir: &Path,
    scope: &Scope,
    captured: &CapturedIntent,
    child_id: u32,
) -> Result<(), Error> {
    let intent = captured.intent();
    intent.validate_for(scope)?;
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    load(dir, uid, scope)?;
    let history = read_history(dir, uid, scope)?;
    let mut store = read_intents(dir, uid, scope)?.ok_or(Error::IntentConflict)?;
    if !store.entries.contains(intent)
        || settled(&store, &history, intent)?
        || local_launch(&store, intent).is_some()
    {
        return Err(Error::IntentConflict);
    }
    store.launches.push(LocalLaunch {
        intent: intent.clone(),
        process: ProcessPair::capture(child_id)?,
    });
    write_intents(dir, uid, &store, false)
}

/// Persist before contacting a worker. On any error, do not launch. No
/// launch or release operation lives in this adapter.
pub fn record_dispatch_intent(
    dir: &Path,
    scope: &Scope,
    captured: &CapturedIntent,
) -> Result<(), Error> {
    let intent = captured.intent();
    intent.validate_for(scope)?;
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    load(dir, uid, scope)?;
    let history = read_history(dir, uid, scope)?;
    if terminal_record(&history, intent).is_some() {
        return Err(Error::IntentConflict);
    }
    let stored = read_intents(dir, uid, scope)?;
    let create = stored.is_none();
    let mut store = stored.unwrap_or_else(|| IntentFile {
        version: INTENT_VERSION,
        entries: Vec::new(),
        closed: Vec::new(),
        launches: Vec::new(),
        reboot_receipts: Vec::new(),
    });
    if store
        .entries
        .iter()
        .any(|old| old.run_key() == intent.run_key() && old.task() == intent.task())
    {
        // An existing intent may already have launched a worker. Never
        // return another success that a caller could interpret as permission
        // to launch again, even if the contents are byte-identical.
        return Err(Error::IntentConflict);
    }
    for old in &store.entries {
        let closed = settled(&store, &history, old)?;
        if old.node() == intent.node() && !closed {
            // Recover only local physical capacity, for a different run.
            // Lost tasks remain unresolved and their outputs are never reused.
            if old.run_key() == intent.run_key()
                || !matches!(
                    local_launch(&store, old).map(|launch| local_observation(&store, launch)),
                    Some(Observation::ExitedWithoutResult | Observation::OperatorAttestedExit)
                )
            {
                return Err(Error::IntentConflict);
            }
        }
    }
    if store.entries.len() >= MAX_INTENTS {
        return Err(Error::Limit);
    }
    store.entries.push(intent.clone());
    write_intents(dir, uid, &store, create)
}

fn only_task(record: &RunHistory) -> Result<&str, Error> {
    let [task] = record.tasks() else {
        return Err(Error::IntentConflict);
    };
    Ok(&task.task)
}

fn write_intents(dir: &Path, uid: u32, store: &IntentFile, create: bool) -> Result<(), Error> {
    let bytes = serde_json::to_vec(store).map_err(|_| Error::Invalid)?;
    if bytes.len() > MAX_INTENT_BYTES {
        return Err(Error::Limit);
    }
    publish(dir, &dir.join(INTENTS), uid, &bytes, create)
}

/// Deduplicate an exact terminal receipt. It never allows replay of its own
/// intent. Only the trusted host can capture terminal metadata.
pub fn record_terminal_task(
    dir: &Path,
    scope: &Scope,
    captured: &CapturedTask,
) -> Result<(), Error> {
    let record = captured.record();
    record.validate_for(scope)?;
    let task = only_task(record)?;
    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    load(dir, uid, scope)?;
    let history = read_history(dir, uid, scope)?;
    let mut intents = read_intents(dir, uid, scope)?.ok_or(Error::IntentConflict)?;
    let intent = intents
        .entries
        .iter()
        .find(|intent| intent.run_key() == record.key() && intent.task() == task)
        .ok_or(Error::IntentConflict)?;
    if !intent.covered_by(record) {
        return Err(Error::IntentConflict);
    }
    let previous = task_record(&intents, intent);
    if previous.is_some_and(|old| old != record) {
        return Err(Error::IntentConflict);
    }
    if let Some(archived) = terminal_record(&history, intent) {
        agrees_with_archive(record, archived)?;
    } else if previous.is_none() {
        intents.closed.push(record.clone());
        return write_intents(dir, uid, &intents, false);
    }
    File::open(dir)?
        .sync_all()
        .map_err(|_| Error::PublicationUnknown)
}

fn task_record<'a>(store: &'a IntentFile, intent: &DispatchIntent) -> Option<&'a RunHistory> {
    store.closed.iter().find(|record| {
        record.key() == intent.run_key()
            && only_task(record).is_ok_and(|task| task == intent.task())
    })
}

fn agrees_with_archive(task: &RunHistory, archive: &RunHistory) -> Result<(), Error> {
    let id = only_task(task)?;
    if task.key() != archive.key()
        || task.run() != archive.run()
        || archive.tasks().iter().find(|row| row.task == id) != task.tasks().first()
    {
        return Err(Error::IntentConflict);
    }
    Ok(())
}

fn settled(
    store: &IntentFile,
    history: &Option<HistoryFile>,
    intent: &DispatchIntent,
) -> Result<bool, Error> {
    let partial = task_record(store, intent);
    if let Some(run) = terminal_record(history, intent) {
        if !intent.covered_by(run) {
            return Err(Error::IntentConflict);
        }
        if let Some(task) = partial {
            agrees_with_archive(task, run)?;
        }
        return Ok(true);
    }
    Ok(partial.is_some())
}

#[derive(Serialize)]
struct RecoveryView {
    unresolved: Vec<DispatchIntent>,
    terminal_intents: usize,
    local_processes: Vec<LocalObservation>,
    replay_allowed: bool,
}

#[derive(Serialize)]
struct LocalObservation {
    run_key: [u8; 32],
    task: String,
    state: Observation,
    #[serde(skip_serializing_if = "Option::is_none")]
    reboot_challenge: Option<String>,
}

fn terminal_record<'a>(
    history: &'a Option<HistoryFile>,
    intent: &DispatchIntent,
) -> Option<&'a RunHistory> {
    history
        .as_ref()?
        .runs
        .iter()
        .find(|run| run.key() == intent.run_key())
}

fn recovery_view(dir: &Path, uid: u32, scope: &Scope) -> Result<RecoveryView, Error> {
    let mut view = RecoveryView {
        unresolved: Vec::new(),
        terminal_intents: 0,
        local_processes: Vec::new(),
        replay_allowed: false,
    };
    let history = read_history(dir, uid, scope)?;
    if let Some(store) = read_intents(dir, uid, scope)? {
        for intent in &store.entries {
            if settled(&store, &history, intent)? {
                view.terminal_intents += 1;
            } else {
                if let Some(launch) = local_launch(&store, intent) {
                    let state = local_observation(&store, launch);
                    let reboot_challenge = if reboot_receipt(&store, intent).is_none() {
                        launch
                            .process
                            .different_boot()
                            .map(|boot| reboot_challenge(launch, &boot))
                            .transpose()?
                    } else {
                        None
                    };
                    view.local_processes.push(LocalObservation {
                        run_key: intent.run_key(),
                        task: intent.task().into(),
                        state,
                        reboot_challenge,
                    });
                }
                view.unresolved.push(intent.clone());
            }
        }
    }
    Ok(view)
}

fn ceiling() -> BTreeSet<ToolKind> {
    BTreeSet::from([ToolKind::Read, ToolKind::Search])
}

fn parse_id<K>(raw: &OsStr) -> Result<Id<K>, Error> {
    Id::parse(raw.to_str().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)
}

fn revision(raw: &OsStr) -> Result<u64, Error> {
    raw.to_str()
        .ok_or(Error::Invalid)?
        .parse()
        .map_err(|_| Error::Invalid)
}

enum Change {
    Init,
    Show,
    History,
    Recovery,
    Status(status::Query),
    ReconcileReboot(String),
    Create(u64, AgentProfile),
    Update(u64, AgentProfile),
    Remove(u64, String),
}

pub fn run(args: &[OsString]) -> Result<bool, Error> {
    let [cmd, rest @ ..] = args else {
        return Ok(false);
    };
    if cmd != "lab-agent-catalog" {
        return Ok(false);
    }
    if rest == ["--help"] {
        print!("{HELP}");
        return Ok(true);
    }
    let [action, dir, owner, workspace, project, chat, input @ ..] = rest else {
        return Err(Error::Invalid);
    };
    let scope = Scope {
        owner: parse_id(owner)?,
        workspace: parse_id(workspace)?,
        project: Some(parse_id(project)?),
        conversation: Some(parse_id(chat)?),
    };
    let dir = Path::new(dir);
    // Read a manual change before taking the lease. A stalled stdin won't
    // hold the catalog unavailable.
    let change = match (action.to_str(), input) {
        (Some("init"), []) => Change::Init,
        (Some("show"), []) => Change::Show,
        (Some("history"), []) => Change::History,
        (Some("recovery"), []) => Change::Recovery,
        (Some("status"), []) => Change::Status(status::Query::Index(None)),
        (Some("status"), [flag, key]) if flag == "--after" => {
            Change::Status(status::Query::Index(Some(status::key(key)?)))
        }
        (Some("status"), [run_flag, key, task_flag, task])
            if run_flag == "--run" && task_flag == "--task" =>
        {
            Change::Status(status::Query::Task(
                status::key(key)?,
                status::task_id(task)?,
            ))
        }
        (Some("status"), [flag, key]) if flag == "--run" => {
            Change::Status(status::Query::Run(status::key(key)?))
        }
        (Some("reconcile-reboot"), [challenge, flag])
            if flag == "--confirm-previous-host-stopped" =>
        {
            let code = challenge.to_str().ok_or(Error::Invalid)?;
            if code.len() != 64
                || !code
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
            {
                return Err(Error::Invalid);
            }
            Change::ReconcileReboot(code.into())
        }
        (Some("create" | "update"), [expected]) => {
            let expected = revision(expected)?;
            let bytes = bounded_read(io::stdin().lock(), PROFILE_LIMIT)?;
            let profile: AgentProfile =
                serde_json::from_slice(&bytes).map_err(|_| Error::Invalid)?;
            if action == "create" {
                Change::Create(expected, profile)
            } else {
                Change::Update(expected, profile)
            }
        }
        (Some("remove"), [expected, id, flag]) if flag == "--confirm" => Change::Remove(
            revision(expected)?,
            id.to_str().ok_or(Error::Invalid)?.into(),
        ),
        _ => return Err(Error::Invalid),
    };

    let uid = kernel_uid();
    let _lease = lock(dir, uid)?;
    if matches!(change, Change::Init) {
        if exists_private(&dir.join(HISTORY), uid)? || exists_private(&dir.join(INTENTS), uid)? {
            return Err(Error::HistoryConflict);
        }
        let catalog = AgentCatalog::new(scope.clone(), ceiling())?;
        save(dir, uid, &catalog, &scope, true)?;
        println!("revision=0");
        return Ok(true);
    }
    let mut catalog = load(dir, uid, &scope)?;
    let result = match change {
        Change::Show => {
            let (revision, profiles) = catalog.list(&scope)?;
            println!(
                "{}",
                serde_json::json!({ "revision": revision, "profiles": profiles })
            );
            return Ok(true);
        }
        Change::History => {
            let history = read_history(dir, uid, &scope)?;
            let runs = history.map(|stored| stored.runs).unwrap_or_default();
            println!("{}", serde_json::json!({ "runs": runs }));
            return Ok(true);
        }
        Change::Recovery => {
            let view = recovery_view(dir, uid, &scope)?;
            println!(
                "{}",
                serde_json::to_string(&view).map_err(|_| Error::Invalid)?
            );
            return Ok(true);
        }
        Change::Status(query) => {
            status::print(dir, uid, &scope, query)?;
            return Ok(true);
        }
        Change::ReconcileReboot(challenge) => {
            reconcile_reboot(dir, uid, &scope, &challenge)?;
            println!("operator_attested_exit");
            return Ok(true);
        }
        Change::Create(expected, profile) => catalog.create(&scope, expected, profile)?,
        Change::Update(expected, profile) => catalog.update(&scope, expected, profile)?,
        Change::Remove(expected, id) => catalog.remove(&scope, expected, &id)?,
        Change::Init => return Err(Error::Invalid),
    };
    save(dir, uid, &catalog, &scope, false)?;
    println!("revision={result}");
    Ok(true)
}
