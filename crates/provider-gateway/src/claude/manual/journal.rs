//! Crash-conservative local reservation marker. No credentials, prompts or
//! native session IDs are serialized; v2 contains private review metadata. OS lock is cooperative, not sandbox.
//! A trusted host owns a private directory on a local filesystem. Directory
//! durability on Windows and ACL/reparse checks need independent validation.
use super::{End, EpochId, ProcessRef, ReleaseProof, Review, SpawnProof};
use crate::{AccountKey, Scope};
use ai_domain::SessionId;
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
};

mod lifecycle;
mod record;
use lifecycle::Event;
pub use lifecycle::{GroupIdentity, GroupPlan, Lifecycle};

const MAGIC: &[u8] = b"rust-ai-claude-reservation-v1\n";
const SIZE: usize = MAGIC.len() + 65;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Io,
    Path,
    Busy,
    Pending,
    Corrupt,
    Correlation,
    Reconciliation,
    Legacy,
}

/// Length-prefixed fields avoid concatenation ambiguity. Account/scope IDs
/// never appear in plaintext on disk; digest is a correlation key, not auth.
fn review_digest(review: &Review) -> [u8; 32] {
    let mut h = Sha256::new();
    fn field(h: &mut Sha256, data: &[u8]) {
        h.update((data.len() as u64).to_le_bytes());
        h.update(data);
    }
    let a = &review.verified.account;
    field(&mut h, MAGIC);
    for value in [
        review.epoch.as_str(),
        review.attempt.as_str(),
        a.key.owner.as_str(),
        a.key.provider.as_str(),
        a.key.account.as_str(),
        a.scope.workspace.as_str(),
        a.scope.conversation.as_str(),
        review.verified.target.release(),
    ] {
        field(&mut h, value.as_bytes());
    }
    field(
        &mut h,
        a.scope
            .project
            .as_ref()
            .map_or(b"".as_slice(), |p| p.as_str().as_bytes()),
    );
    field(&mut h, &review.serial.to_le_bytes());
    field(&mut h, &review.expires_at_ms.to_le_bytes());
    field(&mut h, &review.verified.target.executable_sha256);
    field(&mut h, &review.verified.target.effective_config_sha256);
    field(
        &mut h,
        review
            .verified
            .target
            .executable()
            .as_os_str()
            .as_encoded_bytes(),
    );
    field(
        &mut h,
        review
            .verified
            .target
            .workspace()
            .as_os_str()
            .as_encoded_bytes(),
    );
    field(&mut h, &review.verified.observed_at_ms.to_le_bytes());
    field(&mut h, &review.verified.valid_until_ms.to_le_bytes());
    field(&mut h, &a.valid_until_ms.to_le_bytes());
    for id in [
        &review.verified.official_binary,
        &review.verified.permitted_interactive_use,
        &review.verified.subscription_no_extra_charge,
        &review.verified.effective_config_review,
        &review.verified.workspace_review,
    ] {
        field(&mut h, id.as_str().as_bytes());
    }
    h.finalize().into()
}
fn encode(digest: [u8; 32]) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = MAGIC.to_vec();
    for b in digest {
        out.push(HEX[(b >> 4) as usize]);
        out.push(HEX[(b & 15) as usize]);
    }
    out.push(b'\n');
    out
}
fn regular(meta: &fs::Metadata) -> Result<(), Error> {
    if !meta.is_file() || meta.file_type().is_symlink() {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.nlink() != 1 {
            return Err(Error::Path);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(Error::Path);
        }
    }
    Ok(())
}
fn checked_file(path: &Path) -> Result<(), Error> {
    match fs::symlink_metadata(path) {
        Ok(m) => regular(&m),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(Error::Io),
    }
}
pub(super) fn private_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the file itself, not a redirected reparse target. Do not
        // share delete while the handle is held. DACL is an external
        // prerequisite, not established by this mode.
        options
            .custom_flags(0x00200000)
            .share_mode(0x00000001 | 0x00000002);
    }
    options
}
pub(super) fn checked_open(file: &File, path: &Path) -> Result<(), Error> {
    let opened = file.metadata().map_err(|_| Error::Io)?;
    let named = fs::symlink_metadata(path).map_err(|_| Error::Path)?;
    regular(&opened)?;
    regular(&named)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != named.dev() || opened.ino() != named.ino() || opened.uid() != named.uid()
        {
            return Err(Error::Path);
        }
    }
    // Windows handles use no-delete sharing; reparse rejection is not an
    // ACL or full filesystem-object identity proof.
    Ok(())
}
fn open_root(root: &Path) -> Result<File, Error> {
    super::native::canonical(root, false).map_err(|_| Error::Path)?;
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // BACKUP_SEMANTICS allows directory open; OPEN_REPARSE_POINT
        // rejects redirected objects below. No DELETE sharing.
        options
            .custom_flags(0x02000000 | 0x00200000)
            .share_mode(0x00000001 | 0x00000002);
    }
    let file = options.open(root).map_err(|_| Error::Io)?;
    checked_root(&file, root)?;
    Ok(file)
}
fn checked_root(file: &File, root: &Path) -> Result<(), Error> {
    super::native::canonical(root, false).map_err(|_| Error::Path)?;
    let opened = file.metadata().map_err(|_| Error::Io)?;
    let named = fs::symlink_metadata(root).map_err(|_| Error::Path)?;
    if !opened.is_dir() || !named.is_dir() || named.file_type().is_symlink() {
        return Err(Error::Path);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if opened.dev() != named.dev() || opened.ino() != named.ino() || opened.uid() != named.uid()
        {
            return Err(Error::Path);
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if opened.file_attributes() & 0x400 != 0 || named.file_attributes() & 0x400 != 0 {
            return Err(Error::Path);
        }
    }
    Ok(())
}
/// Local canonical correlation, never a provider thread ID or input grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalSession {
    pub session: SessionId,
    pub account_epoch: u64,
}
#[derive(Clone)]
struct SelectionBinding {
    local: LocalSession,
    epoch: EpochId,
    account: AccountKey,
    scope: Scope,
}
impl SelectionBinding {
    fn matches(&self, review: &Review) -> bool {
        self.epoch == review.epoch
            && self.account == review.verified.account.key
            && self.scope == review.verified.account.scope
    }
}
/// V2 receipts retain the original digest. V3 receipts also bind the
/// complete canonical reservation, including its logical session.
fn marker_digest(bytes: &[u8], review: &Review) -> Result<[u8; 32], Error> {
    if bytes.starts_with(record::MAGIC) {
        let (saved, local) = record::decode_bound(bytes)?;
        if &saved != review {
            return Err(Error::Correlation);
        }
        if local.is_some() {
            let mut h = Sha256::new();
            h.update(b"rustollama/claude-reservation-local/v3");
            h.update(bytes);
            return Ok(h.finalize().into());
        }
    } else if bytes != encode(review_digest(review)) {
        return Err(Error::Correlation);
    }
    Ok(review_digest(review))
}
pub struct Journal {
    root: PathBuf,
    marker: PathBuf,
    lifecycle: PathBuf,
    // Retained for entire owner lifetime; OS unlocks on drop. Marker stays.
    _lock: File,
    root_handle: File,
    lock_path: PathBuf,
    owned: Option<[u8; 32]>,
    selection: Option<SelectionBinding>,
    #[cfg(windows)]
    windows_flush: Option<Box<dyn Fn(&Path) -> Result<(), Error> + Send + Sync>>,
}
impl Journal {
    pub(super) fn root(&self) -> &Path {
        &self.root
    }
    pub fn open(root: &Path) -> Result<Self, Error> {
        Self::open_inner(root,true)
    }
    /// Read-side reservation of an already initialized native journal.
    /// Never create a lock, initialize a native store or acquire a second
    /// lease while an operation owns it.
    pub fn open_existing(root:&Path)->Result<Self,Error>{
        Self::open_inner(root,false)
    }
    fn open_inner(root:&Path,create:bool)->Result<Self,Error>{
        let root_handle = open_root(root)?;
        let lock_path = root.join("claude-manual.lock");
        let marker = root.join("claude-manual.pending");
        let lifecycle = root.join("claude-manual.lifecycle");
        checked_file(&lock_path)?;
        checked_file(&marker)?;
        checked_file(&lifecycle)?;
        let lock = private_options()
            .create(create)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(|_| Error::Io)?;
        checked_open(&lock, &lock_path)?;
        FileExt::try_lock_exclusive(&lock).map_err(|_| Error::Busy)?;
        let journal = Self {
            root: root.into(),
            marker,
            lifecycle,
            _lock: lock,
            root_handle,
            lock_path,
            owned: None,
            selection: None,
            #[cfg(windows)]
            windows_flush: None,
        };
        journal.check_root()?;
        Ok(journal)
    }
    pub(super) fn check_root(&self) -> Result<(), Error> {
        checked_root(&self.root_handle, &self.root)?;
        checked_open(&self._lock, &self.lock_path)?;
        checked_file(&self.marker)?;
        checked_file(&self.lifecycle)
    }
    /// Install a trusted host barrier once, retaining the existing reservation
    /// and canonical session binding. A failed initial barrier is never adopted.
    #[cfg(windows)]
    pub(super) fn require_windows_flush(
        &mut self,
        flush: impl Fn(&Path) -> Result<(), Error> + Send + Sync + 'static,
    ) -> Result<(), Error> {
        if self.windows_flush.is_some() {
            return Err(Error::Pending);
        }
        self.check_root()?;
        flush(&self.root)?;
        self.check_root()?;
        self.windows_flush = Some(Box::new(flush));
        Ok(())
    }
    pub(super) fn sync_parent(&self) -> Result<(), Error> {
        #[cfg(unix)]
        {
            self.root_handle.sync_all().map_err(|_| Error::Io)
        }
        #[cfg(windows)]
        {
            // Legacy lab callers retain their separate explicit barrier.
            if let Some(flush) = &self.windows_flush {
                self.check_root()?;
                flush(&self.root)?;
                self.check_root()?;
            }
            Ok(())
        }
        #[cfg(not(any(unix, windows)))]
        {
            Ok(())
        }
    }
    /// Bounded read under the cooperative lock. V1 remains readable for
    /// reconciliation with an independently supplied exact review.
    fn read_marker(&self) -> Result<Option<Vec<u8>>, Error> {
        self.check_root()?;
        match private_options().read(true).open(&self.marker) {
            Ok(mut f) => {
                checked_open(&f, &self.marker)?;
                let mut bytes = Vec::new();
                (&mut f)
                    .take((record::MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| Error::Io)?;
                checked_open(&f, &self.marker)?;
                self.check_root()?;
                if bytes.starts_with(record::MAGIC) {
                    record::decode(&bytes)?;
                } else if bytes.len() != SIZE
                    || !bytes.starts_with(MAGIC)
                    || bytes.last() != Some(&b'\n')
                    || !bytes[MAGIC.len()..bytes.len() - 1]
                        .iter()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
                {
                    return Err(Error::Corrupt);
                }
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Error::Io),
        }
    }
    fn read_lifecycle(&self) -> Result<Option<Vec<u8>>, Error> {
        self.check_root()?;
        match private_options().read(true).open(&self.lifecycle) {
            Ok(mut f) => {
                checked_open(&f, &self.lifecycle)?;
                let mut bytes = Vec::new();
                (&mut f)
                    .take((lifecycle::MAX_BYTES + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| Error::Io)?;
                checked_open(&f, &self.lifecycle)?;
                self.check_root()?;
                if bytes.is_empty() || bytes.len() > lifecycle::MAX_BYTES {
                    return Err(Error::Corrupt);
                }
                Ok(Some(bytes))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(Error::Io),
        }
    }
    pub fn pending(&self) -> Result<bool, Error> {
        let marker = self.read_marker()?;
        let events = self.read_lifecycle()?;
        match (marker, events) {
            (None, None) => Ok(false),
            (None, Some(_)) => Err(Error::Corrupt),
            (Some(marker), Some(events)) => {
                if !marker.starts_with(record::MAGIC) {
                    return Err(Error::Corrupt);
                }
                let review = record::decode(&marker)?;
                lifecycle::decode(&events, &marker_digest(&marker, &review)?)?;
                Ok(true)
            }
            (Some(_), None) => Ok(true),
        }
    }
    /// Historical process identity; absence means unknown, not no spawn.
    pub fn lifecycle(&self, review: &Review) -> Result<Lifecycle, Error> {
        let digest = self.bound_digest(review)?;
        match self.read_lifecycle()? {
            Some(bytes) => Ok(lifecycle::decode(&bytes, &digest)?.0),
            None => Ok(Lifecycle::default()),
        }
    }
    fn append_event(&mut self, review: &Review, event: Event<'_>) -> Result<(), Error> {
        let digest = self.bound_digest(review)?;
        if self.owned != Some(digest) {
            return Err(Error::Correlation);
        }
        let previous = self.read_lifecycle()?;
        let next = lifecycle::append(previous.as_deref().unwrap_or(&[]), &digest, event)?;
        let mut options = private_options();
        options.append(true);
        if previous.is_none() {
            options.create_new(true);
        }
        let mut f = options.open(&self.lifecycle).map_err(|_| Error::Io)?;
        checked_open(&f, &self.lifecycle)?;
        self.check_root()?;
        f.write_all(&next)
            .and_then(|()| f.sync_all())
            .map_err(|_| Error::Io)?;
        checked_open(&f, &self.lifecycle)?;
        self.check_root()?;
        self.sync_parent()
    }
    /// Persist the exact randomly named group intent before mkdir. A crash
    /// after intent but before creation acknowledgment requires reconciliation.
    pub(super) fn record_group_plan(
        &mut self,
        review: &Review,
        plan: &GroupPlan,
    ) -> Result<(), Error> {
        self.append_event(review, Event::GroupPlan(plan))
    }
    pub(super) fn record_group_created(
        &mut self,
        review: &Review,
        identity: GroupIdentity,
    ) -> Result<(), Error> {
        self.append_event(review, Event::GroupCreated(identity))
    }
    pub(super) fn record_group_removed(&mut self, review: &Review) -> Result<(), Error> {
        self.append_event(review, Event::GroupRemoved)
    }
    pub fn record_spawn(&mut self, proof: &SpawnProof) -> Result<(), Error> {
        if proof.observed_target != proof.review.verified.target {
            return Err(Error::Correlation);
        }
        self.append_event(&proof.review, Event::Spawn(&proof.process, &proof.evidence))
    }
    /// Persist before consuming the native suspended-child handle.
    /// No new permission is derived from these historical receipts.
    pub fn record_resume(&mut self, review: &Review) -> Result<(), Error> {
        self.append_event(review, Event::Resume)
    }
    pub fn record_resume_ack(&mut self, review: &Review) -> Result<(), Error> {
        self.append_event(review, Event::ResumeAck)
    }
    pub fn record_stop(&mut self, review: &Review) -> Result<(), Error> {
        self.append_event(review, Event::Stop)
    }
    pub fn record_stop_ack(&mut self, review: &Review) -> Result<(), Error> {
        self.append_event(review, Event::StopAck)
    }
    pub fn record_exit(&mut self, review: &Review, process: &ProcessRef) -> Result<(), Error> {
        self.append_event(review, Event::Exit(process))
    }
    /// Historical metadata only. Never feed into admission or authorize
    /// a new process. Expired account snapshots remain recoverable.
    /// Called by the selected principal before constructing the dispatcher.
    /// The binding is written with the reservation before any physical spawn.
    pub(super) fn bind_local_session(
        &mut self,
        local: LocalSession,
        epoch: EpochId,
        account: AccountKey,
        scope: Scope,
    ) -> Result<(), Error> {
        if self.selection.is_some() || self.owned.is_some() || self.pending()? {
            return Err(Error::Pending);
        }
        if local.account_epoch != 1
            || account.owner != scope.owner
            || account.provider.as_str() != "claude"
            || scope.project.is_none()
        {
            return Err(Error::Correlation);
        }
        self.selection = Some(SelectionBinding {
            local,
            epoch,
            account,
            scope,
        });
        Ok(())
    }
    /// Historical logical correlation only; legacy records lack this field.
    pub fn saved_local_session(&self) -> Result<Option<LocalSession>, Error> {
        match self.read_marker()? {
            Some(bytes) if bytes.starts_with(record::MAGIC) => Ok(record::decode_bound(&bytes)?.1),
            Some(_) => Err(Error::Legacy),
            None => Ok(None),
        }
    }
    fn bound_digest(&self, review: &Review) -> Result<[u8; 32], Error> {
        let bytes = self.read_marker()?.ok_or(Error::Correlation)?;
        let digest = marker_digest(&bytes, review)?;
        if let Some(binding) = &self.selection {
            if !binding.matches(review)
                || !bytes.starts_with(record::MAGIC)
                || record::decode_bound(&bytes)?.1.as_ref() != Some(&binding.local)
            {
                return Err(Error::Correlation);
            }
        }
        Ok(digest)
    }
    pub fn saved_review(&self) -> Result<Option<Review>, Error> {
        match self.read_marker()? {
            Some(bytes) if bytes.starts_with(record::MAGIC) => Ok(Some(record::decode(&bytes)?)),
            Some(_) => Err(Error::Legacy),
            None => Ok(None),
        }
    }
    pub fn matches_review(&self, review: &Review) -> Result<bool, Error> {
        match self.read_marker()? {
            Some(bytes) if bytes.starts_with(record::MAGIC) => {
                let (saved, local) = record::decode_bound(&bytes)?;
                Ok(saved == *review
                    && self
                        .selection
                        .as_ref()
                        .is_none_or(|b| b.matches(review) && local.as_ref() == Some(&b.local)))
            }
            Some(bytes) => Ok(bytes == encode(review_digest(review))),
            None => Ok(false),
        }
    }
    /// Call AFTER consuming authenticated review and BEFORE native spawn.
    /// create_new prevents replacing an unresolved marker. Sync failure is
    /// uncertain: caller must not launch or remove the marker automatically.
    pub fn reserve(&mut self, review: &Review) -> Result<(), Error> {
        if self.owned.is_some() || self.pending()? {
            return Err(Error::Pending);
        }
        let bytes = match &self.selection {
            Some(binding) if binding.matches(review) => {
                record::encode_bound(review, Some(&binding.local))?
            }
            Some(_) => return Err(Error::Correlation),
            None => record::encode(review)?,
        };
        let digest = marker_digest(&bytes, review)?;
        let mut f = private_options()
            .write(true)
            .create_new(true)
            .open(&self.marker)
            .map_err(|_| Error::Io)?;
        checked_open(&f, &self.marker)?;
        self.check_root()?;
        f.write_all(&bytes)
            .and_then(|()| f.sync_all())
            .map_err(|_| Error::Io)?;
        checked_open(&f, &self.marker)?;
        self.check_root()?;
        self.sync_parent()?;
        if self.read_marker()?.as_deref() != Some(bytes.as_slice()) {
            return Err(Error::Reconciliation);
        }
        self.owned = Some(digest);
        Ok(())
    }
    /// Call only after supervisor accepts physical-release proof. On restart
    /// ownership is lost; independent reconciliation is mandatory. Proof
    /// authentication and tree/terminal absence are the host's responsibility.
    pub fn clear_after_release(&mut self, proof: &ReleaseProof) -> Result<(), Error> {
        if !self.pending()? {
            return Err(Error::Correlation);
        }
        match (&proof.end, &proof.process) {
            (End::NoSpawn, None) => {}
            (End::ProcessTreeReleased, Some(p)) if p.pid != 0 && p.start_identity != 0 => {}
            _ => return Err(Error::Correlation),
        }
        let digest = self.bound_digest(&proof.review)?;
        if self.owned != Some(digest) && proof.reconciliation.is_none() {
            return Err(Error::Reconciliation);
        }
        if proof.reconciliation.as_ref() == Some(&proof.evidence) {
            return Err(Error::Reconciliation);
        }
        if !self.matches_review(&proof.review)? {
            return Err(Error::Correlation);
        }
        let events = self.lifecycle(&proof.review)?;
        if let Some(expected) = &events.process {
            if proof.end != End::ProcessTreeReleased || proof.process.as_ref() != Some(expected) {
                return Err(Error::Correlation);
            }
        }
        if ((events.stop_requested && !events.stop_acknowledged)
            || (events.resume_requested && !events.resume_acknowledged))
            && proof.reconciliation.is_none()
        {
            return Err(Error::Reconciliation);
        }
        // A planned or created group without a durable removal receipt
        // is not cleared by an ordinary no-spawn or process-exit assertion.
        if events.group_plan.is_some() && !events.group_removed && proof.reconciliation.is_none() {
            return Err(Error::Reconciliation);
        }
        // Remove receipts only after validated release, then reservation.
        // Crash between removals leaves the marker and requires recovery.
        if self.read_lifecycle()?.is_some() {
            fs::remove_file(&self.lifecycle).map_err(|_| Error::Io)?;
            self.sync_parent()?;
        }
        fs::remove_file(&self.marker).map_err(|_| Error::Io)?;
        self.sync_parent()?;
        self.owned = None;
        Ok(())
    }
}

/// Borrowed access to custody receipts only, for the currently owned review.
pub struct CustodyJournal<'a> {
    journal: &'a mut Journal,
    review: &'a Review,
}
impl<'a> CustodyJournal<'a> {
    pub(super) fn new(journal: &'a mut Journal, review: &'a Review) -> Result<Self, Error> {
        if journal.owned != Some(journal.bound_digest(review)?) {
            return Err(Error::Correlation);
        }
        Ok(Self { journal, review })
    }
    pub fn review(&self) -> &Review {
        self.review
    }
    pub fn history(&self) -> Result<Lifecycle, Error> {
        self.journal.lifecycle(self.review)
    }
    pub(super) fn plan(&mut self, plan: &GroupPlan) -> Result<(), Error> {
        self.journal.record_group_plan(self.review, plan)
    }
    pub(super) fn created(&mut self, id: GroupIdentity) -> Result<(), Error> {
        self.journal.record_group_created(self.review, id)
    }
    pub(super) fn removed(&mut self) -> Result<(), Error> {
        self.journal.record_group_removed(self.review)
    }
}

#[cfg(test)]
mod local_session_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::claude::manual::{AttemptId, Target, Verified};
    use crate::{AccountSnapshot, AccountState, Billing};
    use ai_domain::{ConversationId, EvidenceId, OwnerId, ProjectId, WorkspaceId};
    fn review() -> Review {
        let owner = OwnerId::parse("owner").unwrap();
        let base = if cfg!(windows) {
            PathBuf::from("C:\\fixture")
        } else {
            PathBuf::from("/fixture")
        };
        let e = |s: &str| EvidenceId::parse(s).unwrap();
        Review {
            epoch: EpochId::parse("epoch").unwrap(),
            attempt: AttemptId::parse("attempt").unwrap(),
            serial: 1,
            expires_at_ms: 30,
            verified: Verified {
                target: Target::new(
                    base.join("claude"),
                    base.join("workspace"),
                    "fixture".into(),
                    [1; 32],
                    [2; 32],
                )
                .unwrap(),
                account: AccountSnapshot {
                    key: AccountKey {
                        owner: owner.clone(),
                        provider: crate::ProviderId::parse("claude").unwrap(),
                        account: crate::AccountId::parse("account").unwrap(),
                    },
                    scope: Scope {
                        owner,
                        workspace: WorkspaceId::parse("workspace").unwrap(),
                        project: Some(ProjectId::parse("project").unwrap()),
                        conversation: ConversationId::parse("chat").unwrap(),
                    },
                    state: AccountState::Active,
                    billing: Billing::Subscription,
                    valid_until_ms: 100,
                },
                official_binary: e("binary"),
                permitted_interactive_use: e("terms"),
                subscription_no_extra_charge: e("billing"),
                effective_config_review: e("config"),
                workspace_review: e("workspace"),
                observed_at_ms: 1,
                valid_until_ms: 80,
            },
        }
    }
    fn local(id: &str) -> LocalSession {
        LocalSession {
            session: SessionId::parse(id).unwrap(),
            account_epoch: 1,
        }
    }
    fn root() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(d.path(), fs::Permissions::from_mode(0o700)).unwrap();
        }
        d
    }
    #[test]
    fn metadata_read_never_creates_native_lock(){
        let d=root();
        let base=fs::canonicalize(d.path()).unwrap();
        let lock=base.join("claude-manual.lock");
        assert!(Journal::open_existing(&base).is_err());
        assert!(!lock.exists());
        let journal=Journal::open(&base).unwrap();
        assert!(Journal::open_existing(&base).is_err());
        drop(journal);
        assert!(Journal::open_existing(&base).is_ok());
    }
    #[test]
    fn legacy_record_keeps_encoding_and_v3_round_trips() {
        let r = review();
        let v2 = record::encode(&r).unwrap();
        assert_eq!(record::decode_bound(&v2).unwrap(), (r.clone(), None));
        let v3 = record::encode_bound(&r, Some(&local("s"))).unwrap();
        assert_eq!(
            record::decode_bound(&v3).unwrap(),
            (r.clone(), Some(local("s")))
        );
        assert_eq!(marker_digest(&v2, &r).unwrap(), review_digest(&r));
        assert_ne!(
            marker_digest(&v2, &r).unwrap(),
            marker_digest(&v3, &r).unwrap()
        );
        assert_ne!(
            marker_digest(&v3, &r).unwrap(),
            marker_digest(
                &record::encode_bound(&r, Some(&local("other"))).unwrap(),
                &r
            )
            .unwrap()
        );
    }
    #[test]
    fn bound_marker_survives_restart_and_receipts_reject_foreign_local_session() {
        let dir = root();
        let root = fs::canonicalize(dir.path()).unwrap();
        let r = review();
        let mut j = Journal::open(&root).unwrap();
        j.bind_local_session(
            local("s"),
            r.epoch.clone(),
            r.verified.account.key.clone(),
            r.verified.account.scope.clone(),
        )
        .unwrap();
        let mut other = r.clone();
        other.epoch = EpochId::parse("other").unwrap();
        assert_eq!(j.reserve(&other), Err(Error::Correlation));
        j.reserve(&r).unwrap();
        j.record_stop(&r).unwrap();
        assert_eq!(j.saved_local_session().unwrap(), Some(local("s")));
        drop(j);
        let j = Journal::open(&root).unwrap();
        assert!(j.pending().unwrap());
        assert!(j.lifecycle(&r).unwrap().stop_requested);
        assert_eq!(j.saved_local_session().unwrap(), Some(local("s")));
        fs::write(
            root.join("claude-manual.pending"),
            record::encode_bound(&r, Some(&local("other"))).unwrap(),
        )
        .unwrap();
        assert_eq!(j.pending(), Err(Error::Corrupt));
    }
}

#[cfg(all(test, windows))]
#[allow(clippy::unwrap_used)]
mod windows_flush_integration_tests {
    use super::*;
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    #[test]
    fn barrier_is_installed_once_and_rechecked_on_sync() {
        let d = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(d.path()).unwrap();
        let mut journal = Journal::open(&root).unwrap();
        assert_eq!(journal.require_windows_flush(|_| Err(Error::Io)), Err(Error::Io));
        let count = Arc::new(AtomicUsize::new(0));
        let calls = count.clone();
        journal.require_windows_flush(move |_| {
            if calls.fetch_add(1, Ordering::SeqCst) == 0 { Ok(()) } else { Err(Error::Io) }
        }).unwrap();
        assert_eq!(journal.require_windows_flush(|_| Ok(())), Err(Error::Pending));
        assert_eq!(journal.sync_parent(), Err(Error::Io));
        assert_eq!(count.load(Ordering::SeqCst), 2);
    }
}
