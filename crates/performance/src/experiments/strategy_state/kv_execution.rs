//! D199 host coordination of upstream KV operations. No synthetic pages,
//! tensor serialization, transparent migration or physical allocation.
use super::{Error, Session, kv, present};
use crate::transport::Digest;
use std::collections::{BTreeMap, BTreeSet};

/// Bound intent and receipt retention even when pages are repeatedly reused.
pub const MAX_OPERATIONS: u64 = 262_144;
pub const MAX_GENERATIONS: usize = 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allocation {
    pub session: Session,
    pub format: Digest,
    pub reservation: Digest,
    pub serial: u64,
    pub index: u32,
    pub max_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Allocated {
    pub request: Allocation,
    pub page: kv::Page,
    pub receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Eviction {
    pub session: Session,
    pub format: Digest,
    pub reservation: Digest,
    pub serial: u64,
    pub page: kv::Page,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rebuild {
    pub old: Session,
    pub next: kv::Layout,
    pub reservation: Digest,
    pub history_authorization: Digest,
    pub expected_tokens: u64,
    pub started_at: u64,
    pub deadline: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rebuilt {
    pub request: Rebuild,
    pub history: Digest,
    pub replayed_tokens: u64,
    pub elapsed_micros: u64,
    pub receipt: Digest,
    pub quality_receipt: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Rebuilding,
    Draining,
    Unknown,
    Released,
}
/// Host must resolve real physical reservations and authenticate every receipt.
/// Allocation intent consumes logical capacity BEFORE an upstream operation.
pub struct Controller {
    layout: kv::Layout,
    lease: kv::Lease,
    reservation: Digest,
    serial: u64,
    pending: BTreeMap<u32, Allocation>,
    evictions: BTreeMap<u32, Eviction>,
    pending_bytes: u64,
    seen: BTreeSet<Digest>,
    reservations: BTreeSet<Digest>,
    rebuild: Option<Rebuild>,
    state: State,
}
impl Controller {
    pub fn new(layout: kv::Layout, reservation: Digest) -> Result<Self, Error> {
        if !present(reservation) {
            return Err(Error::Invalid);
        }
        Ok(Self {
            layout,
            lease: kv::Lease::new(layout)?,
            reservation,
            serial: 0,
            pending: BTreeMap::new(),
            evictions: BTreeMap::new(),
            pending_bytes: 0,
            seen: BTreeSet::new(),
            reservations: BTreeSet::from([reservation]),
            rebuild: None,
            state: State::Open,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    /// A missing callback never extends the reviewed reconstruction lease.
    pub fn expire_rebuild(&mut self, now: u64) -> Option<Rebuild> {
        let r = self.rebuild?;
        if self.state == State::Rebuilding && (now < r.started_at || now >= r.deadline) {
            self.quarantine();
            return Some(r);
        }
        None
    }
    /// Exact outstanding operations for host reconciliation, never a release.
    pub fn pending_operations(&self) -> (Vec<Allocation>, Vec<Eviction>, Option<Rebuild>) {
        (
            self.pending.values().copied().collect(),
            self.evictions.values().copied().collect(),
            self.rebuild,
        )
    }
    pub fn reserved_bytes(&self) -> Result<u64, Error> {
        self.lease
            .used_bytes()
            .checked_add(self.pending_bytes)
            .ok_or(Error::Overflow)
    }
    fn open_for_allocation(&self) -> bool {
        matches!(self.state, State::Open | State::Rebuilding)
    }
    pub fn allocate(&mut self, index: u32, max_bytes: u64) -> Result<Allocation, Error> {
        // Untimed callers may allocate only in an already open generation.
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        self.allocate_inner(index, max_bytes)
    }
    pub fn allocate_rebuild(
        &mut self,
        index: u32,
        max_bytes: u64,
        now: u64,
    ) -> Result<Allocation, Error> {
        if self.expire_rebuild(now).is_some() {
            return Err(Error::Unconfirmed);
        }
        if self.state != State::Rebuilding {
            return Err(Error::WrongState);
        }
        self.allocate_inner(index, max_bytes)
    }
    fn allocate_inner(&mut self, index: u32, max_bytes: u64) -> Result<Allocation, Error> {
        if !self.open_for_allocation() {
            return Err(Error::WrongState);
        }
        if max_bytes < self.layout.page_bytes
            || self.pending.contains_key(&index)
            || self
                .lease
                .lookup(self.layout.session, self.layout.format, index)?
                .is_some()
        {
            return Err(Error::Invalid);
        }
        let count = self
            .lease
            .page_count()
            .checked_add(self.pending.len())
            .ok_or(Error::Overflow)?;
        if count >= self.layout.max_pages
            || self
                .reserved_bytes()?
                .checked_add(max_bytes)
                .ok_or(Error::Overflow)?
                > self.layout.max_bytes
        {
            return Err(Error::Budget);
        }
        if self.serial >= MAX_OPERATIONS {
            return Err(Error::Budget);
        }
        let serial = self.serial.checked_add(1).ok_or(Error::Overflow)?;
        let a = Allocation {
            session: self.layout.session,
            format: self.layout.format,
            reservation: self.reservation,
            serial,
            index,
            max_bytes,
        };
        self.pending_bytes = self
            .pending_bytes
            .checked_add(max_bytes)
            .ok_or(Error::Overflow)?;
        self.serial = serial;
        self.pending.insert(index, a);
        Ok(a)
    }
    pub fn allocated(&mut self, r: Allocated) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        self.ack_allocation(r)
    }
    pub fn allocated_rebuild(&mut self, r: Allocated, now: u64) -> Result<(), Error> {
        if self.expire_rebuild(now).is_some() {
            return Err(Error::Unconfirmed);
        }
        if self.state != State::Rebuilding {
            return Err(Error::WrongState);
        }
        self.ack_allocation(r)
    }
    fn ack_allocation(&mut self, r: Allocated) -> Result<(), Error> {
        if !self.open_for_allocation() {
            return Err(Error::WrongState);
        }
        let result = self.allocated_inner(r);
        if result.is_err() {
            self.quarantine();
        }
        result
    }
    fn allocated_inner(&mut self, r: Allocated) -> Result<(), Error> {
        if self.pending.get(&r.request.index) != Some(&r.request)
            || r.page.index != r.request.index
            || r.page.allocated_bytes > r.request.max_bytes
        {
            return Err(Error::Drift);
        }
        if !present(r.receipt) || self.seen.contains(&r.receipt) {
            return Err(Error::Unconfirmed);
        }
        let left = self
            .pending_bytes
            .checked_sub(r.request.max_bytes)
            .ok_or(Error::Overflow)?;
        self.lease
            .record(self.layout.session, self.layout.format, r.page)?;
        self.pending.remove(&r.request.index);
        self.pending_bytes = left;
        self.seen.insert(r.receipt);
        Ok(())
    }
    /// Confirmed no-effect is distinct from a timeout. No replayed serial.
    pub fn allocation_absent(&mut self, a: Allocation, receipt: Digest) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        self.absent_inner(a, receipt)
    }
    pub fn allocation_absent_rebuild(
        &mut self,
        a: Allocation,
        receipt: Digest,
        now: u64,
    ) -> Result<(), Error> {
        if self.expire_rebuild(now).is_some() {
            return Err(Error::Unconfirmed);
        }
        if self.state != State::Rebuilding {
            return Err(Error::WrongState);
        }
        self.absent_inner(a, receipt)
    }
    fn absent_inner(&mut self, a: Allocation, receipt: Digest) -> Result<(), Error> {
        if !self.open_for_allocation() {
            return Err(Error::WrongState);
        }
        if self.pending.get(&a.index) != Some(&a) {
            self.quarantine();
            return Err(Error::Drift);
        }
        if !present(receipt) || self.seen.contains(&receipt) {
            self.quarantine();
            return Err(Error::Unconfirmed);
        }
        let Some(left) = self.pending_bytes.checked_sub(a.max_bytes) else {
            self.quarantine();
            return Err(Error::Overflow);
        };
        self.pending_bytes = left;
        self.seen.insert(receipt);
        self.pending.remove(&a.index);
        Ok(())
    }
    pub fn lookup(&self, index: u32) -> Result<Option<kv::Page>, Error> {
        if self.state != State::Open || self.evictions.contains_key(&index) {
            return Err(Error::Busy);
        }
        self.lease
            .lookup(self.layout.session, self.layout.format, index)
    }
    pub fn evict(&mut self, index: u32) -> Result<Eviction, Error> {
        if self.state != State::Open || self.evictions.contains_key(&index) {
            return Err(Error::Busy);
        }
        let page = self
            .lease
            .lookup(self.layout.session, self.layout.format, index)?
            .ok_or(Error::Unknown)?;
        if self.serial >= MAX_OPERATIONS {
            return Err(Error::Budget);
        }
        self.serial = self.serial.checked_add(1).ok_or(Error::Overflow)?;
        let e = Eviction {
            session: self.layout.session,
            format: self.layout.format,
            reservation: self.reservation,
            serial: self.serial,
            page,
        };
        self.evictions.insert(index, e);
        Ok(e)
    }
    pub fn evicted(&mut self, e: Eviction, receipt: Digest) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        if self.evictions.get(&e.page.index) != Some(&e)
            || !present(receipt)
            || self.seen.contains(&receipt)
        {
            self.quarantine();
            return Err(Error::Unconfirmed);
        }
        if let Err(e) = self
            .lease
            .evict(self.layout.session, self.layout.format, e.page, receipt)
        {
            self.quarantine();
            return Err(e);
        }
        self.evictions.remove(&e.page.index);
        self.seen.insert(receipt);
        Ok(())
    }
    fn quarantine(&mut self) {
        if matches!(self.lease.state(), kv::State::Open | kv::State::Draining) {
            let _ = self.lease.lost();
        }
        self.state = State::Unknown;
    }
    pub fn lost(&mut self) -> Result<(), Error> {
        if !matches!(
            self.state,
            State::Open | State::Rebuilding | State::Draining
        ) {
            return Err(Error::WrongState);
        }
        self.quarantine();
        Ok(())
    }
    pub fn stop(&mut self) -> Result<(), Error> {
        if !self.open_for_allocation() {
            return Err(Error::WrongState);
        }
        self.lease.stop()?;
        self.state = State::Draining;
        Ok(())
    }
    /// The external receipt covers pending allocations, eviction operations,
    /// all pages and the old physical reservation, not merely known pages.
    pub fn release(
        &mut self,
        session: Session,
        reservation: Digest,
        receipt: Digest,
        confirmed: bool,
    ) -> Result<(), Error> {
        if !matches!(self.state, State::Draining | State::Unknown) {
            return Err(Error::WrongState);
        }
        if session != self.layout.session || reservation != self.reservation {
            return Err(Error::Drift);
        }
        if !confirmed || !present(receipt) || self.seen.contains(&receipt) {
            return Err(Error::Unconfirmed);
        }
        self.lease
            .confirm_release(session, self.layout.format, receipt)?;
        self.pending.clear();
        self.evictions.clear();
        self.pending_bytes = 0;
        self.rebuild = None;
        self.seen.insert(receipt);
        self.state = State::Released;
        Ok(())
    }
    /// A new generation is NOT usable merely because a fresh empty ledger
    /// exists. Reconstruction must replay authorized history upstream.
    pub fn rebuild(
        &mut self,
        next: kv::Layout,
        reservation: Digest,
        authorization: Digest,
        tokens: u64,
        now: u64,
        deadline: u64,
    ) -> Result<Rebuild, Error> {
        if self.state != State::Released {
            return Err(Error::Busy);
        }
        if !present(reservation) || !present(authorization) || tokens == 0 || deadline <= now {
            return Err(Error::Invalid);
        }
        if self.reservations.contains(&reservation) || self.seen.contains(&authorization) {
            return Err(Error::Duplicate);
        }
        if self.reservations.len() >= MAX_GENERATIONS || self.serial >= MAX_OPERATIONS {
            return Err(Error::Budget);
        }
        let lease = self.lease.reconstruct(next, next.history)?;
        let r = Rebuild {
            old: self.layout.session,
            next,
            reservation,
            history_authorization: authorization,
            expected_tokens: tokens,
            started_at: now,
            deadline,
        };
        self.reservations.insert(reservation);
        self.seen.insert(authorization);
        self.layout = next;
        self.lease = lease;
        self.reservation = reservation;
        self.rebuild = Some(r);
        self.state = State::Rebuilding;
        Ok(r)
    }
    pub fn rebuilt(&mut self, r: Rebuilt, now: u64) -> Result<(), Error> {
        if self.state != State::Rebuilding {
            return Err(Error::WrongState);
        }
        if self.rebuild != Some(r.request)
            || now < r.request.started_at
            || now >= r.request.deadline
            || r.history != self.layout.history
            || r.replayed_tokens != r.request.expected_tokens
            || r.elapsed_micros == 0
            || !present(r.receipt)
            || !present(r.quality_receipt)
            || r.receipt == r.quality_receipt
            || self.seen.contains(&r.receipt)
            || self.seen.contains(&r.quality_receipt)
            || !self.pending.is_empty()
            || self.lease.page_count() == 0
        {
            self.quarantine();
            return Err(Error::Unconfirmed);
        }
        self.seen.insert(r.receipt);
        self.seen.insert(r.quality_receipt);
        self.rebuild = None;
        self.state = State::Open;
        Ok(())
    }
}
