//! Local append-only anchor store, separate from the profile journal.
//! NOT a hardware monotonic counter, vault or protection against rollback
//! of both files. The principal must independently review directory/file
//! ownership, ACLs (especially Windows), aliases, backup and durability.
//! The caller supplies an independently known minimum anchor on reopening.
use super::{
    checkpoint::Anchor,
    profile_journal::{AnchorStore, Error, Journal},
};
use crate::lifecycle::Digest;
use fs2::FileExt;
use sha2::{Digest as _, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"RAANCH01";
const HEADER: usize = 80;
const RECORD: usize = 72;
const MAX_RECORDS: usize = 16384;
const MAX_BYTES: usize = HEADER + MAX_RECORDS * RECORD;

fn hash(bytes: &[u8]) -> Digest {
    Sha256::digest(bytes).into()
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}
fn anchor_bytes(a: Anchor) -> [u8; 40] {
    let mut b = [0; 40];
    b[..8].copy_from_slice(&a.sequence.to_le_bytes());
    b[8..].copy_from_slice(&a.tail);
    b
}
fn decode_anchor(b: &[u8]) -> Result<Anchor, Error> {
    if b.len() != 40 {
        return Err(Error::Integrity);
    }
    let a = Anchor {
        sequence: u64::from_le_bytes(b[..8].try_into().map_err(|_| Error::Integrity)?),
        tail: b[8..].try_into().map_err(|_| Error::Integrity)?,
    };
    if !nonzero(a.tail) {
        return Err(Error::Integrity);
    }
    Ok(a)
}
fn record_hash(previous: Digest, next: Anchor) -> Digest {
    let mut h = Sha256::new();
    h.update(b"rust-ai/codex-anchor-record/v1");
    h.update(previous);
    h.update(anchor_bytes(next));
    h.finalize().into()
}
fn header(id: Digest, initial: Anchor) -> Result<[u8; HEADER], Error> {
    if !nonzero(id) || !nonzero(initial.tail) || initial.sequence != 0 {
        return Err(Error::Review);
    }
    let mut out = [0; HEADER];
    out[..8].copy_from_slice(MAGIC);
    out[8..40].copy_from_slice(&id);
    out[40..].copy_from_slice(&anchor_bytes(initial));
    Ok(out)
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Scan {
    head: Anchor,
    checksum: Digest,
    length: usize,
}
fn scan(bytes: &[u8], id: Digest, minimum: Anchor) -> Result<Scan, Error> {
    if bytes.len() < HEADER
        || bytes.len() > MAX_BYTES
        || (bytes.len() - HEADER) % RECORD != 0
        || &bytes[..8] != MAGIC
        || bytes[8..40] != id
    {
        return Err(Error::Integrity);
    }
    let mut head = decode_anchor(&bytes[40..HEADER])?;
    if head.sequence != 0 {
        return Err(Error::Integrity);
    }
    let mut checksum = hash(&bytes[..HEADER]);
    let mut found = head == minimum;
    for record in bytes[HEADER..].chunks_exact(RECORD) {
        let next = decode_anchor(&record[..40])?;
        if head.sequence.checked_add(1) != Some(next.sequence) || next.tail == head.tail {
            return Err(Error::Integrity);
        }
        let expected = record_hash(checksum, next);
        if record[40..] != expected {
            return Err(Error::Integrity);
        }
        head = next;
        checksum = expected;
        found |= head == minimum;
    }
    if !found {
        return Err(Error::Stale);
    }
    Ok(Scan {
        head,
        checksum,
        length: bytes.len(),
    })
}

/// A trusted host must independently verify these paths on each access.
/// Implementations must verify the live handle as well as the pathname,
/// reject unsafe ownership/ACLs/aliases and assure durable directory setup.
/// A bool from IPC or a provider is not acceptable.
pub trait Protection {
    fn review(&mut self, path: &Path, file: &File) -> Result<(), Error>;
}

fn checked_path(path: &Path, file: &File) -> Result<(), Error> {
    let parent = path.parent().ok_or(Error::Path)?;
    if !path.is_absolute()
        || fs::canonicalize(parent).map_err(|_| Error::Path)? != parent
        || fs::symlink_metadata(path)
            .map_err(|_| Error::Path)?
            .file_type()
            .is_symlink()
        || fs::canonicalize(path).map_err(|_| Error::Path)? != path
    {
        return Err(Error::Path);
    }
    let a = fs::metadata(path).map_err(|_| Error::Path)?;
    let b = file.metadata().map_err(|_| Error::Io)?;
    if !a.is_file() || !b.is_file() || a.len() != b.len() {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dir = fs::metadata(parent).map_err(|_| Error::Path)?;
        if a.dev() != b.dev()
            || a.ino() != b.ino()
            || b.nlink() != 1
            || b.mode() & 0o077 != 0
            || dir.mode() & 0o077 != 0
            || dir.uid() != b.uid()
        {
            return Err(Error::Path);
        }
    }
    Ok(())
}
fn read_bounded(file: &mut File) -> Result<Vec<u8>, Error> {
    file.seek(SeekFrom::Start(0)).map_err(|_| Error::Io)?;
    let mut data = Vec::new();
    (&mut *file)
        .take((MAX_BYTES + 1) as u64)
        .read_to_end(&mut data)
        .map_err(|_| Error::Io)?;
    if data.len() > MAX_BYTES {
        return Err(Error::Limit);
    }
    Ok(data)
}

/// Exclusive writer/readback lease. Any I/O or integrity ambiguity latches
/// the instance unusable. Never truncate, repair or silently replace it.
pub struct FileAnchorStore<P: Protection> {
    path: PathBuf,
    file: File,
    id: Digest,
    protection: P,
    known: Scan,
    poisoned: bool,
}
impl<P: Protection> FileAnchorStore<P> {
    /// Explicit new-store initialization only, after independently verified
    /// directory setup. The initial head must be the new journal's genesis.
    pub fn create(
        path: &Path,
        id: Digest,
        initial: Anchor,
        mut protection: P,
    ) -> Result<Self, Error> {
        let bytes = header(id, initial)?;
        let parent = path.parent().ok_or(Error::Path)?;
        if !path.is_absolute() || fs::canonicalize(parent).map_err(|_| Error::Path)? != parent {
            return Err(Error::Path);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::MetadataExt;
            if fs::metadata(parent).map_err(|_| Error::Path)?.mode() & 0o077 != 0 {
                return Err(Error::Path);
            }
        }
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(path).map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        checked_path(path, &file)?;
        protection.review(path, &file)?;
        file.write_all(&bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| Error::Uncertain)?;
        #[cfg(unix)]
        File::open(parent)
            .and_then(|dir| dir.sync_all())
            .map_err(|_| Error::Uncertain)?;
        protection.review(path, &file)?;
        let known = scan(&read_bounded(&mut file)?, id, initial)?;
        Ok(Self {
            path: path.into(),
            file,
            id,
            protection,
            known,
            poisoned: false,
        })
    }

    /// The minimum must come from an independent trusted observation,
    /// never be inferred from this file. Older known prefixes are allowed
    /// only if the entire chain validates; check_journal is mandatory.
    pub fn open(
        path: &Path,
        id: Digest,
        minimum: Anchor,
        mut protection: P,
    ) -> Result<Self, Error> {
        if !nonzero(id) || !path.is_absolute() || !nonzero(minimum.tail) {
            return Err(Error::Review);
        }
        if fs::symlink_metadata(path)
            .map_err(|_| Error::Path)?
            .file_type()
            .is_symlink()
        {
            return Err(Error::Path);
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(path)
            .map_err(|_| Error::Io)?;
        FileExt::try_lock_exclusive(&file).map_err(|_| Error::Busy)?;
        checked_path(path, &file)?;
        protection.review(path, &file)?;
        let known = scan(&read_bounded(&mut file)?, id, minimum)?;
        Ok(Self {
            path: path.into(),
            file,
            id,
            protection,
            known,
            poisoned: false,
        })
    }

    /// Require exact equality, not merely a valid chain. A journal append
    /// followed by failed anchor publication requires explicit recovery.
    /// Drop and reopen both handles with an independent floor before
    /// inspecting Journal::anchor_recovery_plan. Do not retry on this
    /// poisoned instance or infer the floor from the divergent files.
    pub fn check_journal(&mut self, journal: &Journal) -> Result<Anchor, Error> {
        let head = self.current()?;
        if journal.anchor()? != head {
            self.poisoned = true;
            return Err(Error::Uncertain);
        }
        Ok(head)
    }
    fn observe(&mut self) -> Result<Scan, Error> {
        checked_path(&self.path, &self.file)?;
        self.protection.review(&self.path, &self.file)?;
        scan(&read_bounded(&mut self.file)?, self.id, self.known.head)
    }
}
impl<P: Protection> AnchorStore for FileAnchorStore<P> {
    fn current(&mut self) -> Result<Anchor, Error> {
        if self.poisoned {
            return Err(Error::Uncertain);
        }
        self.poisoned = true;
        let observed = self.observe()?;
        // Exclusive writer: any unexpected change is uncertainty.
        if observed != self.known {
            return Err(Error::Uncertain);
        }
        self.poisoned = false;
        Ok(observed.head)
    }
    fn compare_and_swap(&mut self, previous: Anchor, next: Anchor) -> Result<(), Error> {
        let current = self.current()?;
        if current != previous
            || current.sequence.checked_add(1) != Some(next.sequence)
            || !nonzero(next.tail)
            || current.tail == next.tail
        {
            return Err(Error::Stale);
        }
        if self.known.length + RECORD > MAX_BYTES {
            return Err(Error::Limit);
        }
        let checksum = record_hash(self.known.checksum, next);
        let mut bytes = [0; RECORD];
        bytes[..40].copy_from_slice(&anchor_bytes(next));
        bytes[40..].copy_from_slice(&checksum);
        self.poisoned = true;
        self.file
            .seek(SeekFrom::End(0))
            .map_err(|_| Error::Uncertain)?;
        self.file
            .write_all(&bytes)
            .and_then(|_| self.file.sync_all())
            .map_err(|_| Error::Uncertain)?;
        let expected = Scan {
            head: next,
            checksum,
            length: self.known.length + RECORD,
        };
        if self.observe().map_err(|_| Error::Uncertain)? != expected {
            return Err(Error::Uncertain);
        }
        self.known = expected;
        self.poisoned = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    struct Fixture;
    impl Protection for Fixture {
        fn review(&mut self, _: &Path, _: &File) -> Result<(), Error> {
            Ok(())
        }
    }
    fn a(sequence: u64, byte: u8) -> Anchor {
        Anchor {
            sequence,
            tail: [byte; 32],
        }
    }
    fn directory() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        d
    }
    #[test]
    fn exclusive_cas_reopen_and_rollback_floor() {
        let dir = directory();
        let path = dir.path().canonicalize().unwrap().join("anchor");
        let mut s = FileAnchorStore::create(&path, [9; 32], a(0, 1), Fixture).unwrap();
        assert!(FileAnchorStore::open(&path, [9; 32], a(0, 1), Fixture).is_err());
        let old = fs::read(&path).unwrap();
        assert!(s.compare_and_swap(a(0, 1), a(2, 2)).is_err());
        s.compare_and_swap(a(0, 1), a(1, 2)).unwrap();
        assert_eq!(s.current().unwrap(), a(1, 2));
        assert!(s.compare_and_swap(a(0, 1), a(1, 3)).is_err());
        drop(s);
        let mut s = FileAnchorStore::open(&path, [9; 32], a(1, 2), Fixture).unwrap();
        assert_eq!(s.current().unwrap(), a(1, 2));
        drop(s);
        fs::write(&path, old).unwrap();
        assert!(FileAnchorStore::open(&path, [9; 32], a(1, 2), Fixture).is_err());
    }
    #[test]
    fn rejects_torn_record_corruption_and_wrong_identity() {
        let dir = directory();
        let path = dir.path().canonicalize().unwrap().join("anchor");
        let mut s = FileAnchorStore::create(&path, [9; 32], a(0, 1), Fixture).unwrap();
        s.compare_and_swap(a(0, 1), a(1, 2)).unwrap();
        drop(s);
        assert!(FileAnchorStore::open(&path, [8; 32], a(0, 1), Fixture).is_err());
        let mut bytes = fs::read(&path).unwrap();
        bytes[HEADER + 10] ^= 1;
        fs::write(&path, &bytes).unwrap();
        assert!(FileAnchorStore::open(&path, [9; 32], a(0, 1), Fixture).is_err());
        bytes.pop();
        fs::write(&path, bytes).unwrap();
        assert!(FileAnchorStore::open(&path, [9; 32], a(0, 1), Fixture).is_err());
    }
    #[test]
    fn journal_mismatch_latches_uncertainty() {
        let dir = directory();
        let root = dir.path().canonicalize().unwrap();
        let journal = Journal::create(&root.join("journal"), [9; 32]).unwrap();
        let head = journal.anchor().unwrap();
        let mut s = FileAnchorStore::create(&root.join("anchor"), [9; 32], head, Fixture).unwrap();
        assert_eq!(s.check_journal(&journal).unwrap(), head);
        let next = a(1, 2);
        s.compare_and_swap(head, next).unwrap();
        assert_eq!(s.check_journal(&journal), Err(Error::Uncertain));
        assert_eq!(s.current(), Err(Error::Uncertain));
    }
}
