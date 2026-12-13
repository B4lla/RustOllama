//! Event coalescing and capture/publication coordination. The platform
//! watcher supplies ordered events; this module neither polls nor watches.
//! Any gap, overflow or uncertain attempt requires a complete observation.
use super::snapshot::{
    SnapshotError,
    source::{Capture, Source},
};
use super::{Error, Hash, Manifest, Path, Revision, Scope, check_path, valid};
use std::collections::BTreeSet;

const MAX_DIRTY: usize = 1024;
const MAX_WAIT_MS: u64 = 60_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Changed(Path),
    Overflow,
    Reconnected,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ticket {
    id: u64,
    base: Option<Hash>,
    full_rescan: bool,
    paths: Vec<Path>,
}
impl Ticket {
    pub fn base(&self) -> Option<Hash> {
        self.base
    }
    pub fn full_rescan(&self) -> bool {
        self.full_rescan
    }
    pub fn paths(&self) -> &[Path] {
        &self.paths
    }
}
struct Dirty {
    first: u64,
    last: u64,
    full: bool,
    paths: BTreeSet<Path>,
}
impl Dirty {
    fn new(now: u64, full: bool) -> Self {
        Self {
            first: now,
            last: now,
            full,
            paths: BTreeSet::new(),
        }
    }
    fn force_full(&mut self) {
        self.full = true;
        self.paths.clear();
    }
}

