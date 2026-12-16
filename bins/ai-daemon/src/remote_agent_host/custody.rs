//! Private recovery metadata for one prepared runner slot.
//! Create-only admission, then monotonic updates of physical identities.
//! F01 is the only lifecycle ledger. This file is never a launch token,
//! a process receipt, nor permission to delete a directory.
use super::{Error, physical::{CleanupReview, DispatchRef, ProcessObservation}};
use crate::agent_catalog::{publish, read_private, verify_handle};
use ai_domain::{RunId, SessionId};
use ai_persistence::{AgentStop, DelegationAttemptKey, Instance, RemoteAgentRecoveryRef,
    RemoteAgentRecoveryStatus, SnapshotDraft};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{fs::{self, File, OpenOptions}, io, os::unix::fs::{MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf}};

const FILE: &str = "remote-agent-custody.v1.json";
const LOCK: &str = "remote-agent-custody.lock";
const MAX_BYTES: usize = 32 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Identity {
    device: u64,
    inode: u64,
}
fn identity(path: &Path) -> Result<Identity, Error> {
    let checked = ai_ipc::linux::checked_directory(path).map_err(|_| Error::Binding)?;
    if checked.as_path() != path { return Err(Error::Binding); }
    let m = fs::symlink_metadata(path)?;
    Ok(Identity { device: m.dev(), inode: m.ino() })
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Record {
    version: u8,
    uid: u32,
    session: String,
    parent: String,
    task: String,
    attempt: String,
    lease: String,
    snapshot: String,
    spki: [u8; 32],
    start_digest: [u8; 32],
    database: Identity,
    scratch: PathBuf,
    root_identity: Identity,
    leaf_name: String,
    leaf_identity: Identity,
    // v1 is historical: no launch boundary available. Never infer no
    // process from missing fields. v2 records intent before dispatch.
    #[serde(default)]
    reservation_binding: Option<[u8; 32]>,
    #[serde(default)]
    dispatch: Option<DispatchRef>,
    #[serde(default)]
    process: Option<ProcessObservation>,
}
impl Record {
    pub(super) fn locator(&self) -> Result<RemoteAgentRecoveryRef, Error> {
        if !matches!(self.version, 1 | 2) || self.spki == [0; 32] || self.start_digest == [0; 32]
            || !self.leaf_name.starts_with("revision-") || self.leaf_name.len() > 255
            || !self.leaf_name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            || !matches!(Path::new(&self.leaf_name).components().next(), Some(Component::Normal(_)))
            || Path::new(&self.leaf_name).components().count() != 1
        { return Err(Error::Binding); }
        for id in [&self.session, &self.parent, &self.task, &self.attempt, &self.lease, &self.snapshot] {
            if id.is_empty() || id.len() > 128 ||
                !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
                return Err(Error::Binding);
            }
        }
        let mut h = Sha256::new();
        h.update(b"rustollama/f19b/custody-binding/v1\0");
        h.update(self.start_digest);
        h.update(self.spki);
        h.update(self.uid.to_be_bytes());
        for v in [&self.session, &self.parent, &self.task, &self.attempt, &self.lease, &self.snapshot, &self.leaf_name] {
            super::field(&mut h, v);
        }
        super::field(&mut h, self.scratch.to_str().ok_or(Error::Binding)?);
        for id in [self.database, self.root_identity, self.leaf_identity] {
            h.update(id.device.to_be_bytes()); h.update(id.inode.to_be_bytes());
        }
        // Keep the historical v1 binding byte-for-byte; v2 additionally
        // anchors the immutable reservation mapping, not mutable observations.
        match (self.version, self.reservation_binding) {
            (1, None) if self.dispatch.is_none() && self.process.is_none() => {}
            (2, Some(reservation)) if reservation != [0; 32] => {
                h.update(b"rustollama/f19b/custody-reservation/v2\0");
                h.update(reservation);
            }
            _ => return Err(Error::Binding),
        }
        let protocol_binding: [u8; 32] = h.finalize().into();
        if let Some(dispatch) = self.dispatch {
            if !dispatch.valid() || dispatch.checkpoint != protocol_binding
                || Some(dispatch.reservation_binding) != self.reservation_binding {
                return Err(Error::Binding);
            }
        } else if self.process.is_some() {
            return Err(Error::Binding);
        }
        if self.process.is_some_and(|p| !p.valid()) { return Err(Error::Binding); }
        Ok(RemoteAgentRecoveryRef {
            task: self.task.clone(), attempt: self.attempt.clone(), lease_id: self.lease.clone(),
            snapshot_id: self.snapshot.clone(), authenticated_spki: self.spki, protocol_binding,
        })
    }
    fn check_dispatch(&self, dispatch: DispatchRef) -> Result<(), Error> {
        if self.version != 2 || !dispatch.valid()
            || dispatch.checkpoint != self.locator()?.protocol_binding
            || Some(dispatch.reservation_binding) != self.reservation_binding
            || self.dispatch.is_some_and(|known| known != dispatch) {
            return Err(Error::Binding);
        }
        Ok(())
    }
    pub(super) fn check_running(&self) -> Result<(), Error> {
        if self.dispatch.is_none() || !matches!(self.process, Some(ProcessObservation::Observed(_))) {
            return Err(Error::Binding);
        }
        Ok(())
    }
    pub(super) fn review_cleanup(&self, review: &CleanupReview) -> Result<[u8; 32], Error> {
        self.check_dispatch(review.dispatch)?;
        if self.process.is_some_and(|known| known != review.process)
            || (self.dispatch.is_none() && review.process != ProcessObservation::NeverLaunched) {
            return Err(Error::Binding);
        }
        review.digest()
    }
    fn session(&self) -> Result<SessionId, Error> {
        SessionId::parse(&self.session).map_err(|_| Error::Binding)
    }
    fn parent(&self) -> Result<RunId, Error> {
        RunId::parse(&self.parent).map_err(|_| Error::Binding)
    }
}
/// One dedicated, operator-selected private directory per runner slot.
/// Exclusive lock is retained for the BoundAttempt or recovery operation.
pub struct CustodySlot {
    directory: PathBuf,
    directory_identity: Identity,
    scratch: PathBuf,
    scratch_identity: Identity,
    uid: u32,
    _lease: File,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryObservation {
    pub session: SessionId,
    pub parent: RunId,
    pub locator: RemoteAgentRecoveryRef,
    pub snapshot_path: PathBuf,
    /// Absent is filesystem absence only, never process-tree cessation.
    pub path_absent: bool,
    pub status: RemoteAgentRecoveryStatus,
    /// Legacy v1 cannot establish a dispatch boundary, even if the path
    /// is absent. Only historical DB settlement can be acknowledged.
    pub legacy_unknown: bool,
    pub reservation_binding: Option<[u8; 32]>,
    pub dispatch: Option<DispatchRef>,
    pub process: Option<ProcessObservation>,
}
impl CustodySlot {
    pub fn open(directory: &Path, scratch: &Path) -> Result<Self, Error> {
        let directory = ai_ipc::linux::checked_directory(directory).map_err(|_| Error::Binding)?;
        let scratch = ai_ipc::linux::checked_directory(scratch).map_err(|_| Error::Binding)?;
        if directory.starts_with(&scratch) || scratch.starts_with(&directory) {
            return Err(Error::Binding);
        }
        let directory_identity = identity(&directory)?;
        let scratch_identity = identity(&scratch)?;
        let uid = rustix::process::geteuid().as_raw();
        let lock = directory.join(LOCK);
        let file = OpenOptions::new().read(true).write(true).create(true).truncate(false)
            .mode(0o600).custom_flags(rustix::fs::OFlags::NOFOLLOW.bits() as i32).open(&lock)?;
        verify_handle(&file, &lock, uid)?;
        FileExt::try_lock_exclusive(&file)?;
        verify_handle(&file, &lock, uid)?;
        Ok(Self { directory, directory_identity, scratch, scratch_identity, uid, _lease: file })
    }
    fn check_roots(&self) -> Result<(), Error> {
        if identity(&self.directory)? != self.directory_identity
            || identity(&self.scratch)? != self.scratch_identity {
            return Err(Error::Binding);
        }
        verify_handle(&self._lease, &self.directory.join(LOCK), self.uid)?;
        Ok(())
    }
    fn read(&self) -> Result<Option<Record>, Error> {
        self.check_roots()?;
        let Some(bytes) = read_private(&self.directory.join(FILE), self.uid, MAX_BYTES)? else {
            return Ok(None);
        };
        let row: Record = serde_json::from_slice(&bytes).map_err(|_| Error::Binding)?;
        let _ = row.locator()?;
        if row.scratch != self.scratch || row.root_identity != self.scratch_identity {
            return Err(Error::Binding);
        }
        Ok(Some(row))
    }
    fn checked_path(&self, db: &Instance, uid: u32, row: &Record) -> Result<(PathBuf, bool), Error> {
        self.check_roots()?;
        let _ = row.locator()?;
        if row.uid != uid || row.scratch != self.scratch || row.root_identity != self.scratch_identity
            || identity(db.instance_directory())? != row.database {
            return Err(Error::Binding);
        }
        let path = self.scratch.join(&row.leaf_name);
        let absent = match fs::symlink_metadata(&path) {
            Ok(_) if identity(&path)? == row.leaf_identity => false,
            Ok(_) => return Err(Error::Binding),
            Err(e) if e.kind() == io::ErrorKind::NotFound => true,
            Err(e) => return Err(e.into()),
        };
        self.check_roots()?;
        Ok((path, absent))
    }
    pub(super) fn prepare(
        &self, db: &Instance, uid: u32, session: &SessionId, parent: &RunId,
        key: &DelegationAttemptKey, snapshot: &SnapshotDraft, spki: [u8; 32],
        start_digest: [u8; 32], reservation_binding: [u8; 32], path: &Path,
    ) -> Result<Record, Error> {
        if self.read()?.is_some() || path.parent() != Some(self.scratch.as_path()) {
            return Err(Error::Binding);
        }
        let row = Record {
            version: 2, uid, session: session.as_str().into(), parent: parent.as_str().into(),
            task: key.task.clone(), attempt: key.attempt.clone(), lease: key.lease.id.clone(),
            snapshot: snapshot.id.clone(), spki, start_digest,
            database: identity(db.instance_directory())?, scratch: self.scratch.clone(),
            root_identity: self.scratch_identity, leaf_name: path.file_name().and_then(|s| s.to_str())
                .ok_or(Error::Binding)?.into(), leaf_identity: identity(path)?,
            reservation_binding: Some(reservation_binding), dispatch: None, process: None,
        };
        let _ = row.locator()?;
        let bytes = serde_json::to_vec(&row).map_err(|_| Error::Binding)?;
        if bytes.len() > MAX_BYTES { return Err(Error::Binding); }
        // Existing private file helper performs create-noclobber + fsync
        // of content and directory. No F01 transition before this succeeds.
        publish(&self.directory, &self.directory.join(FILE), self.uid, &bytes, true)?;
        if self.read()?.as_ref() != Some(&row) || self.checked_path(db, uid, &row)?.1 {
            return Err(Error::Uncertain);
        }
        Ok(row)
    }
    /// Replace only our locked private metadata; immutable locator remains
    /// identical. Never derive permission to launch from a recovered row.
    fn replace(&self, db: &Instance, uid: u32, previous: &Record, next: &Record) -> Result<(), Error> {
        if self.read()?.as_ref() != Some(previous) || next.locator()? != previous.locator()? {
            return Err(Error::Binding);
        }
        self.checked_path(db, uid, previous)?;
        let bytes = serde_json::to_vec(next).map_err(|_| Error::Binding)?;
        if bytes.len() > MAX_BYTES { return Err(Error::Binding); }
        publish(&self.directory, &self.directory.join(FILE), self.uid, &bytes, false)?;
        if self.read()?.as_ref() != Some(next) { return Err(Error::Uncertain); }
        Ok(())
    }
    pub(super) fn record_dispatch(&self, db: &Instance, uid: u32, row: &Record,
        dispatch: DispatchRef) -> Result<Record, Error> {
        self.require_present(db, uid, row)?;
        row.check_dispatch(dispatch)?;
        if row.dispatch.is_some() || row.process.is_some() { return Err(Error::Binding); }
        let mut next = row.clone();
        next.dispatch = Some(dispatch);
        self.replace(db, uid, row, &next)?;
        Ok(next)
    }
    pub(super) fn record_process(&self, db: &Instance, uid: u32, row: &Record,
        dispatch: DispatchRef, process: ProcessObservation, require_present: bool) -> Result<Record, Error> {
        if require_present { self.require_present(db, uid, row)?; }
        else if self.read()?.as_ref() != Some(row) { return Err(Error::Binding); }
        row.check_dispatch(dispatch)?;
        if !process.valid() || row.process.is_some_and(|known| known != process)
            || (row.dispatch.is_none() && (require_present || process != ProcessObservation::NeverLaunched)) {
            return Err(Error::Binding);
        }
        let mut next = row.clone();
        next.dispatch = Some(dispatch);
        next.process = Some(process);
        if &next != row { self.replace(db, uid, row, &next)?; }
        else { self.checked_path(db, uid, row)?; }
        Ok(next)
    }
    pub(super) fn require_present(&self, db: &Instance, uid: u32, expected: &Record) -> Result<(), Error> {
        if self.read()?.as_ref() != Some(expected) || self.checked_path(db, uid, expected)?.1 {
            return Err(Error::Binding);
        }
        Ok(())
    }
    pub(super) fn require_absent(&self, db: &Instance, uid: u32, expected: &Record) -> Result<(), Error> {
        if self.read()?.as_ref() != Some(expected) || !self.checked_path(db, uid, expected)?.1 {
            return Err(Error::Binding);
        }
        Ok(())
    }
    fn clear(&self, db: &Instance, uid: u32, expected: &Record) -> Result<(), Error> {
        self.require_absent(db, uid, expected)?;
        fs::remove_file(self.directory.join(FILE))?;
        File::open(&self.directory)?.sync_all().map_err(|_| Error::Uncertain)
    }
    pub(super) async fn clear_bound(
        &self, db: &Instance, uid: u32, row: &Record, evidence: [u8; 32],
        result_hash: Option<[u8; 32]>, stop: Option<AgentStop>, now: u64,
    ) -> Result<(), Error> {
        self.require_absent(db, uid, row)?;
        let status = db.inspect_remote_agent_recovery(uid, &row.session()?, &row.parent()?,
            &row.locator()?, now).await?;
        let matches = match status {
            RemoteAgentRecoveryStatus::ResultRecorded { result_hash: hash, evidence: e, .. } =>
                result_hash == Some(hash) && stop.is_none() && evidence == e,
            RemoteAgentRecoveryStatus::Stopped { bound: true, stop: actual, evidence: e, .. } =>
                result_hash.is_none() && stop == Some(actual) && evidence == e,
            _ => false,
        };
        if !matches { return Err(Error::Binding); }
        self.clear(db, uid, row)
    }
    pub async fn inspect(&self, db: &Instance, uid: u32, now: u64) -> Result<Option<RecoveryObservation>, Error> {
        let Some(row) = self.read()? else { return Ok(None); };
        let (snapshot_path, path_absent) = self.checked_path(db, uid, &row)?;
        let status = db.inspect_remote_agent_recovery(uid, &row.session()?, &row.parent()?,
            &row.locator()?, now).await?;
        Ok(Some(RecoveryObservation { session: row.session()?, parent: row.parent()?,
            locator: row.locator()?, snapshot_path, path_absent, status,
            legacy_unknown: row.version == 1, reservation_binding: row.reservation_binding,
            dispatch: row.dispatch, process: row.process }))
    }
    /// Operator/physical supervisor must independently prove process-tree
    /// absence and physical release for exactly this checkpoint. This method
    /// never removes a tree or guesses that a missing directory means stopped.
    pub async fn reconcile_stopped(
        &self, db: &mut Instance, uid: u32, stop: AgentStop, review: CleanupReview, now: u64,
    ) -> Result<RemoteAgentRecoveryStatus, Error> {
        let row = self.read()?.ok_or(Error::Binding)?;
        self.require_absent(db, uid, &row)?;
        let physical = row.review_cleanup(&review)?;
        let row = self.record_process(db, uid, &row, review.dispatch, review.process, false)?;
        let outcome = db.reconcile_remote_agent_recovery_stop(uid, &row.session()?, &row.parent()?,
            &row.locator()?, stop, physical, now).await?;
        // DB operation is idempotent only for exact settlement evidence.
        // Marker removal after commit is independent and can be repeated.
        let observed = db.inspect_remote_agent_recovery(uid, &row.session()?, &row.parent()?,
            &row.locator()?, now).await?;
        if observed != outcome { return Err(Error::Uncertain); }
        self.clear(db, uid, &row)?;
        Ok(outcome)
    }
    /// Read back an already committed result/stop after losing the host
    /// handle, without storing or replaying the result payload.
    pub async fn acknowledge_bound_settlement(
        &self, db: &Instance, uid: u32, evidence: [u8; 32],
        result_hash: Option<[u8; 32]>, stop: Option<AgentStop>, now: u64,
    ) -> Result<(), Error> {
        let row = self.read()?.ok_or(Error::Binding)?;
        self.clear_bound(db, uid, &row, evidence, result_hash, stop, now).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_domain::WorkspaceId;
    use ai_persistence::{AgentPlacement, NodeKey, ResourceKind, ResourceReservation};
    use std::os::unix::fs::PermissionsExt;

    #[tokio::test]
    async fn checkpoint_retains_exact_path_identity_and_excludes_second_slot() -> Result<(), Error> {
        let temp = tempfile::tempdir()?;
        fs::set_permissions(temp.path(), fs::Permissions::from_mode(0o700))?;
        let root = temp.path().join("scratch");
        let slot_dir = temp.path().join("slot");
        let db_dir = temp.path().join("db");
        let leaf = root.join("revision-fixture");
        for path in [&root, &slot_dir, &db_dir, &leaf] {
            fs::create_dir(path)?;
            fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        }
        let db = Instance::initialize(&db_dir).await?;
        let slot = CustodySlot::open(&slot_dir, &root)?;
        assert!(CustodySlot::open(&slot_dir, &root).is_err());
        let node = NodeKey { id: "node".into(), epoch: 1 };
        let key = DelegationAttemptKey {
            task: "task".into(), attempt: "attempt".into(),
            lease: ResourceReservation { id: "lease".into(), node: node.clone(), inventory: 1,
                domain: "ram".into(), work_ref: "attempt".into(), kind: ResourceKind::Agent,
                bytes: 20, acquired_ms: 10, expires_ms: 20 },
            placement: AgentPlacement { node: node.clone(), inventory: 1, domain: "ram".into(),
                device: "cpu".into(), capability_hash: [1;32], model_hash: [2;32],
                model_selector_hash: [3;32], bytes: 20, remote: true },
        };
        let snapshot = SnapshotDraft { id: "snap".into(), workspace: WorkspaceId::parse("workspace").map_err(|_| Error::Binding)?,
            revision: "r1".into(), node, work_ref: "attempt".into(), policy_hash: [4;32],
            bytes: 10, acquired_ms: 10, expires_ms: 20 };
        let session = SessionId::parse("session").map_err(|_| Error::Binding)?;
        let parent = RunId::parse("parent").map_err(|_| Error::Binding)?;
        let record = slot.prepare(&db, 42, &session, &parent, &key, &snapshot, [5;32], [6;32], [7;32], &leaf)?;
        assert!(slot.prepare(&db, 42, &session, &parent, &key, &snapshot, [5;32], [6;32], &leaf).is_err());
        slot.require_present(&db, 42, &record)?;
        let dispatch = super::super::DispatchReview { supervisor: [8;32], reservation: [9;32],
            reservation_binding: [7;32], admission_evidence: [10;32] }
            .bind(record.locator()?.protocol_binding, [7;32])?;
        let never = CleanupReview { dispatch, process: ProcessObservation::NeverLaunched,
            tree_evidence: [11;32], reservation_evidence: [12;32], effects_evidence: [13;32] };
        let observed = CleanupReview { process: ProcessObservation::Observed([14;32]), ..never };
        assert!(record.review_cleanup(&observed).is_err());
        assert!(record.review_cleanup(&never).is_ok());
        let mut legacy = record.clone();
        legacy.version = 1;
        legacy.reservation_binding = None;
        assert!(legacy.locator().is_ok());
        assert!(legacy.review_cleanup(&never).is_err());
        let record = slot.record_dispatch(&db, 42, &record, dispatch)?;
        assert!(slot.record_dispatch(&db, 42, &record, dispatch).is_err());
        let locator = record.locator()?;
        let record = slot.record_process(&db, 42, &record, dispatch, observed.process, true)?;
        assert_eq!(record.locator()?, locator);
        assert!(record.review_cleanup(&never).is_err());
        assert!(record.review_cleanup(&CleanupReview { reservation_evidence: observed.tree_evidence, ..observed }).is_err());
        assert!(record.review_cleanup(&CleanupReview { dispatch: DispatchRef { reservation: [15;32], ..dispatch }, ..observed }).is_err());
        let evidence = record.review_cleanup(&observed)?;
        assert_ne!(evidence, record.review_cleanup(&CleanupReview { effects_evidence: [16;32], ..observed })?);
        assert!(slot.record_process(&db, 42, &record, dispatch, ProcessObservation::Observed([17;32]), true).is_err());
        assert!(slot.require_absent(&db, 42, &record).is_err());
        drop(slot);
        let reopened = CustodySlot::open(&slot_dir, &root)?;
        assert_eq!(reopened.read()?.as_ref(), Some(&record));
        assert_eq!(reopened.read()?.ok_or(Error::Binding)?.review_cleanup(&observed)?, evidence);
        let renamed = root.join("revision-moved");
        fs::rename(&leaf, &renamed)?;
        fs::create_dir(&leaf)?;
        fs::set_permissions(&leaf, fs::Permissions::from_mode(0o700))?;
        assert!(reopened.require_present(&db, 42, &record).is_err());
        assert!(reopened.require_absent(&db, 42, &record).is_err());
        fs::remove_dir(&leaf)?;
        fs::rename(&renamed, &leaf)?;
        reopened.require_present(&db, 42, &record)?;
        // Absence is observable, but does not clear anything without F01.
        fs::remove_dir(&leaf)?;
        reopened.require_absent(&db, 42, &record)?;
        assert!(reopened.inspect(&db, 42, 30).await.is_err());
        assert_eq!(reopened.read()?.as_ref(), Some(&record));
        db.close().await;
        Ok(())
    }
}
