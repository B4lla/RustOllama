//! D201: bounded experimental expert-cache lifecycle, not a physical cache.
//! The original router remains authoritative. No per-token fetch or eviction
//! policy is implemented here; physical leases and receipts belong to the host.
use super::{Error, MAX_EXPERTS, Session, moe, present};
use crate::transport::Digest;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_OPERATIONS: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Prefetch,
    Release,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intent {
    pub session: Session,
    pub expert: moe::Expert,
    pub action: Action,
    pub operation: Digest,
    pub reservation: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Applied,
    NoEffect,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub intent: Intent,
    pub evidence: Digest,
    pub effect: Effect,
}

/// Must authenticate the exact host allocation, effective pool and operation.
/// A release of an uncertain allocation must prove physical absence.
pub trait Authority {
    fn verify(&mut self, receipt: Receipt) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Prefetching,
    Cached,
    Releasing,
    Unknown,
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    expert: moe::Expert,
    reservation: Digest,
    intent: Intent,
    state: State,
    no_effect: Option<Digest>,
}

pub struct Cache<'a> {
    plan: &'a moe::Plan,
    caps: BTreeMap<Digest, u64>,
    used: BTreeMap<Digest, u64>,
    entries: BTreeMap<moe::ExpertId, Entry>,
    operations: BTreeSet<Digest>,
    reservations: BTreeSet<Digest>,
    receipts: BTreeSet<Digest>,
    stopped: bool,
    fenced: bool,
}

impl<'a> Cache<'a> {
    /// Caps are dedicated experimental cache credits, not reported free VRAM.
    /// The caller must acquire the real lease before dispatching an intent.
    pub fn new(plan: &'a moe::Plan, caps: &[moe::Pool]) -> Result<Self, Error> {
        if caps.is_empty() || caps.len() > MAX_EXPERTS {
            return Err(Error::Invalid);
        }
        let mut map = BTreeMap::new();
        for p in caps {
            if !present(p.id) || p.weight_budget == 0 {
                return Err(Error::Invalid);
            }
            if plan.weight_bytes(p.id).is_none() {
                return Err(Error::Drift);
            }
            if map.insert(p.id, p.weight_budget).is_some() {
                return Err(Error::Duplicate);
            }
        }
        Ok(Self {
            plan,
            caps: map,
            used: BTreeMap::new(),
            entries: BTreeMap::new(),
            operations: BTreeSet::new(),
            reservations: BTreeSet::new(),
            receipts: BTreeSet::new(),
            stopped: false,
            fenced: false,
        })
    }

    pub fn used(&self, pool: Digest) -> u64 {
        self.used.get(&pool).copied().unwrap_or(0)
    }
    pub fn state(&self, id: moe::ExpertId) -> Option<State> {
        self.entries.get(&id).map(|e| e.state)
    }
    pub fn fenced(&self) -> bool {
        self.fenced
    }
    pub fn drained(&self) -> bool {
        self.stopped && self.entries.is_empty()
    }
    pub fn stop(&mut self) {
        self.stopped = true;
    }

    fn check_operation(&self, operation: Digest, cleanup: bool) -> Result<(), Error> {
        if !present(operation) {
            return Err(Error::Invalid);
        }
        if self.operations.contains(&operation) {
            return Err(Error::Duplicate);
        }
        // Reserve one release slot for every outstanding entry. Cleanup remains
        // possible after prefetch admission reaches its lifetime limit.
        if self.operations.len() >= MAX_OPERATIONS
            || (!cleanup
                && self
                    .operations
                    .len()
                    .checked_add(self.entries.len())
                    .and_then(|n| n.checked_add(2))
                    .is_none_or(|n| n > MAX_OPERATIONS))
        {
            return Err(Error::Budget);
        }
        Ok(())
    }

    /// The host may only prefetch complete original expert weights. No caller
    /// provided byte estimate, routing substitution or cross-pool relocation.
    pub fn prefetch(
        &mut self,
        id: moe::ExpertId,
        operation: Digest,
        reservation: Digest,
    ) -> Result<Intent, Error> {
        if self.stopped || self.fenced {
            return Err(Error::WrongState);
        }
        self.check_operation(operation, false)?;
        if !present(reservation) || operation == reservation {
            return Err(Error::Invalid);
        }
        if self.reservations.contains(&reservation) || self.entries.contains_key(&id) {
            return Err(Error::Duplicate);
        }
        let expert = self.plan.cache_expert(id).ok_or(Error::Routing)?;
        if expert.residency == moe::Residency::Resident {
            return Err(Error::Unsupported);
        }
        let cap = self.caps.get(&expert.pool).copied().ok_or(Error::Drift)?;
        let next = self
            .used(expert.pool)
            .checked_add(expert.bytes)
            .ok_or(Error::Overflow)?;
        if next > cap {
            return Err(Error::Budget);
        }
        let intent = Intent {
            session: self.plan.cache_session(),
            expert,
            action: Action::Prefetch,
            operation,
            reservation,
        };
        self.entries.insert(
            id,
            Entry {
                expert,
                reservation,
                intent,
                state: State::Prefetching,
                no_effect: None,
            },
        );
        self.used.insert(expert.pool, next);
        self.operations.insert(operation);
        self.reservations.insert(reservation);
        Ok(intent)
    }

