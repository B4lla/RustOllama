//! Explicit lifetime native change notifications, no filesystem reads of
//! content, no authority, no autonomous indexing. Trusted host owns scan/ACK.
use crate::{
    Scope,
    index_reconcile::{self, Batch, Hint, HintKind, Queue},
    retrieval::Label,
};
use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::{
    collections::BTreeSet,
    fs,
    path::{Component, Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError, TrySendError},
    },
};
pub const CONTRACT_VERSION: u16 = 1;
const MAX_PENDING: usize = 4096;
const MAX_EVENT_PATHS: usize = 64;
const MAX_PATH_BYTES: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Io,
    Backend,
    Capacity,
    Stale,
    Overflow,
    Queue(index_reconcile::Error),
}
#[derive(Debug, Clone, PartialEq, Eq)]
enum Notice {
    Dirty(Label),
    Rescan,
}
/// Watch root is supplied by the trusted host. Ancestor checks are defensive,
/// not handle-based protection from symlink/rename races or same-UID attacks.
fn root(path: &Path) -> Result<PathBuf, Error> {
    if !path.is_absolute()
        || path
            .components()
            .any(|p| matches!(p, Component::CurDir | Component::ParentDir))
    {
        return Err(Error::Invalid);
    }
    for p in path.ancestors().filter(|p| !p.as_os_str().is_empty()) {
        let m = fs::symlink_metadata(p).map_err(|_| Error::Io)?;
        if !m.is_dir() || m.file_type().is_symlink() {
            return Err(Error::Invalid);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if m.file_attributes() & 0x400 != 0 {
                return Err(Error::Invalid);
            }
        }
    }
    let p = fs::canonicalize(path).map_err(|_| Error::Io)?;
    if p.parent().is_none() || p.to_str().is_none() {
        return Err(Error::Invalid);
    }
    Ok(p)
}
fn relative(root: &Path, path: &Path) -> Option<Label> {
    let p = path.strip_prefix(root).ok()?;
    let mut parts = Vec::new();
    for c in p.components() {
        match c {
            Component::Normal(n) => parts.push(n.to_str()?),
            _ => return None,
        }
    }
    Label::parse(&parts.join("/")).ok()
}
/// Conservative policy: only data modifications of known indexed files
/// become incremental hints. Create/remove/rename, metadata, directories,
/// ambiguous paths and backend errors force a complete authoritative scan.
fn translate(root: &Path, known: &BTreeSet<Label>, event: Event) -> Vec<Notice> {
    if event.need_rescan() || event.paths.is_empty() || event.paths.len() > MAX_EVENT_PATHS {
        return vec![Notice::Rescan];
    }
    if matches!(event.kind, EventKind::Access(_)) {
        return Vec::new();
    }
    if !matches!(
        event.kind,
        EventKind::Modify(notify::event::ModifyKind::Data(_))
    ) {
        return vec![Notice::Rescan];
    }
    let mut notices = Vec::new();
    for p in event.paths {
        let Some(label) = relative(root, &p) else {
            return vec![Notice::Rescan];
        };
        if !known.contains(&label) {
            return vec![Notice::Rescan];
        }
        notices.push(Notice::Dirty(label));
    }
    notices
}
pub struct Session {
    scope: Scope,
    root: PathBuf,
    known: BTreeSet<Label>,
    queue: Queue,
    sequence: u64,
    rx: Receiver<notify::Result<Event>>,
    lost: Arc<AtomicBool>,
    // Drop ends watcher lifetime. No global worker or automatic restart.
    watcher: RecommendedWatcher,
}
impl Session {
    /// Start explicitly on a trusted local root. Initial full rescan is
    /// mandatory because a previous persisted inventory may be stale.
    pub fn start(scope: Scope, path: &Path, capacity: usize) -> Result<Self, Error> {
        if !(1..=MAX_PENDING).contains(&capacity) {
            return Err(Error::Capacity);
        }
        let root = root(path)?;
        let (tx, rx) = mpsc::sync_channel::<notify::Result<Event>>(capacity);
        let lost = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&lost);
        let mut watcher = notify::recommended_watcher(move |event: notify::Result<Event>| {
            if event.as_ref().is_ok_and(|e| {
                e.paths.len() > MAX_EVENT_PATHS
                    || e.paths.iter().any(|p| p.as_os_str().len() > MAX_PATH_BYTES)
            }) {
                flag.store(true, Ordering::Release);
                return;
            }
            if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) = tx.try_send(event) {
                flag.store(true, Ordering::Release);
            }
        })
        .map_err(|_| Error::Backend)?;
        watcher
            .watch(&root, RecursiveMode::Recursive)
            .map_err(|_| Error::Backend)?;
        let mut session = Self {
            queue: Queue::new(scope.clone(), capacity, 0).map_err(Error::Queue)?,
            scope,
            root,
            known: BTreeSet::new(),
            sequence: 0,
            rx,
            lost,
            watcher,
        };
        session.push(Notice::Rescan)?;
        Ok(session)
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        if scope != &self.scope {
            Err(Error::Denied)
        } else {
            Ok(())
        }
    }
    fn push(&mut self, n: Notice) -> Result<(), Error> {
        let sequence = self.sequence.checked_add(1).ok_or(Error::Overflow)?;
        let h = match &n {
            Notice::Dirty(label) => Hint {
                sequence,
                kind: HintKind::Changed,
                label: Some(label),
                renamed_to: None,
            },
            Notice::Rescan => Hint {
                sequence,
                kind: HintKind::Overflow,
                label: None,
                renamed_to: None,
            },
        };
        self.queue.push(&self.scope, h).map_err(Error::Queue)?;
        self.sequence = sequence;
        Ok(())
    }
    /// Bounded drain; callback never blocks on a full channel. Overflow and
    /// disconnected stream fail closed. No payload from event is opened.
    fn drain(&mut self, limit: usize) -> Result<(), Error> {
        if !(1..=MAX_PENDING).contains(&limit) {
            return Err(Error::Capacity);
        }
        if self.lost.swap(false, Ordering::AcqRel) {
            self.push(Notice::Rescan)?;
        }
        for _ in 0..limit {
            match self.rx.try_recv() {
                Ok(Ok(e)) => {
                    for n in translate(&self.root, &self.known, e) {
                        self.push(n)?;
                    }
                }
                Ok(Err(_)) => self.push(Notice::Rescan)?,
                Err(TryRecvError::Empty) => return Ok(()),
                Err(TryRecvError::Disconnected) => {
                    self.push(Notice::Rescan)?;
                    return Err(Error::Backend);
                }
            }
        }
        Ok(())
    }
    pub fn pending(&mut self, scope: &Scope, limit: usize) -> Result<Batch, Error> {
        self.check(scope)?;
        self.drain(limit)?;
        self.queue.pending(scope).map_err(Error::Queue)
    }
    /// Caller supplies the complete post-reconciliation set of authorized
    /// direct file labels. ACK never proves the scan or grants are authentic.
    /// Drain first; any new event invalidates an older generation. A late
    /// callback remains queued for the next poll, not silently discarded.
    pub fn acknowledge(
        &mut self,
        scope: &Scope,
        batch: &Batch,
        known: &[Label],
    ) -> Result<(), Error> {
        self.check(scope)?;
        if known.len() > MAX_PENDING {
            return Err(Error::Capacity);
        }
        let set: BTreeSet<_> = known.iter().cloned().collect();
        if set.len() != known.len() {
            return Err(Error::Invalid);
        }
        self.drain(MAX_PENDING)?;
        if self.lost.load(Ordering::Acquire) {
            self.push(Notice::Rescan)?;
            return Err(Error::Stale);
        }
        self.queue.acknowledge(scope, batch).map_err(|e| {
            if e == index_reconcile::Error::Stale {
                Error::Stale
            } else {
                Error::Queue(e)
            }
        })?;
        self.known = set;
        Ok(())
    }
    /// ACK a committed cache reconciliation, using relative labels from its
    /// complete managed inventory. Host binds this session to that namespace.
    /// A late event causes Stale and must trigger a new scan, not rollback.
    #[cfg(feature = "fts-lab")]
    pub fn acknowledge_applied(
        &mut self,
        scope: &Scope,
        namespace: &Label,
        applied: &crate::persistent_retrieval::Applied,
    ) -> Result<(), Error> {
        if applied.scope() != scope || applied.namespace() != namespace {
            return Err(Error::Denied);
        }
        self.acknowledge(scope, applied.batch(), applied.known())
    }
    pub fn stop(mut self, scope: &Scope) -> Result<(), Error> {
        self.check(scope)?;
        self.watcher.unwatch(&self.root).map_err(|_| Error::Backend)
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use notify::event::{CreateKind, DataChange, Flag, ModifyKind};
    #[test]
    fn known_data_modification_is_incremental() {
        let root = Path::new("/fixture");
        let l = Label::parse("src/a.rs").unwrap();
        let known = BTreeSet::from([l.clone()]);
        let event = Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
            .add_path(root.join("src/a.rs"));
        assert_eq!(translate(root, &known, event), vec![Notice::Dirty(l)]);
    }
    #[test]
    fn directory_creation_unknown_paths_and_rescan_flags_force_full_scan() {
        let root = Path::new("/fixture");
        let known = BTreeSet::new();
        for event in [
            Event::new(EventKind::Create(CreateKind::Folder)).add_path(root.join("src")),
            Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
                .add_path(PathBuf::from("/other/a")),
            Event::new(EventKind::Modify(ModifyKind::Data(DataChange::Content)))
                .add_path(root.join("new.rs")),
            Event::new(EventKind::Other).set_flag(Flag::Rescan),
        ] {
            assert_eq!(translate(root, &known, event), vec![Notice::Rescan]);
        }
    }
    #[test]
    fn path_conversion_rejects_root_and_parent_components() {
        let root = Path::new("/fixture");
        assert!(relative(root, root).is_none());
        assert!(relative(root, &root.join("../other")).is_none());
        assert!(relative(root, Path::new("/fixture2/a")).is_none());
    }
}
