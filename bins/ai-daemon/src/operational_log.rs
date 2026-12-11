//! Bounded Linux operational diagnostics. Not the run journal, audit trail or history.
//! Caller holds the Instance directory lease; hostile same-UID mutation is out of scope.
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

const MAX_BYTES: u64 = 256 * 1024;
const RETENTION: Duration = Duration::from_secs(30 * 24 * 60 * 60);
const DAY_SECONDS: u64 = 24 * 60 * 60;
const NAMES: [&str; 3] = [
    "operational-v1.log",
    "operational-v1.1.log",
    "operational-v1.2.log",
];

// No free-text logging API, no request, identifier, error or path payloads.
#[derive(Clone, Copy)]
pub(crate) enum Event {
    Starting,
    Ready,
    Idle,
    Stopped,
    Failed,
    PeerRejected,
    SessionRejected,
}
impl Event {
    fn fields(self) -> (&'static str, &'static str) {
        match self {
            Self::Starting => ("info", "starting"),
            Self::Ready => ("info", "ready"),
            Self::Idle => ("info", "idle"),
            Self::Stopped => ("info", "stopped"),
            Self::Failed => ("error", "failed"),
            Self::PeerRejected => ("warn", "peer_rejected"),
            Self::SessionRejected => ("warn", "session_rejected"),
        }
    }
    fn record(self, now: SystemTime) -> io::Result<String> {
        let millis = now
            .duration_since(UNIX_EPOCH)
            .map_err(|_| invalid())?
            .as_millis();
        let timestamp_ms = u64::try_from(millis).map_err(|_| invalid())?;
        let (level, code) = self.fields();
        Ok(format!(
            "{{\"v\":1,\"timestamp_ms\":{timestamp_ms},\"level\":\"{level}\",\"event\":\"{code}\"}}\n"
        ))
    }
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid operational log state")
}
fn check_meta(meta: &Metadata, uid: u32) -> io::Result<()> {
    if !meta.is_file()
        || meta.uid() != uid
        || meta.mode() & 0o7777 != 0o600
        || meta.nlink() != 1
        || meta.len() > MAX_BYTES
    {
        return Err(invalid());
    }
    Ok(())
}
fn inspect(path: &Path, uid: u32) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            check_meta(&meta, uid)?;
            Ok(Some(meta))
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}
fn day(time: SystemTime) -> io::Result<u64> {
    Ok(time
        .duration_since(UNIX_EPOCH)
        .map_err(|_| invalid())?
        .as_secs()
        / DAY_SECONDS)
}
fn complete(path: &Path, meta: &Metadata, uid: u32) -> io::Result<bool> {
    if meta.len() == 0 {
        return Ok(true);
    }
    let mut file = File::open(path)?;
    check_meta(&file.metadata()?, uid)?;
    file.seek(SeekFrom::End(-1))?;
    let mut last = [0];
    file.read_exact(&mut last)?;
    Ok(last[0] == b'\n')
}

struct Store {
    paths: [PathBuf; 3],
    uid: u32,
}
impl Store {
    fn new(dir: &Path) -> Result<Self, ai_ipc::control::ControlError> {
        let dir = ai_ipc::linux::checked_directory(dir)?;
        Ok(Self {
            paths: NAMES.map(|name| dir.join(name)),
            uid: ai_ipc::linux::local_uid()?,
        })
    }
    fn append(&self, event: Event, now: SystemTime) -> io::Result<()> {
        let line = event.record(now)?;
        let size = u64::try_from(line.len()).map_err(|_| invalid())?;
        if size > MAX_BYTES {
            return Err(invalid());
        }
        // Preflight every reserved slot before any mutation. Never touch other paths.
        let mut slots = [
            inspect(&self.paths[0], self.uid)?,
            inspect(&self.paths[1], self.uid)?,
            inspect(&self.paths[2], self.uid)?,
        ];
        let mut expired = [false; 3];
        for (i, slot) in slots.iter().enumerate() {
            if let Some(meta) = slot {
                expired[i] = now
                    .duration_since(meta.modified()?)
                    .is_ok_and(|age| age >= RETENTION);
            }
        }
        for (i, is_expired) in expired.into_iter().enumerate() {
            if is_expired {
                fs::remove_file(&self.paths[i])?;
                slots[i] = None;
            }
        }
        if let Some(meta) = &slots[0] {
            let rotate = meta.len().saturating_add(size) > MAX_BYTES
                || day(now)? > day(meta.modified()?)?
                || !complete(&self.paths[0], meta, self.uid)?;
            if rotate {
                if slots[1].is_some() {
                    if slots[2].is_some() {
                        fs::remove_file(&self.paths[2])?;
                    }
                    fs::rename(&self.paths[1], &self.paths[2])?;
                }
                fs::rename(&self.paths[0], &self.paths[1])?;
                slots[0] = None;
            }
        }
        let mut options = OpenOptions::new();
        options.append(true);
        if slots[0].is_none() {
            options.create_new(true).mode(0o600);
        }
        let mut file = options.open(&self.paths[0])?;
        check_meta(&file.metadata()?, self.uid)?;
        file.write_all(line.as_bytes())?;
        // Technical diagnostics are best effort; not an fsync/durability contract.
        Ok(())
    }
}

