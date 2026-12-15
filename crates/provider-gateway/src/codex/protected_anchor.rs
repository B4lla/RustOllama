//! Profile and account registry anchors backed by the SAME independent
//! protected witness as the Credential Broker, with distinct namespace keys.
//! The journal's head is not a trusted floor. No local file fallback and no
//! auto-provision during reopen. OS application witnesses protect against
//! app-only rollback, not rollback of the OS/keyring itself.
use super::{checkpoint::Anchor, profile_journal::{AnchorStore, Error}};
use crate::credential_broker::anchor::{self, Key, Kind, Stamp, Store};
use ai_domain::OwnerId;
use std::sync::Arc;

pub struct ProtectedAnchor { key: Key, store: Arc<dyn Store>, known: Anchor, poisoned: bool }
fn stamp(a: Anchor) -> Stamp { Stamp { revision: a.sequence, digest: a.tail } }
fn from_stamp(s: Stamp) -> Result<Anchor, Error> {
    if s.digest == [0;32] { return Err(Error::Integrity); }
    Ok(Anchor { sequence: s.revision, tail: s.digest })
}
fn key(installation: [u8;32], owner: OwnerId, kind: Kind) -> Result<Key, Error> {
    if !matches!(kind, Kind::CodexProfiles | Kind::CodexRegistry) { return Err(Error::Review); }
    Key::new(installation, owner, kind).map_err(|_| Error::Review)
}
impl ProtectedAnchor {
    /// Explicit new installation, after a newly created journal's genesis
    /// was independently reviewed. A missing witness on reopen is NOT new.
    pub fn provision(store: Arc<dyn Store>, installation: [u8;32], owner: OwnerId,
        kind: Kind, initial: Anchor, confirmed: bool) -> Result<Self, Error> {
        if !confirmed || initial.sequence != 0 || initial.tail == [0;32] { return Err(Error::Review); }
        let key = key(installation, owner, kind)?;
        if store.read(&key).map_err(|_| Error::Uncertain)?.is_some() { return Err(Error::Busy); }
        store.compare_exchange(&key, None, stamp(initial)).map_err(|_| Error::Uncertain)?;
        if store.read(&key).map_err(|_| Error::Uncertain)? != Some(stamp(initial)) { return Err(Error::Uncertain); }
        Ok(Self { key, store, known: initial, poisoned: false })
    }
    /// Read independent floor; the journal MUST subsequently match exactly.
    pub fn open(store: Arc<dyn Store>, installation: [u8;32], owner: OwnerId, kind: Kind)
        -> Result<Self, Error> {
        let key = key(installation, owner, kind)?;
        let known = from_stamp(store.read(&key).map_err(|_| Error::Uncertain)?.ok_or(Error::Stale)?)?;
        Ok(Self { key, store, known, poisoned: false })
    }
}
impl AnchorStore for ProtectedAnchor {
    fn current(&mut self) -> Result<Anchor, Error> {
        if self.poisoned { return Err(Error::Uncertain); }
        match self.store.read(&self.key) {
            Ok(Some(s)) if s == stamp(self.known) => Ok(self.known),
            _ => { self.poisoned = true; Err(Error::Uncertain) }
        }
    }
    fn compare_and_swap(&mut self, previous: Anchor, next: Anchor) -> Result<(), Error> {
        if self.current()? != previous || previous.sequence.checked_add(1) != Some(next.sequence)
            || next.tail == previous.tail || next.tail == [0;32] { return Err(Error::Stale); }
        // Latch BEFORE the external side effect, including ambiguous errors.
        self.poisoned = true;
        self.store.compare_exchange(&self.key, Some(stamp(previous)), stamp(next)).map_err(|_| Error::Uncertain)?;
        if self.store.read(&self.key).map_err(|_| Error::Uncertain)? != Some(stamp(next)) {
            return Err(Error::Uncertain);
        }
        self.known = next; self.poisoned = false;
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use std::{collections::BTreeMap, sync::Mutex};
    #[derive(Default)]
    struct Witness(Mutex<BTreeMap<u8,Stamp>>);
    impl Store for Witness {
        fn read(&self, key: &Key) -> Result<Option<Stamp>, anchor::Error> {
            Ok(self.0.lock().map_err(|_| anchor::Error::Unavailable)?.get(&key.kind().tag()).copied())
        }
        fn compare_exchange(&self, key: &Key, expected: Option<Stamp>, next: Stamp) -> Result<(),anchor::Error> {
            let mut rows = self.0.lock().map_err(|_| anchor::Error::Unavailable)?;
            if rows.get(&key.kind().tag()).copied() != expected { return Err(anchor::Error::Conflict); }
            rows.insert(key.kind().tag(), next); Ok(())
        }
    }
    #[test]
    fn separate_namespaces_and_stale_anchor_never_roll_back() {
        let store = Arc::new(Witness::default());
        let owner = OwnerId::parse("owner").unwrap();
        let initial = Anchor { sequence: 0, tail: [1;32] };
        let next = Anchor { sequence: 1, tail: [2;32] };
        let install = [3;32];
        assert!(ProtectedAnchor::open(store.clone(), install, owner.clone(), Kind::CodexProfiles).is_err());
        let mut a = ProtectedAnchor::provision(store.clone(), install, owner.clone(), Kind::CodexProfiles, initial, true).unwrap();
        let mut stale = ProtectedAnchor::open(store.clone(), install, owner.clone(), Kind::CodexProfiles).unwrap();
        let mut b = ProtectedAnchor::provision(store.clone(), install, owner.clone(), Kind::CodexRegistry, initial, true).unwrap();
        a.compare_and_swap(initial, next).unwrap();
        assert_eq!(b.current().unwrap(), initial);
        assert!(stale.current().is_err());
        assert!(stale.compare_and_swap(initial, next).is_err());
        assert!(ProtectedAnchor::provision(store.clone(), install, owner.clone(), Kind::CodexProfiles, initial, true).is_err());
        assert_eq!(ProtectedAnchor::open(store, install, owner, Kind::CodexProfiles).unwrap().current().unwrap(), next);
    }
}
