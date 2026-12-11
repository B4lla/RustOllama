//! D198 independent-job data parallelism planning and lifecycle.
//! Every job runs a complete model replica, never a shard of a generation.
//! The caller owns physical leases, durable identity and dispatch (F19b/F21).
use super::{Error, Session, present};
use crate::{planning, transport::Digest};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_REPLICAS: usize = 64;
pub const MAX_JOBS: usize = 4096;
pub const MAX_DEMANDS: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Replica {
    pub id: Digest,
    pub node: Digest,
    pub model: Digest,
    pub runtime: Digest,
    pub placement: Digest,
    pub support: Digest,
    /// Full replica weights, KV, scratch and other costs per independent job.
    pub demands: Vec<planning::Demand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Job {
    pub id: u64,
    pub session: Session,
    pub request: Digest,
    pub replica: Digest,
    pub reservation: Digest,
    pub review: Digest,
    pub deadline: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Intent {
    pub job: Job,
    pub pool_snapshot: Digest,
    pub node: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Reserved,
    Running,
    Stopping,
    Unknown,
    Released,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cleanup {
    pub intent: Intent,
    pub evidence: Digest,
    /// None means cancelled/failed; Some is a verified independent result.
    pub result: Option<Digest>,
}

pub trait Authority {
    /// Authenticates exact replica inventory, scope, request and reviewed lease.
    fn admit(&mut self, intent: Intent, replica: &Replica) -> bool;
    /// Authenticates actual runtime start and allocation on the exact node.
    fn started(&mut self, intent: Intent, receipt: Digest) -> bool;
    /// Proves physical absence of every allocation; also authenticates any result.
    fn cleaned(&mut self, receipt: Cleanup) -> bool;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    Contract(Error),
    Ledger(planning::Error),
}

impl From<Error> for Failure {
    fn from(e: Error) -> Self {
        Self::Contract(e)
    }
}

impl From<planning::Error> for Failure {
    fn from(e: planning::Error) -> Self {
        Self::Ledger(e)
    }
}

#[derive(Debug, Clone, Copy)]
struct Entry {
    intent: Intent,
    state: State,
    last_clock: u64,
}

pub struct Controller<'a> {
    scope: Digest,
    snapshot: Digest,
    replicas: BTreeMap<Digest, Replica>,
    ledger: &'a mut planning::Ledger,
    jobs: BTreeMap<u64, Entry>,
    sessions: BTreeSet<Digest>,
    requests: BTreeSet<Digest>,
    reservations: BTreeSet<Digest>,
    evidence: BTreeSet<Digest>,
    stopped: bool,
    fenced: bool,
}

impl<'a> Controller<'a> {
    pub fn new(
        scope: Digest,
        snapshot: Digest,
        replicas: Vec<Replica>,
        ledger: &'a mut planning::Ledger,
    ) -> Result<Self, Failure> {
        if !present(scope)
            || !present(snapshot)
            || replicas.len() < 2
            || replicas.len() > MAX_REPLICAS
        {
            return Err(Error::Invalid.into());
        }
        let mut map = BTreeMap::new();
        let mut nodes = BTreeSet::new();
        for replica in replicas {
            if ![
                replica.id,
                replica.node,
                replica.model,
                replica.runtime,
                replica.placement,
                replica.support,
            ]
            .into_iter()
            .all(present)
                || replica.demands.is_empty()
                || replica.demands.len() > MAX_DEMANDS
                || replica.demands.iter().all(|d| d.weights == 0)
            {
                return Err(Error::Invalid.into());
            }
            // Conservative one replica per physical node; authority must verify
            // node identity and pool ownership, including shared-memory aliases.
            if !nodes.insert(replica.node) || map.insert(replica.id, replica).is_some() {
                return Err(Error::Duplicate.into());
            }
        }
        Ok(Self {
            scope,
            snapshot,
            replicas: map,
            ledger,
            jobs: BTreeMap::new(),
            sessions: BTreeSet::new(),
            requests: BTreeSet::new(),
            reservations: BTreeSet::new(),
            evidence: BTreeSet::new(),
            stopped: false,
            fenced: false,
        })
    }

    pub fn state(&self, job: u64) -> Option<State> {
        self.jobs.get(&job).map(|e| e.state)
    }

    pub fn available(&self, pool: planning::PoolId) -> Result<u64, Failure> {
        Ok(self.ledger.available(pool)?)
    }

    pub fn fenced(&self) -> bool {
        self.fenced
    }

    pub fn stop(&mut self) {
        self.stopped = true;
        for entry in self.jobs.values_mut() {
            if matches!(entry.state, State::Reserved | State::Running) {
                entry.state = State::Stopping;
            }
        }
    }

    pub fn drained(&self) -> bool {
        self.stopped && self.jobs.values().all(|e| e.state == State::Released)
    }

    /// Independent request/session IDs are never reused in this controller.
    /// No implicit balancing or same-session work stealing after loss.
    pub fn reserve(
        &mut self,
        job: Job,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<Intent, Failure> {
        if self.stopped || self.fenced {
            return Err(Error::WrongState.into());
        }
        if job.id == 0
            || !job.session.valid()
            || job.session.scope != self.scope
            || ![job.request, job.reservation, job.review]
                .into_iter()
                .all(present)
            || job.deadline <= now
        {
            return Err(Error::Invalid.into());
        }
        if self.jobs.len() >= MAX_JOBS {
            return Err(Error::Budget.into());
        }
        if self.jobs.contains_key(&job.id)
            || self.sessions.contains(&job.session.session)
            || self.requests.contains(&job.request)
            || self.reservations.contains(&job.reservation)
        {
            return Err(Error::Duplicate.into());
        }
        let replica = self.replicas.get(&job.replica).ok_or(Error::Unsupported)?;
        if (
            job.session.model,
            job.session.runtime,
            job.session.placement,
        ) != (replica.model, replica.runtime, replica.placement)
        {
            return Err(Error::Drift.into());
        }
        if self
            .jobs
            .values()
            .any(|e| e.state != State::Released && e.intent.node == replica.node)
        {
            return Err(Error::Busy.into());
        }
        let intent = Intent {
            job,
            pool_snapshot: self.snapshot,
            node: replica.node,
        };
        if !authority.admit(intent, replica) {
            return Err(Error::Unconfirmed.into());
        }
        self.ledger.reserve(job.id, &replica.demands)?;
        self.sessions.insert(job.session.session);
        self.requests.insert(job.request);
        self.reservations.insert(job.reservation);
        self.jobs.insert(
            job.id,
            Entry {
                intent,
                state: State::Reserved,
                last_clock: now,
            },
        );
        Ok(intent)
    }

    /// Invalid or expired acknowledgement may mean a physical start occurred.
    /// Retain the shared ledger credits and stop all further admissions.
    pub fn started(
        &mut self,
        intent: Intent,
        receipt: Digest,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Failure> {
        let entry = self.jobs.get_mut(&intent.job.id).ok_or(Error::WrongState)?;
        if entry.intent != intent || entry.state != State::Reserved {
            if entry.state != State::Released {
                entry.state = State::Unknown;
                self.fenced = true;
            }
            return Err(Error::Drift.into());
        }
        if now < entry.last_clock
            || now >= intent.job.deadline
            || !present(receipt)
            || self.evidence.contains(&receipt)
            || !authority.started(intent, receipt)
        {
            entry.state = State::Unknown;
            self.fenced = true;
            return Err(Error::Unconfirmed.into());
        }
        self.evidence.insert(receipt);
        entry.last_clock = now;
        entry.state = State::Running;
        Ok(())
    }

    pub fn lost(&mut self, intent: Intent) -> Result<(), Failure> {
        let entry = self.jobs.get_mut(&intent.job.id).ok_or(Error::WrongState)?;
        if entry.intent != intent || entry.state == State::Released {
            if entry.state != State::Released {
                entry.state = State::Unknown;
                self.fenced = true;
            }
            return Err(Error::Drift.into());
        }
        entry.state = State::Unknown;
        self.fenced = true;
        Ok(())
    }

    /// Exact outstanding intents for host stop/recovery; does not release credits.
    pub fn pending(&self) -> Vec<(Intent, State)> {
        self.jobs
            .values()
            .filter(|e| e.state != State::Released)
            .map(|e| (e.intent, e.state))
            .collect()
    }

    /// Expiry or a backwards host clock is uncertain physical state.
    /// Return the exact intents that must be stopped/reconciled, once.
    pub fn expire(&mut self, now: u64) -> Vec<Intent> {
        let mut expired = Vec::new();
        for entry in self.jobs.values_mut() {
            if matches!(
                entry.state,
                State::Reserved | State::Running | State::Stopping
            ) && (now < entry.last_clock || now >= entry.intent.job.deadline)
            {
                entry.state = State::Unknown;
                self.fenced = true;
                expired.push(entry.intent);
            }
        }
        expired
    }

    /// Cleanup works even after stop or quarantine. A result from an unknown
    /// job is not published by this coordinator; host may audit it separately.
    pub fn cleaned(
        &mut self,
        receipt: Cleanup,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<Option<Digest>, Failure> {
        let entry = self
            .jobs
            .get_mut(&receipt.intent.job.id)
            .ok_or(Error::WrongState)?;
        if entry.intent != receipt.intent || entry.state == State::Released {
            if entry.state != State::Released {
                entry.state = State::Unknown;
                self.fenced = true;
            }
            return Err(Error::Drift.into());
        }
        // Late cleanup can still reconcile physical absence but never publish
        // a result after the reviewed job deadline or a clock regression.
        if now < entry.last_clock || now >= receipt.intent.job.deadline {
            entry.state = State::Unknown;
            self.fenced = true;
        }
        if !present(receipt.evidence)
            || self.evidence.contains(&receipt.evidence)
            || receipt
                .result
                .is_some_and(|d| !present(d) || d == receipt.evidence)
            || !authority.cleaned(receipt)
        {
            entry.state = State::Unknown;
            self.fenced = true;
            return Err(Error::Unconfirmed.into());
        }
        let result = if entry.state == State::Running {
            receipt.result
        } else {
            None
        };
        if let Err(e) = self.ledger.release(receipt.intent.job.id, true) {
            entry.state = State::Unknown;
            self.fenced = true;
            return Err(e.into());
        }
        self.evidence.insert(receipt.evidence);
        entry.last_clock = now;
        entry.state = State::Released;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn d(n: u8) -> Digest {
        [n; 32]
    }
    fn ledger() -> Result<planning::Ledger, planning::Error> {
        planning::Ledger::new(
            &[
                planning::Pool {
                    id: 1,
                    node: 1,
                    kind: planning::PoolKind::HostRam,
                    budget: 120,
                    os_reserve: 10,
                    margin: 10,
                },
                planning::Pool {
                    id: 2,
                    node: 2,
                    kind: planning::PoolKind::HostRam,
                    budget: 120,
                    os_reserve: 10,
                    margin: 10,
                },
            ],
            planning::Limits {
                pools: 2,
                demands: 4,
                candidates: 4,
                jobs: 8,
            },
        )
    }
    fn replica(n: u8) -> Replica {
        Replica {
            id: d(n),
            node: d(n + 10),
            model: d(20),
            runtime: d(21),
            placement: d(n + 30),
            support: d(n + 40),
            demands: vec![planning::Demand {
                pool: u64::from(n),
                weights: 50,
                kv: 10,
                scratch: 5,
                other: 5,
            }],
        }
    }
    fn job(n: u8, replica: u8) -> Job {
        Job {
            id: u64::from(n),
            session: Session {
                scope: d(90),
                session: d(n + 50),
                model: d(20),
                runtime: d(21),
                placement: d(replica + 30),
                generation: 1,
            },
            request: d(n + 60),
            replica: d(replica),
            reservation: d(n + 70),
            review: d(n + 80),
            deadline: 120,
        }
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn admit(&mut self, _: Intent, _: &Replica) -> bool {
            self.0
        }
        fn started(&mut self, _: Intent, _: Digest) -> bool {
            self.0
        }
        fn cleaned(&mut self, _: Cleanup) -> bool {
            self.0
        }
    }
    fn clean(intent: Intent, n: u8) -> Cleanup {
        Cleanup {
            intent,
            evidence: d(n),
            result: Some(d(n + 1)),
        }
    }

    #[test]
    fn two_independent_jobs_reserve_full_replicas_in_separate_pools() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        let b = c.reserve(job(2, 2), 100, &mut Auth(true))?;
        assert_eq!(c.available(1)?, 30);
        assert_eq!(c.available(2)?, 30);
        c.started(a, d(101), 101, &mut Auth(true))?;
        c.started(b, d(102), 101, &mut Auth(true))?;
        assert_eq!(
            c.cleaned(clean(a, 103), 102, &mut Auth(true))?,
            Some(d(104))
        );
        assert_eq!(c.available(1)?, 100);
        assert_eq!(c.available(2)?, 30);
        c.stop();
        assert_eq!(c.cleaned(clean(b, 105), 102, &mut Auth(true))?, None);
        assert!(c.drained());
        Ok(())
    }

    #[test]
    fn one_session_cannot_be_split_or_replayed() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        let mut b = job(2, 2);
        b.session.session = a.job.session.session;
        assert_eq!(
            c.reserve(b, 100, &mut Auth(true)),
            Err(Error::Duplicate.into())
        );
        assert_eq!(
            c.reserve(job(2, 1), 100, &mut Auth(true)),
            Err(Error::Busy.into())
        );
        c.cleaned(clean(a, 103), 102, &mut Auth(true))?;
        assert_eq!(
            c.reserve(b, 100, &mut Auth(true)),
            Err(Error::Duplicate.into())
        );
        Ok(())
    }

    #[test]
    fn unknown_start_retains_credits_and_prevents_fallback() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        assert_eq!(
            c.started(a, d(101), 101, &mut Auth(false)),
            Err(Error::Unconfirmed.into())
        );
        assert!(c.fenced());
        assert_eq!(c.available(1)?, 30);
        assert_eq!(
            c.reserve(job(2, 2), 101, &mut Auth(true)),
            Err(Error::WrongState.into())
        );
        assert_eq!(
            c.cleaned(clean(a, 103), 102, &mut Auth(false)),
            Err(Error::Unconfirmed.into())
        );
        assert_eq!(c.available(1)?, 30);
        assert_eq!(c.cleaned(clean(a, 103), 102, &mut Auth(true))?, None);
        assert_eq!(c.available(1)?, 100);
        Ok(())
    }

    #[test]
    fn request_identity_cannot_be_replayed_on_another_session() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        let mut b = job(2, 2);
        b.request = a.job.request;
        assert_eq!(
            c.reserve(b, 101, &mut Auth(true)),
            Err(Error::Duplicate.into())
        );
        c.cleaned(clean(a, 103), 102, &mut Auth(true))?;
        assert_eq!(
            c.reserve(b, 103, &mut Auth(true)),
            Err(Error::Duplicate.into())
        );
        Ok(())
    }

    #[test]
    fn expired_job_is_fenced_and_late_cleanup_never_publishes() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        c.started(a, d(101), 101, &mut Auth(true))?;
        assert_eq!(c.expire(120), vec![a]);
        assert!(c.expire(121).is_empty());
        assert_eq!(c.pending(), vec![(a, State::Unknown)]);
        assert_eq!(c.available(1)?, 30);
        assert_eq!(c.cleaned(clean(a, 103), 121, &mut Auth(true))?, None);
        assert_eq!(c.available(1)?, 100);
        assert!(c.pending().is_empty());
        assert!(c.fenced());
        Ok(())
    }

    #[test]
    fn mismatched_ack_fences_active_job_and_preserves_credit() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        let mut wrong = a;
        wrong.job.request = d(99);
        assert_eq!(
            c.started(wrong, d(101), 101, &mut Auth(true)),
            Err(Error::Drift.into())
        );
        assert!(c.fenced());
        assert_eq!(c.pending(), vec![(a, State::Unknown)]);
        assert_eq!(c.available(1)?, 30);
        assert_eq!(c.cleaned(clean(a, 103), 102, &mut Auth(true))?, None);
        assert_eq!(c.available(1)?, 100);
        Ok(())
    }

    #[test]
    fn late_result_is_discarded_even_without_expire_tick() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        let a = c.reserve(job(1, 1), 100, &mut Auth(true))?;
        c.started(a, d(101), 101, &mut Auth(true))?;
        assert_eq!(c.cleaned(clean(a, 103), 120, &mut Auth(true))?, None);
        assert!(c.fenced());
        assert_eq!(c.available(1)?, 100);
        Ok(())
    }

    #[test]
    fn shared_ledger_rejects_unavailable_capacity_before_intent() -> Result<(), Failure> {
        let mut ledger = ledger()?;
        ledger.reserve(
            8,
            &[planning::Demand {
                pool: 1,
                weights: 40,
                kv: 0,
                scratch: 0,
                other: 0,
            }],
        )?;
        let mut c = Controller::new(d(90), d(91), vec![replica(1), replica(2)], &mut ledger)?;
        assert_eq!(
            c.reserve(job(1, 1), 100, &mut Auth(true)),
            Err(planning::Error::Insufficient.into())
        );
        assert_eq!(c.state(1), None);
        assert_eq!(c.available(1)?, 60);
        Ok(())
    }
}