/// Errors disable this optional sink for the rest of the process; no retry loop
/// or disclosure of filesystem errors. Diagnostic IPC and DB remain independent.
pub(crate) struct OperationalLog(Option<Store>);
impl OperationalLog {
    pub(crate) fn new(dir: &Path) -> Self {
        match Store::new(dir) {
            Ok(store) => Self(Some(store)),
            Err(_) => {
                eprintln!("operational diagnostics unavailable");
                Self(None)
            }
        }
    }
    pub(crate) fn record(&mut self, event: Event) {
        if let Some(store) = &self.0 {
            if store.append(event, SystemTime::now()).is_err() {
                self.0 = None;
                eprintln!("operational diagnostics unavailable");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    fn fixture() -> Result<(tempfile::TempDir, Store), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir_in("/tmp")?;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700))?;
        let store = Store::new(dir.path())?;
        Ok((dir, store))
    }
    fn private_file(path: &Path, content: &[u8]) -> io::Result<File> {
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        f.write_all(content)?;
        Ok(f)
    }
    #[tokio::test]
    async fn schema_and_private_append() -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, store) = fixture()?;
        let now = SystemTime::now();
        store.append(Event::Starting, now)?;
        store.append(Event::Ready, now)?;
        let raw = fs::read_to_string(&store.paths[0])?;
        assert_eq!(
            raw,
            Event::Starting.record(now)? + &Event::Ready.record(now)?
        );
        assert_eq!(fs::metadata(&store.paths[0])?.mode() & 0o777, 0o600);
        assert!(!store.paths[1].exists());
        Ok(())
    }
    #[tokio::test]
    async fn size_and_slots_are_bounded() -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, store) = fixture()?;
        for _ in 0..5 {
            if store.paths[0].exists() {
                fs::remove_file(&store.paths[0])?;
            }
            private_file(&store.paths[0], &vec![b'\n'; MAX_BYTES as usize])?;
            store.append(Event::Ready, SystemTime::now())?;
        }
        for path in &store.paths {
            assert!(fs::metadata(path)?.len() <= MAX_BYTES);
        }
        Ok(())
    }
    #[tokio::test]
    async fn expiry_and_daily_rotation() -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, store) = fixture()?;
        let now = SystemTime::now();
        let active = private_file(&store.paths[0], b"previous\n")?;
        active.set_modified(now - Duration::from_secs(DAY_SECONDS * 2))?;
        let old = private_file(&store.paths[2], b"expired\n")?;
        old.set_modified(now - Duration::from_secs(DAY_SECONDS * 31))?;
        store.append(Event::Ready, now)?;
        assert_eq!(fs::read(&store.paths[1])?, b"previous\n");
        assert!(!store.paths[2].exists());
        Ok(())
    }
    #[tokio::test]
    async fn incomplete_tail_is_not_extended() -> Result<(), Box<dyn std::error::Error>> {
        let (_dir, store) = fixture()?;
        private_file(&store.paths[0], b"partial")?;
        store.append(Event::Ready, SystemTime::now())?;
        assert_eq!(fs::read(&store.paths[1])?, b"partial");
        assert!(fs::read(&store.paths[0])?.ends_with(b"\n"));
        Ok(())
    }
    #[tokio::test]
    async fn oversized_slot_disables_sink_without_touching_existing_files()
    -> Result<(), Box<dyn std::error::Error>> {
        let (dir, store) = fixture()?;
        private_file(&store.paths[0], b"keep\n")?;
        let oversized = private_file(&store.paths[1], b"")?;
        oversized.set_len(MAX_BYTES + 1)?;
        let mut log = OperationalLog::new(dir.path());
        log.record(Event::Failed);
        assert!(log.0.is_none());
        fs::remove_file(&store.paths[1])?;
        log.record(Event::Ready);
        assert_eq!(fs::read(&store.paths[0])?, b"keep\n");
        Ok(())
    }
    #[tokio::test]
    async fn rejects_symlinks_hardlinks_and_unsafe_modes_before_mutation()
    -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::PermissionsExt;
        let (dir, store) = fixture()?;
        let target = dir.path().join("unrelated");
        private_file(&target, b"canary")?;
        private_file(&store.paths[0], b"keep\n")?;
        symlink(&target, &store.paths[2])?;
        assert!(store.append(Event::Ready, SystemTime::now()).is_err());
        fs::remove_file(&store.paths[2])?;
        fs::hard_link(&target, &store.paths[2])?;
        assert!(store.append(Event::Ready, SystemTime::now()).is_err());
        fs::remove_file(&store.paths[2])?;
        private_file(&store.paths[2], b"unsafe")?;
        fs::set_permissions(&store.paths[2], fs::Permissions::from_mode(0o644))?;
        assert!(store.append(Event::Ready, SystemTime::now()).is_err());
        assert_eq!(fs::read(&target)?, b"canary");
        assert_eq!(fs::read(&store.paths[0])?, b"keep\n");
        Ok(())
    }
}
