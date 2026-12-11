//! Host-fed local attachment lifecycle. This is a cache-side fence, not an
//! authenticated authority or durable revocation journal. Never restore grants
//! from cache; rehydrate from the authoritative host before enabling reads.
use crate::retrieval::{Label, SourceRef};
use crate::{Hash, Scope};
use std::collections::BTreeMap;
const MAX_RECORDS: usize = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Invalid,
    Capacity,
    Pending,
    Missing,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Active,
    RevokedPendingCleanup,
    RevokedClean,
}
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    source: SourceRef,
    epoch: u64,
    state: State,
}
pub struct Registry {
    scope: Scope,
    epoch: u64,
    cap: usize,
    records: BTreeMap<Label, Record>,
}
/// Snapshot of a current local read grant. Not a bearer token; recheck
/// live registry and authoritative ACL immediately before each effect.
pub struct Lease {
    scope: Scope,
    source: SourceRef,
    epoch: u64,
}
impl Lease {
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}
/// Exact cache-cleanup request, independent of read access. Retained until
/// the host confirms every required cleanup; no automatic deletion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Withdrawal {
    scope: Scope,
    source: SourceRef,
    epoch: u64,
}
impl Withdrawal {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn source(&self) -> &SourceRef {
        &self.source
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    pub index_removed: bool,
    pub context_detached: bool,
    pub cas_reference_released: bool,
    pub evidence: Hash,
}
impl Registry {
    pub fn new(scope: Scope, cap: usize) -> Result<Self, Error> {
        if !(1..=MAX_RECORDS).contains(&cap) {
            return Err(Error::Capacity);
        }
        Ok(Self {
            scope,
            epoch: 0,
            cap,
            records: BTreeMap::new(),
        })
    }
    fn check(&self, scope: &Scope) -> Result<(), Error> {
        if scope != &self.scope {
            Err(Error::Denied)
        } else {
            Ok(())
        }
    }
    fn next(&self) -> Result<u64, Error> {
        self.epoch.checked_add(1).ok_or(Error::Capacity)
    }
    pub fn epoch(&self) -> u64 {
        self.epoch
    }
    /// Explicit host-approved registration; no implicit replacement and no
    /// resurrection of a revoked exact snapshot. Require a fresh source hash
    /// and completed withdrawal before reusing a label.
    pub fn register(
        &mut self,
        scope: &Scope,
        expected: u64,
        source: SourceRef,
        approved: bool,
    ) -> Result<u64, Error> {
        self.check(scope)?;
        if expected != self.epoch {
            return Err(Error::Stale);
        }
        if !approved {
            return Err(Error::Denied);
        }
        if source.hash == [0; 32] {
            return Err(Error::Invalid);
        }
        if let Some(old) = self.records.get(&source.label) {
            match old.state {
                State::Active if old.source == source => return Ok(self.epoch),
                State::Active | State::RevokedPendingCleanup => return Err(Error::Pending),
                State::RevokedClean if old.source == source => return Err(Error::Denied),
                State::RevokedClean => {}
            }
        } else if self.records.len() >= self.cap {
            return Err(Error::Capacity);
        }
        let next = self.next()?;
        self.records.insert(
            source.label.clone(),
            Record {
                source,
                epoch: next,
                state: State::Active,
            },
        );
        self.epoch = next;
        Ok(next)
    }
    pub fn lease(&self, scope: &Scope, source: &SourceRef) -> Result<Lease, Error> {
        self.check(scope)?;
        let r = self.records.get(&source.label).ok_or(Error::Missing)?;
        if r.source != *source {
            return Err(Error::Stale);
        }
        if r.state != State::Active {
            return Err(Error::Denied);
        }
        Ok(Lease {
            scope: scope.clone(),
            source: source.clone(),
            epoch: r.epoch,
        })
    }
    pub fn validate(&self, scope: &Scope, lease: &Lease) -> Result<(), Error> {
        self.check(scope)?;
        if &lease.scope != scope {
            return Err(Error::Denied);
        }
        let current = self.lease(scope, &lease.source)?;
        if current.epoch != lease.epoch {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Invalidate before any async cleanup. Failed cleanup does not restore
    /// access. Idempotent exact revoke returns the original pending ticket.
    pub fn revoke(
        &mut self,
        scope: &Scope,
        expected: u64,
        source: &SourceRef,
    ) -> Result<Withdrawal, Error> {
        self.check(scope)?;
        if expected != self.epoch {
            return Err(Error::Stale);
        }
        let old = self.records.get(&source.label).ok_or(Error::Missing)?;
        if old.source != *source {
            return Err(Error::Stale);
        }
        if old.state != State::Active {
            return Ok(Withdrawal {
                scope: scope.clone(),
                source: source.clone(),
                epoch: old.epoch,
            });
        }
        let next = self.next()?;
        let r = self.records.get_mut(&source.label).ok_or(Error::Missing)?;
        r.epoch = next;
        r.state = State::RevokedPendingCleanup;
        self.epoch = next;
        Ok(Withdrawal {
            scope: scope.clone(),
            source: source.clone(),
            epoch: next,
        })
    }
    pub fn pending(&self, scope: &Scope) -> Result<Vec<Withdrawal>, Error> {
        self.check(scope)?;
        Ok(self
            .records
            .values()
            .filter(|r| r.state == State::RevokedPendingCleanup)
            .map(|r| Withdrawal {
                scope: scope.clone(),
                source: r.source.clone(),
                epoch: r.epoch,
            })
            .collect())
    }
    pub fn state(&self, scope: &Scope, ticket: &Withdrawal) -> Result<State, Error> {
        self.check(scope)?;
        if &ticket.scope != scope {
            return Err(Error::Denied);
        }
        let r = self
            .records
            .get(&ticket.source.label)
            .ok_or(Error::Missing)?;
        if r.source != ticket.source || r.epoch != ticket.epoch || r.state == State::Active {
            return Err(Error::Stale);
        }
        Ok(r.state)
    }
    /// Host must attest actual index/context/CAS reference cleanup. This is
    /// logical release, not evidence of physical deletion or remote erasure.
    pub fn acknowledge(
        &mut self,
        scope: &Scope,
        expected: u64,
        ticket: &Withdrawal,
        cleanup: Cleanup,
    ) -> Result<u64, Error> {
        if expected != self.epoch {
            return Err(Error::Stale);
        }
        let state = self.state(scope, ticket)?;
        if state == State::RevokedClean {
            return Ok(self.epoch);
        }
        if !cleanup.index_removed
            || !cleanup.context_detached
            || !cleanup.cas_reference_released
            || cleanup.evidence == [0; 32]
        {
            return Err(Error::Pending);
        }
        let next = self.next()?;
        self.records
            .get_mut(&ticket.source.label)
            .ok_or(Error::Missing)?
            .state = State::RevokedClean;
        self.epoch = next;
        Ok(next)
    }
}
