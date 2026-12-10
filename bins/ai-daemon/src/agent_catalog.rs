//! Offline configuration for the F15 lab; no process launch, network, IPC,
//! import of active work, or authority to run an agent.
use ai_agent_core::{
    delegation::orchestration::{
        Error as CoreError,
        catalog::{AgentCatalog, AgentProfile, MAX_SNAPSHOT_BYTES},
        history::{CapturedRun, RunHistory},
    },
    tools::ToolKind,
};
use ai_domain::Id;
use ai_tool_broker::Scope;
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fmt,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path},
};

const DATA: &str = "agent-catalog.v1.json";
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
            && name != LOCK
            && !name.to_str().is_some_and(|s| s.starts_with(STAGING_PREFIX))
        {
            return Err(Error::UnsafePath);
        }
        private_file(&fs::symlink_metadata(entry.path())?, uid)?;
    }
    Ok(())
}

fn lock(dir: &Path, uid: u32) -> Result<File, Error> {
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
    check_layout(dir, uid)?;
    Ok(file)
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
        if exists_private(&dir.join(HISTORY), uid)? {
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
        Change::Create(expected, profile) => catalog.create(&scope, expected, profile)?,
        Change::Update(expected, profile) => catalog.update(&scope, expected, profile)?,
        Change::Remove(expected, id) => catalog.remove(&scope, expected, &id)?,
        Change::Init => return Err(Error::Invalid),
    };
    save(dir, uid, &catalog, &scope, false)?;
    println!("revision={result}");
    Ok(true)
}