    /// Cancels further admissions and preserves every byte after uncertainty.
    pub fn lost(&mut self, intent: Intent) -> Result<(), Error> {
        let entry = self
            .entries
            .get_mut(&intent.expert.id)
            .ok_or(Error::WrongState)?;
        if entry.intent != intent || !matches!(entry.state, State::Prefetching | State::Releasing) {
            return Err(Error::Drift);
        }
        entry.state = State::Unknown;
        self.fenced = true;
        Ok(())
    }

    /// Release is possible in fenced/stopped state. Retrying an uncertain
    /// release is forbidden: the original intent must be reconciled instead.
    pub fn release(&mut self, id: moe::ExpertId, operation: Digest) -> Result<Intent, Error> {
        self.check_operation(operation, true)?;
        let e = self.entries.get_mut(&id).ok_or(Error::WrongState)?;
        if e.state != State::Cached
            && !(e.state == State::Unknown && e.intent.action == Action::Prefetch)
        {
            return Err(Error::WrongState);
        }
        let intent = Intent {
            session: self.plan.cache_session(),
            expert: e.expert,
            action: Action::Release,
            operation,
            reservation: e.reservation,
        };
        e.intent = intent;
        e.state = State::Releasing;
        e.no_effect = None;
        self.operations.insert(operation);
        Ok(intent)
    }

