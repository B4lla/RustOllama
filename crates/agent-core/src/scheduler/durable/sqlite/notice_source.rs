//! Single authoritative delivery journal per cooperating local source root.
//! Never silently rebind or reset the cursor. Source and journal paths are
//! trusted, already private directories validated by the host. This is not
//! authentication or protection against hostile local writers / old binaries.
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
const LOCK: &str = "notice-source.lock";
const BINDING: &str = "notice-source.v1";
const MAX: u64 = 16384;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Existing,
    Bind,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Path,
    Busy,
    Unbound,
    Conflict,
    Invalid,
    Io,
}
type Result<T> = std::result::Result<T, Error>;
impl From<io::Error> for Error {
    fn from(_: io::Error) -> Self {
        Self::Io
    }
}
#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Binding {
    version: u32,
    source: PathBuf,
    journal: PathBuf,
}
fn checked(p: &Path, dir: bool) -> Result<fs::Metadata> {
    let m = fs::symlink_metadata(p)?;
    if m.file_type().is_symlink() || if dir { !m.is_dir() } else { !m.is_file() } {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if m.mode() & 0o077 != 0 || (!dir && m.nlink() != 1) {
            return Err(Error::Path);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return Err(Error::Path);
        }
    }
    Ok(m)
}
fn optional(p: &Path) -> Result<bool> {
    match fs::symlink_metadata(p) {
        Ok(_) => {
            checked(p, false)?;
            Ok(true)
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
fn canonical_dir(p: &Path) -> Result<PathBuf> {
    checked(p, true)?;
    let c = p.canonicalize()?;
    // Callers check lexical ancestors and platform ownership/ACLs.
    if !c.is_absolute() {
        return Err(Error::Path);
    }
    Ok(c)
}
fn read(p: &Path) -> Result<Binding> {
    let m = checked(p, false)?;
    if m.len() == 0 || m.len() > MAX {
        return Err(Error::Invalid);
    }
    let mut raw = Vec::new();
    File::open(p)?.take(MAX + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 != m.len() || raw.len() as u64 > MAX {
        return Err(Error::Invalid);
    }
    serde_json::from_slice(&raw).map_err(|_| Error::Invalid)
}
pub struct SourceLease {
    _lock: File,
    source: PathBuf,
}
impl SourceLease {
    /// Hold for the complete inspect/drain/resolve/install operation.
    /// Bind is explicit and permanent; never unlink or overwrite marker.
    /// A failed install after binding requires operator review.
    pub fn acquire(source: &Path, journal: &Path, mode: Mode) -> Result<Self> {
        let source = canonical_dir(source)?;
        let parent = canonical_dir(journal.parent().ok_or(Error::Path)?)?;
        let filename = journal.file_name().ok_or(Error::Path)?;
        if filename != "scheduler-notice.sqlite3" && filename != "notice-delivery.sqlite3" {
            return Err(Error::Path);
        }
        let journal = parent.join(filename);
        if journal == source.join("scheduler.sqlite3") {
            return Err(Error::Path);
        }
        let p = source.join(LOCK);
        optional(&p)?;
        let mut opts = OpenOptions::new();
        opts.read(true).write(true).create(true).truncate(false);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let f = opts.open(&p)?;
        checked(&p, false)?;
        fs2::FileExt::try_lock_exclusive(&f).map_err(|_| Error::Busy)?;
        let path = checked(&p, false)?;
        let handle = f.metadata()?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if (path.dev(), path.ino()) != (handle.dev(), handle.ino()) {
                return Err(Error::Path);
            }
        }
        #[cfg(not(unix))]
        {
            let _ = (path, handle);
        }
        let binding = Binding {
            version: 1,
            source: source.clone(),
            journal,
        };
        let marker = source.join(BINDING);
        if optional(&marker)? {
            if read(&marker)? != binding {
                return Err(Error::Conflict);
            }
        } else {
            if mode != Mode::Bind {
                return Err(Error::Unbound);
            }
            let raw = serde_json::to_vec(&binding).map_err(|_| Error::Invalid)?;
            if raw.len() as u64 > MAX {
                return Err(Error::Invalid);
            }
            let mut t = tempfile::NamedTempFile::new_in(&source)?;
            t.write_all(&raw)?;
            t.as_file().sync_all()?;
            t.persist_noclobber(&marker).map_err(|_| Error::Conflict)?;
            #[cfg(unix)]
            File::open(&source)?.sync_all()?;
            if read(&marker)? != binding {
                return Err(Error::Conflict);
            }
        }
        Ok(Self { _lock: f, source })
    }
    /// Keep a lease live even when the journal operation crosses awaits.
    pub fn source(&self) -> &Path {
        &self.source
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn private() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        d
    }
    #[test]
    #[allow(clippy::unwrap_used)]
    fn exclusive_binding_survives_reopen() {
        let src = private();
        let ext = private();
        let a = src.path().join("scheduler-notice.sqlite3");
        let b = ext.path().join("notice-delivery.sqlite3");
        assert!(matches!(
            SourceLease::acquire(src.path(), &a, Mode::Existing),
            Err(Error::Unbound)
        ));
        let l = SourceLease::acquire(src.path(), &a, Mode::Bind).unwrap();
        assert!(matches!(
            SourceLease::acquire(src.path(), &b, Mode::Bind),
            Err(Error::Busy)
        ));
        drop(l);
        assert!(matches!(
            SourceLease::acquire(src.path(), &b, Mode::Bind),
            Err(Error::Conflict)
        ));
        assert!(SourceLease::acquire(src.path(), &a, Mode::Existing).is_ok());
    }
    #[test]
    #[allow(clippy::unwrap_used)]
    fn corrupted_marker_fails_closed() {
        let src = private();
        let a = src.path().join("scheduler-notice.sqlite3");
        drop(SourceLease::acquire(src.path(), &a, Mode::Bind).unwrap());
        fs::write(src.path().join(BINDING), b"bad").unwrap();
        assert!(SourceLease::acquire(src.path(), &a, Mode::Bind).is_err());
    }
}
