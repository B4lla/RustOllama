//! Read-only Linux storage observations. Not an authorization or backup API.
use std::{
    fs::{self, File, Metadata},
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

const MOUNTINFO_LIMIT: u64 = 4 * 1024 * 1024;
const STATE_FILES: [&str; 5] = [
    "state.sqlite3",
    "state.sqlite3-wal",
    "state.sqlite3-shm",
    "state.sqlite3-journal",
    "instance.lock",
];

fn invalid() -> io::Error {
    io::Error::other("storage diagnostic rejected unsafe or ambiguous metadata")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MountKind {
    LocalCandidate,
    Volatile,
    Unknown,
}
impl MountKind {
    fn code(self) -> &'static str {
        match self {
            Self::LocalCandidate => "local_candidate",
            Self::Volatile => "volatile",
            Self::Unknown => "unknown",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Mount {
    kind: MountKind,
    read_only: bool,
}

// Linux mountinfo escapes whitespace and backslash as octal; reject all other
// escapes rather than silently treating a different mount as the ancestor.
fn unescape(raw: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        if raw[i] != b'\\' {
            out.push(raw[i]);
            i += 1;
            continue;
        }
        let value = match raw.get(i + 1..i + 4) {
            Some(b"040") => b' ',
            Some(b"011") => b'\t',
            Some(b"012") => b'\n',
            Some(b"134") => b'\\',
            _ => return Err(invalid()),
        };
        out.push(value);
        i += 4;
    }
    Ok(out)
}
fn option(raw: &[u8], name: &[u8]) -> bool {
    raw.split(|b| *b == b',').any(|v| v == name)
}
fn mount_for(raw: &[u8], path: &Path) -> io::Result<Mount> {
    let mut best: Option<(usize, Mount)> = None;
    let mut ambiguous = false;
    for line in raw.split(|b| *b == b'\n').filter(|line| !line.is_empty()) {
        let fields: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
        let sep = fields.iter().position(|v| *v == b"-").ok_or_else(invalid)?;
        if sep < 6 || fields.len() != sep + 4 {
            return Err(invalid());
        }
        let point = unescape(fields[4])?;
        let mount_path = Path::new(std::ffi::OsStr::from_bytes(&point));
        if !mount_path.is_absolute() {
            return Err(invalid());
        }
        if !path.starts_with(mount_path) {
            continue;
        }
        let size = point.len();
        if let Some((length, _)) = best {
            if size < length {
                continue;
            }
            if size == length {
                ambiguous = true;
                continue;
            }
        }
        let root = unescape(fields[3])?;
        // A filesystem label is only an observation; even ext4 can sit on
        // remote block devices. Non-root mounts and unfamiliar FS stay unknown.
        let kind = match fields[sep + 1] {
            b"tmpfs" | b"ramfs" => MountKind::Volatile,
            b"ext4" | b"xfs" | b"btrfs" | b"f2fs" if root.as_slice() == b"/" => {
                MountKind::LocalCandidate
            }
            _ => MountKind::Unknown,
        };
        let read_only = option(fields[5], b"ro")
            || option(fields[sep + 3], b"ro")
            || !option(fields[5], b"rw")
            || !option(fields[sep + 3], b"rw");
        best = Some((size, Mount { kind, read_only }));
        ambiguous = false;
    }
    if ambiguous {
        return Err(invalid());
    }
    best.map(|(_, mount)| mount).ok_or_else(invalid)
}
fn mountinfo() -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open("/proc/self/mountinfo")?
        .take(MOUNTINFO_LIMIT + 1)
        .read_to_end(&mut data)?;
    if data.len() as u64 > MOUNTINFO_LIMIT {
        return Err(invalid());
    }
    Ok(data)
}
fn private_file(meta: &Metadata, uid: u32) -> bool {
    meta.is_file() && meta.uid() == uid && meta.nlink() == 1 && meta.mode() & 0o7077 == 0
}
#[derive(Debug, PartialEq, Eq)]
struct State {
    database_present: bool,
    sidecars: u8,
    observed_bytes: u64,
    private_modes: bool,
}
fn state_files(dir: &Path, uid: u32) -> io::Result<State> {
    let mut state = State {
        database_present: false,
        sidecars: 0,
        observed_bytes: 0,
        private_modes: true,
    };
    for (index, name) in STATE_FILES.iter().enumerate() {
        let meta = match fs::symlink_metadata(dir.join(name)) {
            Ok(m) => m,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e),
        };
        if !meta.is_file() || meta.uid() != uid || meta.nlink() != 1 {
            return Err(invalid());
        }
        state.private_modes &= private_file(&meta, uid);
        if index == 0 {
            state.database_present = true;
        } else if index < 4 {
            state.sidecars += 1;
        }
        state.observed_bytes = state
            .observed_bytes
            .checked_add(meta.len())
            .ok_or_else(invalid)?;
    }
    Ok(state)
}
fn disjoint(a: &Path, b: &Path, am: &Metadata, bm: &Metadata) -> bool {
    !a.starts_with(b) && !b.starts_with(a) && (am.dev(), am.ino()) != (bm.dev(), bm.ino())
}
struct Directory {
    path: PathBuf,
    meta: Metadata,
    mount: Mount,
    available: u64,
    total: u64,
}
fn inspect(dir: &Path, mounts: &[u8]) -> Result<Directory, Box<dyn std::error::Error>> {
    let path = ai_ipc::linux::checked_directory(dir)?;
    let meta = fs::symlink_metadata(&path)?;
    let mount = mount_for(mounts, &path)?;
    let available = fs2::available_space(&path)?;
    let total = fs2::total_space(&path)?;
    if available > total {
        return Err(invalid().into());
    }
    Ok(Directory {
        path,
        meta,
        mount,
        available,
        total,
    })
}
fn candidate(source: &Directory, target: &Directory, state: &State) -> bool {
    disjoint(&source.path, &target.path, &source.meta, &target.meta)
        && source.mount.kind == MountKind::LocalCandidate
        && !source.mount.read_only
        && target.mount.kind == MountKind::LocalCandidate
        && !target.mount.read_only
        && source.meta.mode() & 0o7777 == 0o700
        && target.meta.mode() & 0o7777 == 0o700
        && state.database_present
        && state.private_modes
        && target.available >= state.observed_bytes
}
fn print_directory(label: &str, dir: &Directory) {
    println!(
        "{label}_mount={} {label}_read_only={} {label}_available_bytes={} {label}_total_bytes={} {label}_mode_0700={}",
        dir.mount.kind.code(),
        dir.mount.read_only,
        dir.available,
        dir.total,
        dir.meta.mode() & 0o7777 == 0o700
    );
}
pub fn report(data: &Path, backup: Option<&Path>) -> Result<(), Box<dyn std::error::Error>> {
    let uid = ai_ipc::linux::local_uid()?;
    let mounts = mountinfo()?;
    let source = inspect(data, &mounts)?;
    let state = state_files(&source.path, uid)?;
    print_directory("data", &source);
    println!(
        "database_present={} sidecars={} observed_state_bytes={} private_file_modes={} orphan_sidecars={}",
        state.database_present,
        state.sidecars,
        state.observed_bytes,
        state.private_modes,
        !state.database_present && state.sidecars > 0
    );
    if let Some(path) = backup {
        let target = inspect(path, &mounts)?;
        print_directory("backup", &target);
        println!(
            "directories_disjoint={} same_device={} observed_bytes_fit={} backup_candidate={} backup_authorized=false",
            disjoint(&source.path, &target.path, &source.meta, &target.meta),
            source.meta.dev() == target.meta.dev(),
            target.available >= state.observed_bytes,
            candidate(&source, &target, &state)
        );
    }
    println!("observation_only=true backup_service=unavailable");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    const ROOT: &[u8] = b"1 0 8:1 / / rw - ext4 /dev/a rw\n";
    #[test]
    fn longest_mount_and_component_boundary() -> io::Result<()> {
        let raw = [ROOT, b"2 1 0:1 / /data rw - tmpfs tmpfs rw\n"].concat();
        assert_eq!(
            mount_for(&raw, Path::new("/data/a"))?.kind,
            MountKind::Volatile
        );
        assert_eq!(
            mount_for(&raw, Path::new("/database"))?.kind,
            MountKind::LocalCandidate
        );
        Ok(())
    }
    #[test]
    fn escaped_mount_and_read_only_superblock() -> io::Result<()> {
        let raw = [ROOT, b"2 1 8:2 / /backup\\040dir rw - xfs /dev/b ro\n"].concat();
        assert_eq!(
            mount_for(&raw, Path::new("/backup dir"))?,
            Mount {
                kind: MountKind::LocalCandidate,
                read_only: true
            }
        );
        assert!(unescape(b"/bad\\001").is_err());
        Ok(())
    }
    #[test]
    fn unknown_and_ambiguous_mounts() -> io::Result<()> {
        let raw = [ROOT, b"2 1 8:1 /sub /backup rw - ext4 /dev/a rw\n"].concat();
        assert_eq!(
            mount_for(&raw, Path::new("/backup"))?.kind,
            MountKind::Unknown
        );
        assert!(mount_for(&[ROOT, ROOT].concat(), Path::new("/a")).is_err());
        assert!(mount_for(b"malformed", Path::new("/a")).is_err());
        Ok(())
    }
    #[test]
    fn state_observation_no_create_or_follow() -> Result<(), Box<dyn std::error::Error>> {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let root = tempfile::tempdir()?;
        let uid = fs::metadata(root.path())?.uid();
        assert_eq!(state_files(root.path(), uid)?.observed_bytes, 0);
        assert_eq!(fs::read_dir(root.path())?.count(), 0);
        let path = root.path().join(STATE_FILES[0]);
        fs::write(&path, b"fixture")?;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
        assert!(state_files(root.path(), uid)?.private_modes);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        assert!(!state_files(root.path(), uid)?.private_modes);
        let sidecar = root.path().join(STATE_FILES[1]);
        fs::hard_link(&path, &sidecar)?;
        assert!(state_files(root.path(), uid).is_err());
        fs::remove_file(&sidecar)?;
        symlink(&path, &sidecar)?;
        assert!(state_files(root.path(), uid).is_err());
        Ok(())
    }
    #[test]
    fn candidate_does_not_authorize_backup() -> io::Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let root = tempfile::tempdir()?;
        let a = root.path().join("a");
        let b = root.path().join("b");
        fs::create_dir(&a)?;
        fs::create_dir(&b)?;
        fs::set_permissions(&a, fs::Permissions::from_mode(0o700))?;
        fs::set_permissions(&b, fs::Permissions::from_mode(0o700))?;
        let mount = Mount {
            kind: MountKind::LocalCandidate,
            read_only: false,
        };
        let source = Directory {
            meta: fs::metadata(&a)?,
            path: a,
            mount,
            available: 20,
            total: 40,
        };
        let mut target = Directory {
            meta: fs::metadata(&b)?,
            path: b,
            mount,
            available: 20,
            total: 40,
        };
        let mut state = State {
            database_present: true,
            sidecars: 1,
            observed_bytes: 20,
            private_modes: true,
        };
        assert!(candidate(&source, &target, &state));
        target.available = 19;
        assert!(!candidate(&source, &target, &state));
        target.available = 20;
        target.mount.kind = MountKind::Unknown;
        assert!(!candidate(&source, &target, &state));
        target.mount = mount;
        state.private_modes = false;
        assert!(!candidate(&source, &target, &state));
        Ok(())
    }
    #[test]
    fn rejects_nested_and_alias_directories() -> io::Result<()> {
        let root = tempfile::tempdir()?;
        let a = root.path().join("a");
        let b = root.path().join("b");
        let child = a.join("child");
        fs::create_dir_all(&child)?;
        fs::create_dir(&b)?;
        let am = fs::metadata(&a)?;
        let bm = fs::metadata(&b)?;
        let cm = fs::metadata(&child)?;
        assert!(disjoint(&a, &b, &am, &bm));
        assert!(!disjoint(&a, &child, &am, &cm));
        assert!(!disjoint(&a, &b, &am, &am));
        Ok(())
    }
}