/// Single trusted coordinator per source scope. The expected head is
/// advanced only by an exact acknowledged capture and host-confirmed
/// publication. Event cursors are not durable; restart forces a rescan.
pub struct Coordinator {
    scope: Scope,
    roots: BTreeSet<String>,
    head: Option<Hash>,
    last_event: Option<u64>,
    last_ticket: u64,
    now: u64,
    debounce: u64,
    max_wait: u64,
    retry: u64,
    retry_after: u64,
    dirty: Option<Dirty>,
    active: Option<Ticket>,
}
impl Coordinator {
    pub fn new(
        scope: Scope,
        roots: Vec<String>,
        head: Option<Hash>,
        now: u64,
        debounce: u64,
        max_wait: u64,
        retry: u64,
    ) -> Result<Self, Error> {
        if !scope.valid() || head.is_some_and(|h| !valid(h)) {
            return Err(Error::Scope);
        }
        Manifest::new(roots.clone(), vec![], true)?;
        if debounce == 0
            || debounce > max_wait
            || max_wait > MAX_WAIT_MS
            || retry == 0
            || retry > MAX_WAIT_MS
        {
            return Err(Error::Limit);
        }
        Ok(Self {
            scope,
            roots: roots.into_iter().collect(),
            head,
            last_event: None,
            last_ticket: 0,
            now,
            debounce,
            max_wait,
            retry,
            retry_after: now,
            dirty: Some(Dirty::new(now, true)),
            active: None,
        })
    }
    pub(super) fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        Ok(())
    }
    pub fn head(&self) -> Option<Hash> {
        self.head
    }

    /// Duplicate/out-of-order sequence numbers never advance the cursor.
    /// Invalid or unrepresentable changed paths conservatively trigger a
    /// full scan rather than silently dropping a possible source change.
    pub fn event(&mut self, now: u64, sequence: u64, event: Event) -> Result<(), Error> {
        self.advance(now)?;
        if sequence == 0 || self.last_event.is_some_and(|n| sequence <= n) {
            return Err(Error::Stale);
        }
        let gap = self
            .last_event
            .map_or(sequence != 1, |n| n.checked_add(1) != Some(sequence));
        self.last_event = Some(sequence);
        let dirty = self.dirty.get_or_insert_with(|| Dirty::new(now, false));
        dirty.last = now;
        if gap {
            dirty.force_full();
        }
        match event {
            Event::Overflow | Event::Reconnected => dirty.force_full(),
            Event::Changed(path) => {
                if !self.roots.contains(&path.root) || check_path(&path).is_err() {
                    dirty.force_full();
                } else if !dirty.full {
                    dirty.paths.insert(path);
                    if dirty.paths.len() > MAX_DIRTY {
                        dirty.force_full();
                    }
                }
            }
        }
        Ok(())
    }

    /// The host calls this after a new watcher incarnation is authorized.
    /// Do not reset a sequence on an unauthenticated remote message.
    pub fn watcher_restarted(&mut self, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        self.last_event = None;
        let dirty = self.dirty.get_or_insert_with(|| Dirty::new(now, true));
        dirty.last = now;
        dirty.force_full();
        Ok(())
    }

    /// Earliest eligible capture time. None while an attempt is active or
    /// no work is pending. The host can arm a one-shot timer instead of poll.
    pub fn due_at(&self) -> Option<u64> {
        if self.active.is_some() {
            return None;
        }
        let dirty = self.dirty.as_ref()?;
        let deadline = dirty
            .last
            .saturating_add(self.debounce)
            .min(dirty.first.saturating_add(self.max_wait));
        Some(deadline.max(self.retry_after))
    }
    pub fn take_due(&mut self, now: u64) -> Result<Option<Ticket>, Error> {
        self.advance(now)?;
        if !self.due_at().is_some_and(|deadline| now >= deadline) {
            return Ok(None);
        }
        let id = self.last_ticket.checked_add(1).ok_or(Error::Overflow)?;
        let dirty = self.dirty.take().ok_or(Error::State)?;
        self.last_ticket = id;
        let ticket = Ticket {
            id,
            base: self.head,
            full_rescan: dirty.full,
            paths: dirty.paths.into_iter().collect(),
        };
        self.active = Some(ticket.clone());
        Ok(Some(ticket))
    }

    /// Use the existing physical source capture. Dirty paths are hints
    /// only; until incremental observation is independently validated,
    /// even a path batch uses a complete double scan.
    pub fn capture(
        &self,
        ticket: &Ticket,
        source: &Source,
        base: Option<&Revision>,
        evidence: Hash,
        writers_coordinated: bool,
    ) -> super::snapshot::Result<Capture> {
        if self.active.as_ref() != Some(ticket) || base.map(Revision::hash) != ticket.base {
            return Err(Error::Stale.into());
        }
        if source.scope() != &self.scope {
            return Err(Error::Scope.into());
        }
        let capture = source.capture(base, evidence, writers_coordinated)?;
        if !capture
            .revision()
            .manifest()
            .roots()
            .iter()
            .eq(self.roots.iter())
        {
            return Err(SnapshotError::Protocol(Error::Scope));
        }
        Ok(capture)
    }

    /// Acknowledge only after the trusted host observes the exact durable
    /// authoritative head. Unchanged captures require the old head; a new
    /// revision must be the exact child of the ticket base. Changes arriving
    /// during the attempt remain queued for the next capture.
    pub fn acknowledge(
        &mut self,
        now: u64,
        ticket: &Ticket,
        capture: &Capture,
        authoritative: Hash,
        publication_confirmed: bool,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if self.active.as_ref() != Some(ticket) || self.head != ticket.base {
            return Err(Error::Stale);
        }
        let revision = capture.revision();
        if !publication_confirmed || revision.hash() != authoritative {
            return Err(Error::Evidence);
        }
        if revision.scope() != &self.scope
            || !revision.manifest().roots().iter().eq(self.roots.iter())
        {
            return Err(Error::Scope);
        }
        if capture.unchanged() {
            if ticket.base != Some(authoritative) || capture.delta().is_some() {
                return Err(Error::Stale);
            }
        } else if revision.parent != ticket.base
            || (ticket.base.is_none() && revision.sequence() != 1)
        {
            return Err(Error::Stale);
        } else if let Some(base) = ticket.base {
            let delta = capture.delta().ok_or(Error::Evidence)?;
            if delta.base != base || delta.target != authoritative {
                return Err(Error::Evidence);
            }
        }
        self.head = Some(authoritative);
        self.active = None;
        self.retry_after = now;
        Ok(())
    }
    /// Failed/uncertain capture or publication: retain all pending work and
    /// demand a full scan after bounded backoff. If publication may have
    /// happened, the host must reconcile head before retrying.
    pub fn retry(&mut self, now: u64, ticket: &Ticket, head_reconciled: bool) -> Result<(), Error> {
        self.advance(now)?;
        if self.active.as_ref() != Some(ticket) {
            return Err(Error::Stale);
        }
        if !head_reconciled {
            return Err(Error::Evidence);
        }
        self.active = None;
        let dirty = self.dirty.get_or_insert_with(|| Dirty::new(now, true));
        dirty.force_full();
        self.retry_after = now.checked_add(self.retry).ok_or(Error::Overflow)?;
        Ok(())
    }
}