    /// Only authenticated effects may mutate residency or free cache credits.
    /// Invalid evidence for an outstanding intent fences the entire cache.
    pub fn finish(
        &mut self,
        receipt: Receipt,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        let id = receipt.intent.expert.id;
        let e = self.entries.get(&id).copied().ok_or(Error::WrongState)?;
        if e.intent != receipt.intent
            || !matches!(
                e.state,
                State::Prefetching | State::Releasing | State::Unknown
            )
        {
            return Err(Error::Drift);
        }
        if !present(receipt.evidence)
            || receipt.evidence == e.intent.operation
            || receipt.evidence == e.reservation
            || self.receipts.contains(&receipt.evidence)
            || receipt.effect == Effect::Unknown
            || !authority.verify(receipt)
        {
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.state = State::Unknown;
            }
            self.fenced = true;
            return Err(Error::Unconfirmed);
        }
        // NoEffect on release does not establish absence. Retain the lease;
        // reconcile with an authenticated Applied receipt for the same intent.
        if e.intent.action == Action::Release && receipt.effect == Effect::NoEffect {
            if e.no_effect.is_none() {
                self.receipts.insert(receipt.evidence);
                if let Some(entry) = self.entries.get_mut(&id) {
                    entry.no_effect = Some(receipt.evidence);
                }
            }
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.state = State::Unknown;
            }
            self.fenced = true;
            return Err(Error::Unconfirmed);
        }
        if e.intent.action == Action::Prefetch && receipt.effect == Effect::Applied {
            if let Some(entry) = self.entries.get_mut(&id) {
                entry.state = State::Cached;
            }
        } else {
            let remaining = self
                .used(e.expert.pool)
                .checked_sub(e.expert.bytes)
                .ok_or(Error::Overflow)?;
            self.used.insert(e.expert.pool, remaining);
            self.entries.remove(&id);
        }
        self.receipts.insert(receipt.evidence);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(n: u8) -> Digest {
        [n; 32]
    }
    fn id(n: u32) -> moe::ExpertId {
        moe::ExpertId {
            layer: 0,
            expert: n,
        }
    }
    fn plan() -> Result<moe::Plan, Error> {
        let session = Session {
            scope: d(1),
            session: d(2),
            model: d(3),
            runtime: d(4),
            placement: d(5),
            generation: 1,
        };
        moe::Plan::new(
            moe::Configuration {
                session,
                architecture: d(6),
                router: d(7),
                upstream_support: d(8),
                actual_placement: d(5),
                target_1gbe: true,
                opt_in: true,
            },
            &[moe::Layer {
                id: 0,
                experts: 3,
                top_k: 1,
            }],
            &[moe::Pool {
                id: d(9),
                weight_budget: 300,
            }],
            &[
                moe::Expert {
                    id: id(0),
                    pool: d(9),
                    weights: d(10),
                    bytes: 100,
                    residency: moe::Residency::LocalOffload,
                },
                moe::Expert {
                    id: id(1),
                    pool: d(9),
                    weights: d(11),
                    bytes: 100,
                    residency: moe::Residency::Cached,
                },
                moe::Expert {
                    id: id(2),
                    pool: d(9),
                    weights: d(12),
                    bytes: 100,
                    residency: moe::Residency::Resident,
                },
            ],
        )
    }
    fn cache(p: &moe::Plan) -> Result<Cache<'_>, Error> {
        Cache::new(
            p,
            &[moe::Pool {
                id: d(9),
                weight_budget: 100,
            }],
        )
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn verify(&mut self, _: Receipt) -> bool {
            self.0
        }
    }
    fn receipt(intent: Intent, evidence: u8, effect: Effect) -> Receipt {
        Receipt {
            intent,
            evidence: d(evidence),
            effect,
        }
    }

    #[test]
    fn prefetch_reserves_full_weight_and_release_frees_only_on_confirmation() -> Result<(), Error> {
        let p = plan()?;
        let mut c = cache(&p)?;
        let a = c.prefetch(id(0), d(20), d(21))?;
        assert_eq!(c.used(d(9)), 100);
        assert_eq!(c.prefetch(id(1), d(22), d(23)), Err(Error::Budget));
        c.finish(receipt(a, 24, Effect::Applied), &mut Auth(true))?;
        let b = c.release(id(0), d(25))?;
        assert_eq!(c.used(d(9)), 100);
        c.finish(receipt(b, 26, Effect::Applied), &mut Auth(true))?;
        assert_eq!(c.used(d(9)), 0);
        assert_eq!(c.prefetch(id(1), d(27), d(21)), Err(Error::Duplicate));
        Ok(())
    }

    #[test]
    fn resident_expert_and_unknown_pool_are_not_prefetch_targets() -> Result<(), Error> {
        let p = plan()?;
        let mut c = cache(&p)?;
        assert_eq!(c.prefetch(id(2), d(20), d(21)), Err(Error::Unsupported));
        assert!(matches!(
            Cache::new(
                &p,
                &[moe::Pool {
                    id: d(99),
                    weight_budget: 1
                }]
            ),
            Err(Error::Drift)
        ));
        assert_eq!(c.used(d(9)), 0);
        Ok(())
    }

    #[test]
    fn uncertain_prefetch_fences_and_requires_authenticated_cleanup() -> Result<(), Error> {
        let p = plan()?;
        let mut c = cache(&p)?;
        let a = c.prefetch(id(0), d(20), d(21))?;
        assert_eq!(
            c.finish(receipt(a, 22, Effect::Applied), &mut Auth(false)),
            Err(Error::Unconfirmed)
        );
        assert!(c.fenced());
        assert_eq!(c.used(d(9)), 100);
        assert_eq!(c.prefetch(id(1), d(23), d(24)), Err(Error::WrongState));
        let b = c.release(id(0), d(25))?;
        assert_eq!(
            c.finish(receipt(a, 26, Effect::Applied), &mut Auth(true)),
            Err(Error::Drift)
        );
        c.finish(receipt(b, 27, Effect::Applied), &mut Auth(true))?;
        c.stop();
        assert!(c.drained());
        Ok(())
    }

    #[test]
    fn uncertain_release_cannot_be_replayed_or_free_credits_on_no_effect() -> Result<(), Error> {
        let p = plan()?;
        let mut c = cache(&p)?;
        let a = c.prefetch(id(0), d(20), d(21))?;
        c.finish(receipt(a, 22, Effect::Applied), &mut Auth(true))?;
        let b = c.release(id(0), d(23))?;
        assert_eq!(
            c.finish(receipt(b, 24, Effect::NoEffect), &mut Auth(true)),
            Err(Error::Unconfirmed)
        );
        assert_eq!(c.release(id(0), d(25)), Err(Error::WrongState));
        assert_eq!(c.used(d(9)), 100);
        c.finish(receipt(b, 26, Effect::Applied), &mut Auth(true))?;
        assert_eq!(c.used(d(9)), 0);
        Ok(())
    }

    #[test]
    fn stop_drains_without_new_work_and_no_effect_prefetch_releases_credit() -> Result<(), Error> {
        let p = plan()?;
        let mut c = cache(&p)?;
        let a = c.prefetch(id(0), d(20), d(21))?;
        c.stop();
        assert!(!c.drained());
        assert_eq!(c.prefetch(id(1), d(22), d(23)), Err(Error::WrongState));
        c.finish(receipt(a, 24, Effect::NoEffect), &mut Auth(true))?;
        assert!(c.drained());
        assert_eq!(c.used(d(9)), 0);
        Ok(())
    }
}
