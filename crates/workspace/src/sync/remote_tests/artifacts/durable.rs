//! One bounded private Unix slot for an exact authenticated test dispatch.
//! Persisted bytes are evidence, not a restored lease, test success or
//! authorization. The caller owns slot quotas across jobs, retention,
//! redaction, process reconciliation and authorization on every operation.
use super::super::{Error, Hash, MAX_OUTPUT, Report, Start, Termination, field};
use super::{Kind, Package, Receiver, digest, references};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File, OpenOptions},
    io::{self, Write},
    path::{Path, PathBuf},
};

const MAGIC: &[u8; 8] = b"RUSTAR01";
const HEADER: usize = 40;
const MAX_RECORD: usize = MAX_OUTPUT as usize + 256;
const KINDS: [Kind; 3] = [Kind::Logs, Kind::Junit, Kind::Coverage];

#[derive(Debug)]
pub enum StoreError {
    Storage(crate::Error),
    Protocol(Error),
    Corrupt,
    Conflict,
    Unsupported,
}
impl From<crate::Error> for StoreError {
    fn from(e: crate::Error) -> Self {
        Self::Storage(e)
    }
}
impl From<io::Error> for StoreError {
    fn from(e: io::Error) -> Self {
        Self::Storage(e.into())
    }
}
impl From<Error> for StoreError {
    fn from(e: Error) -> Self {
        Self::Protocol(e)
    }
}
type Result<T> = std::result::Result<T, StoreError>;

