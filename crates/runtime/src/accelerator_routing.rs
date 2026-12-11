//! F22 reviewed selection and admission bridge. No process or SDK is started.
//! The caller authenticates evidence, maintains a single physical pool owner
//! and checks product-level permissions. These contracts do not grant them.
use crate::accelerator::{self, Digest, Key, Observation};
use crate::accelerator_session::{self, Launch, MemoryObservation, PoolCoordinator, Request, Target};

const MAX_ROUTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Limit,
    Duplicate,
    ConflictingPool,
    InvalidWorkload,
    Auxiliary(crate::auxiliary_task::Error),
    MissingRoute,
    MissingPeak,
    PeakMismatch,
    StalePeak,
    MissingMemory,
    MemoryMismatch,
    StaleMemory,
    NoFallback,
    Compatibility(accelerator::Error),
    Session(accelerator_session::Error),
}

/// Peak measurements are distinct from runtime-reported free/total memory.
/// The host must measure the full workload/configuration and authenticate the
/// evidence. Bytes are never inferred from model size or nominal device RAM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PeakReview {
    pub key: Key,
    pub workload: Digest,
    pub pool: Digest,
    pub bytes: u64,
    pub evidence: Digest,
    pub observed_at: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    pub observation: Observation,
    pub peak: Option<PeakReview>,
    pub memory: Option<MemoryObservation>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RouteStatus {
    pub key: Key,
    pub result: Result<(), Error>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    pub job: u64,
    pub workload: Digest,
    pub policy: Digest,
    pub deadline: u64,
    pub attempt_timeout: u64,
    pub max_age: u64,
    pub primary: Key,
    pub fallback: Option<Key>,
}

fn present(digest: Digest) -> bool {
    digest != [0; 32]
}

fn fresh(at: u64, now: u64, age: u64) -> bool {
    at != 0 && age != 0 && now.checked_sub(at).is_some_and(|delta| delta <= age)
}

impl Candidate {
    fn target(
        self,
        workload: Digest,
        now: u64,
        max_age: u64,
    ) -> Result<(Target, MemoryObservation), Error> {
        if !present(workload) {
            return Err(Error::InvalidWorkload);
        }
        let key = self.observation.key;
        accelerator::eligible(key, self.observation, now, max_age)
            .map_err(Error::Compatibility)?;
        let peak = self.peak.ok_or(Error::MissingPeak)?;
        if peak.key != key
            || peak.workload != workload
            || !present(peak.pool)
            || !present(peak.evidence)
            || peak.bytes == 0
        {
            return Err(Error::PeakMismatch);
        }
        if !fresh(peak.observed_at, now, max_age) {
            return Err(Error::StalePeak);
        }
        let memory = self.memory.ok_or(Error::MissingMemory)?;
        if memory.node != key.node
            || memory.pool != peak.pool
            || !present(memory.evidence)
        {
            return Err(Error::MemoryMismatch);
        }
        if !fresh(memory.observed_at, now, max_age) {
            return Err(Error::StaleMemory);
        }
        accelerator::serial_memory_check(memory.budget, Some(peak.bytes))
            .map_err(Error::Compatibility)?;
        Ok((
            Target {
                observation: self.observation,
                measured_peak: peak.bytes,
                peak_evidence: peak.evidence,
            },
            memory,
        ))
    }
}

/// A bounded snapshot. Two backends for one physical device may coexist, but
/// the same physical identity may not name two pools. Correlation between
/// different physical devices (e.g. CPU and integrated GPU) is host evidence,
/// not something this snapshot can infer.
pub struct Catalog<'a> {
    routes: &'a [Candidate],
}

impl<'a> Catalog<'a> {
    pub fn new(routes: &'a [Candidate]) -> Result<Self, Error> {
        if routes.len() > MAX_ROUTES {
            return Err(Error::Limit);
        }
        for (index, route) in routes.iter().enumerate() {
            let key = route.observation.key;
            key.validate().map_err(Error::Compatibility)?;
            for other in &routes[..index] {
                let previous = other.observation.key;
                if previous == key {
                    return Err(Error::Duplicate);
                }
                if previous.node == key.node && previous.device_id == key.device_id {
                    if previous.device != key.device {
                        return Err(Error::ConflictingPool);
                    }
                    if let (Some(a), Some(b)) = (route.memory, other.memory) {
                        if a.pool != b.pool {
                            return Err(Error::ConflictingPool);
                        }
                    }
                }
            }
        }
        Ok(Self { routes })
    }

    fn exact(&self, key: Key) -> Result<Candidate, Error> {
        self.routes
            .iter()
            .find(|route| route.observation.key == key)
            .copied()
            .ok_or(Error::MissingRoute)
    }

    /// Display per-route eligibility without ranking, executing or interpreting
    /// unknown support as incompatibility. No result authorizes dispatch.
    pub fn inspect(&self, workload: Digest, now: u64, max_age: u64) -> Vec<RouteStatus> {
        self.routes
            .iter()
            .map(|route| RouteStatus {
                key: route.observation.key,
                result: route.target(workload, now, max_age).map(|_| ()),
            })
            .collect()
    }

    /// Select only the approved primary. Re-evaluate the exact candidate and
    /// its current memory evidence while the pool has exclusive mutable access.
    /// No implicit substitution even when CPU is present and eligible.
    pub fn begin(
        &self,
        pool: &mut PoolCoordinator,
        incarnation: u64,
        plan: Plan,
        now: u64,
    ) -> Result<Launch, Error> {
        let (primary, memory) = self
            .exact(plan.primary)?
            .target(plan.workload, now, plan.max_age)?;
        if let Some(alternate) = plan.fallback {
            accelerator::validate_fallback(plan.primary, alternate)
                .map_err(Error::Compatibility)?;
        }
        pool.begin(
            incarnation,
            Request {
                job: plan.job,
                workload: plan.workload,
                policy: plan.policy,
                deadline: plan.deadline,
                attempt_timeout: plan.attempt_timeout,
                max_age: plan.max_age,
                primary,
                fallback: plan.fallback,
            },
            memory,
            now,
        )
        .map_err(Error::Session)
    }

    /// Connect a prepared auxiliary workload to the same reviewed admission
    /// path. Neither a different model nor substituted tokens are accepted.
    pub fn begin_auxiliary(
        &self,
        pool: &mut PoolCoordinator,
        incarnation: u64,
        plan: Plan,
        prepared: &crate::auxiliary_task::Prepared,
        now: u64,
    ) -> Result<Launch, Error> {
        prepared.check_key(plan.primary).map_err(Error::Auxiliary)?;
        if let Some(alternate) = plan.fallback {
            prepared.check_key(alternate).map_err(Error::Auxiliary)?;
        }
        if plan.workload != prepared.workload() {
            return Err(Error::InvalidWorkload);
        }
        self.begin(pool, incarnation, plan, now)
    }

    /// The original job controls the fallback key, workload and TTL. New
    /// observations must satisfy the session's post-cleanup requirements.
    /// A snapshot cannot replace an approved fallback or change the job.
    pub fn fallback(
        &self,
        pool: &mut PoolCoordinator,
        incarnation: u64,
        now: u64,
    ) -> Result<Launch, Error> {
        let request = pool.request_for(incarnation).map_err(Error::Session)?;
        let key = request.fallback.ok_or(Error::NoFallback)?;
        let (target, memory) = self
            .exact(key)?
            .target(request.workload, now, request.max_age)?;
        pool.start_fallback(incarnation, target, memory, now)
            .map_err(Error::Session)
    }
}