/// Bind all Start fields, including the original incarnation, fence,
/// revision and deadline. Restart never silently adopts a new dispatch.
fn start_key(start: &Start) -> Hash {
    let l = &start.lease;
    let mut h = Sha256::new();
    field(&mut h, b"rustollama-test-artifact-start-v1");
    for value in [
        l.scope.workspace,
        l.scope.project,
        l.scope.policy,
        l.scope.epoch,
        l.node.id,
        l.node.epoch,
        l.revision,
        start.profile,
        start.environment,
        start.environment_evidence,
    ] {
        field(&mut h, &value);
    }
    field(&mut h, l.job.as_bytes());
    for n in [
        l.incarnation,
        l.sequence,
        l.fence,
        l.deadline_ms,
        l.logical_bytes,
    ] {
        field(&mut h, &n.to_be_bytes());
    }
    h.finalize().into()
}
/// Exact report binding also covers termination, counts and timing, not
/// only the artifact digests. Does not verify semantic correctness.
fn report_key(report: &Report) -> Hash {
    let mut h = Sha256::new();
    field(&mut h, b"rustollama-test-artifact-report-v1");
    field(&mut h, &start_key(&report.start));
    field(&mut h, &report.evidence);
    field(&mut h, &report.duration_ms.to_be_bytes());
    match report.termination {
        Termination::Exit(code) => {
            field(&mut h, &[0]);
            field(&mut h, &code.to_be_bytes());
        }
        Termination::Timeout => field(&mut h, &[1]),
        Termination::Cancelled => field(&mut h, &[2]),
        Termination::InfrastructureError => field(&mut h, &[3]),
    }
    if let Some(counts) = report.counts {
        field(&mut h, &[1]);
        for n in [counts.passed, counts.failed, counts.skipped] {
            field(&mut h, &n.to_be_bytes());
        }
    } else {
        field(&mut h, &[0]);
    }
    for (_, reference) in references(report) {
        if let Some(a) = reference {
            field(&mut h, &[1]);
            field(&mut h, &a.sha256);
            field(&mut h, &a.bytes.to_be_bytes());
        } else {
            field(&mut h, &[0]);
        }
    }
    h.finalize().into()
}
#[derive(PartialEq, Eq)]
struct Record {
    start: Hash,
    report: Option<Hash>,
    streams: BTreeMap<Kind, Vec<u8>>,
}
impl Record {
    fn payload(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        out.extend_from_slice(&self.start);
        match self.report {
            Some(h) => {
                out.push(1);
                out.extend_from_slice(&h);
            }
            None => out.push(0),
        }
        let mut total = 0u64;
        for kind in KINDS {
            if let Some(bytes) = self.streams.get(&kind) {
                total = total
                    .checked_add(bytes.len() as u64)
                    .ok_or(Error::Overflow)?;
                if total > MAX_OUTPUT {
                    return Err(Error::Limit.into());
                }
                out.push(1);
                out.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
                out.extend_from_slice(bytes);
            } else {
                out.push(0);
            }
        }
        Ok(out)
    }
    fn parse(mut bytes: &[u8]) -> Result<Self> {
        fn take<'a>(input: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
            if n > input.len() {
                return Err(StoreError::Corrupt);
            }
            let (head, tail) = input.split_at(n);
            *input = tail;
            Ok(head)
        }
        fn hash(input: &mut &[u8]) -> Result<Hash> {
            take(input, 32)?.try_into().map_err(|_| StoreError::Corrupt)
        }
        let start = hash(&mut bytes)?;
        let report = match take(&mut bytes, 1)?[0] {
            0 => None,
            1 => Some(hash(&mut bytes)?),
            _ => return Err(StoreError::Corrupt),
        };
        let mut streams = BTreeMap::new();
        let mut total = 0u64;
        for kind in KINDS {
            match take(&mut bytes, 1)?[0] {
                0 => {}
                1 => {
                    let n = u64::from_be_bytes(
                        take(&mut bytes, 8)?
                            .try_into()
                            .map_err(|_| StoreError::Corrupt)?,
                    );
                    total = total.checked_add(n).ok_or(StoreError::Corrupt)?;
                    if total > MAX_OUTPUT {
                        return Err(StoreError::Corrupt);
                    }
                    streams.insert(kind, take(&mut bytes, n as usize)?.to_vec());
                }
                _ => return Err(StoreError::Corrupt),
            }
        }
        if !bytes.is_empty() {
            return Err(StoreError::Corrupt);
        }
        Ok(Self {
            start,
            report,
            streams,
        })
    }
    fn extends(&self, previous: &Self) -> bool {
        self.start == previous.start
            && previous.streams.iter().all(|(kind, bytes)| {
                self.streams
                    .get(kind)
                    .is_some_and(|next| next.starts_with(bytes))
            })
    }
}
fn private_file(path: &Path) -> Result<bool> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    crate::plain(&meta)?;
    if !meta.is_file() {
        return Err(StoreError::Corrupt);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(StoreError::Corrupt);
        }
    }
    Ok(true)
}
/// A cooperating host owns one slot in an existing trusted private
/// directory outside source/overlay roots. Windows durable publication is
/// intentionally unsupported until directory durability and ACLs exist.
pub struct Store {
    root: PathBuf,
    _lock: File,
}
impl Store {
    pub fn open(root: &Path, authorized: bool) -> Result<Self> {
        if !cfg!(unix) {
            return Err(StoreError::Unsupported);
        }
        if !authorized {
            return Err(Error::Scope.into());
        }
        let root = crate::private_dir(root)?;
        crate::sync::snapshot::private_directory(&root).map_err(|_| StoreError::Corrupt)?;
        let path = root.join("artifacts.lock");
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let lock = match options.open(&path) {
            Ok(lock) => lock,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if !private_file(&path)? {
                    return Err(StoreError::Corrupt);
                }
                OpenOptions::new().read(true).write(true).open(&path)?
            }
            Err(e) => return Err(e.into()),
        };
        fs2::FileExt::try_lock_exclusive(&lock).map_err(|e| {
            if e.raw_os_error() == fs2::lock_contended_error().raw_os_error() {
                crate::Error::Busy
            } else {
                crate::Error::Io(e)
            }
        })?;
        let store = Self { root, _lock: lock };
        store.read()?;
        Ok(store)
    }
    fn path(&self) -> PathBuf {
        self.root.join("artifacts.record")
    }
    fn read(&self) -> Result<Option<Record>> {
        let path = self.path();
        if !private_file(&path)? {
            return Ok(None);
        }
        let raw = crate::read_bounded(&path, MAX_RECORD)?;
        if raw.len() < HEADER || &raw[..8] != MAGIC {
            return Err(StoreError::Corrupt);
        }
        let expected: Hash = raw[8..40].try_into().map_err(|_| StoreError::Corrupt)?;
        if digest(&raw[HEADER..]) != expected {
            return Err(StoreError::Corrupt);
        }
        Ok(Some(Record::parse(&raw[HEADER..])?))
    }
    fn write(&self, record: &Record) -> Result<()> {
        let prior = self.read()?;
        if let Some(old) = &prior {
            if old == record {
                // Re-establish durability even if the previous fsync failed.
                File::open(self.path())?.sync_all()?;
                crate::sync_directory(&self.root)?;
                return Ok(());
            }
            if old.report.is_some() || !record.extends(old) {
                return Err(StoreError::Conflict);
            }
        }
        let payload = record.payload()?;
        if payload.len() > MAX_RECORD - HEADER {
            return Err(Error::Limit.into());
        }
        let mut temp = tempfile::NamedTempFile::new_in(&self.root)?;
        temp.write_all(MAGIC)?;
        temp.write_all(&digest(&payload))?;
        temp.write_all(&payload)?;
        temp.as_file().sync_all()?;
        if prior.is_some() {
            temp.persist(self.path()).map_err(|e| e.error)?;
        } else {
            temp.persist_noclobber(self.path()).map_err(|e| e.error)?;
        }
        crate::sync_directory(&self.root)?;
        Ok(())
    }
    /// Save a non-regressing prefix. An error after rename requires
    /// reopening and inspecting the authoritative prefix before retry.
    pub fn save(&mut self, receiver: &Receiver, start: &Start, authorized: bool) -> Result<()> {
        receiver.check(start, authorized)?;
        self.write(&Record {
            start: start_key(start),
            report: None,
            streams: receiver.streams.clone(),
        })
    }
    /// Recover only the same authenticated dispatch; a new lease cannot
    /// inherit output from a previous run. Caller reconciles job authority.
    pub fn restore(
        &self,
        start: &Start,
        authorized: bool,
        authority_reconciled: bool,
    ) -> Result<Option<Receiver>> {
        if !authorized || !authority_reconciled {
            return Err(Error::Scope.into());
        }
        let Some(record) = self.read()? else {
            return Ok(None);
        };
        if record.start != start_key(start) || record.report.is_some() {
            return Err(StoreError::Conflict);
        }
        let total = record.streams.values().map(|b| b.len() as u64).sum();
        Ok(Some(Receiver {
            start: start.clone(),
            streams: record.streams,
            total,
        }))
    }
    /// Verify final presence, sizes and digests before marking the record
    /// sealed. Does not certify execution, counts or current revision.
    pub fn seal(&mut self, package: &Package, report: &Report, authorized: bool) -> Result<()> {
        if !authorized {
            return Err(Error::Scope.into());
        }
        package.verify(report)?;
        self.write(&Record {
            start: start_key(&report.start),
            report: Some(report_key(report)),
            streams: package.streams.clone(),
        })
    }
    /// Reopen a sealed record with the exact authenticated Report, then
    /// reverify every byte. Never infer a report from disk metadata alone.
    pub fn load(&self, report: &Report, authorized: bool) -> Result<Option<Package>> {
        if !authorized {
            return Err(Error::Scope.into());
        }
        let Some(record) = self.read()? else {
            return Ok(None);
        };
        if record.start != start_key(&report.start) || record.report != Some(report_key(report)) {
            return Err(StoreError::Conflict);
        }
        let package = Package {
            start: report.start.clone(),
            streams: record.streams,
        };
        package.verify(report)?;
        Ok(Some(package))
    }
    /// Explicit scoped retirement, even after expiry; host independently
    /// verifies that retention and outstanding readers permit deletion.
    /// No GC, no cross-job lookup and no deletion of corrupt records.
    pub fn discard(
        &mut self,
        start: &Start,
        authorized: bool,
        retention_released: bool,
    ) -> Result<bool> {
        if !authorized || !retention_released {
            return Err(Error::Scope.into());
        }
        let Some(record) = self.read()? else {
            return Ok(false);
        };
        if record.start != start_key(start) {
            return Err(StoreError::Conflict);
        }
        fs::remove_file(self.path())?;
        crate::sync_directory(&self.root)?;
        Ok(true)
    }
}
