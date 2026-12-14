//! D198 reviewed hybrid and tensor placement plans. No tensor slicing,
//! allocation, dispatch or automatic fallback. The F21 scheduler owns the
//! only live ledger; this module produces exact bounded reservation demands.
use super::{Error, present};
use crate::{
    experiments::campaign::{
        Key, Kind,
        integration::{ReservationPlan, ReservationReview},
    },
    planning::{Demand, Pool, PoolKind},
    transport::Digest,
};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_DEVICES: usize = 16;
pub const MAX_SEGMENTS: usize = 64;
pub const MAX_POOLS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DeviceKind {
    Cpu,
    IntegratedGpu,
    DiscreteGpu,
    Npu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Device {
    pub id: Digest,
    pub node: u64,
    pub kind: DeviceKind,
    pub pool: u64,
    pub driver: Digest,
    pub effective_support: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub weights: u64,
    pub kv: u64,
    pub scratch: u64,
    pub other: u64,
}
impl Memory {
    fn demand(self, pool: u64) -> Result<Demand, Error> {
        if self.weights == 0 || self.kv == 0 || self.scratch == 0 {
            return Err(Error::Invalid);
        }
        self.weights
            .checked_add(self.kv)
            .and_then(|v| v.checked_add(self.scratch))
            .and_then(|v| v.checked_add(self.other))
            .ok_or(Error::Overflow)?;
        Ok(Demand {
            pool,
            weights: self.weights,
            kv: self.kv,
            scratch: self.scratch,
            other: self.other,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Segment {
    pub device: Digest,
    pub first_layer: u32,
    pub end_layer: u32,
    pub tensor_manifest: Digest,
    pub memory: Memory,
    pub support: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shard {
    pub device: Digest,
    pub rank: u16,
    /// Exact upstream tensor manifest, not an arbitrary GGUF byte range.
    pub tensor_manifest: Digest,
    pub memory: Memory,
    pub support: Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub a: Digest,
    pub b: Digest,
    pub evidence: Digest,
    pub observed_at: u64,
    /// Negotiated link speed and measured useful collective throughput.
    pub negotiated_bps: u64,
    pub measured_bps: u64,
    pub p95_micros: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LinkPolicy {
    pub min_measured_bps: u64,
    pub max_p95_micros: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub key: Key,
    pub snapshot: Digest,
    pub plan_digest: Digest,
    pub review: Digest,
    pub upstream: Digest,
    pub quality: Digest,
    pub observed_at: u64,
    pub expires_at: u64,
    pub opt_in: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Topology {
    Hybrid {
        total_layers: u32,
        segments: Vec<Segment>,
    },
    Tensor {
        collective: Digest,
        shards: Vec<Shard>,
        links: Vec<Link>,
        policy: LinkPolicy,
    },
}

/// Authenticate the whole topology, manifests, physical pool ownership,
/// actual compatibility, measured collective/quality and plan digest. The
/// receipt must bind the supplied ReservationReview and exact demands.
pub trait Authority {
    fn verify(
        &mut self,
        binding: Binding,
        devices: &[Device],
        pools: &[Pool],
        topology: &Topology,
        reservation: &ReservationPlan,
    ) -> bool;
}

/// Non-clone admission candidate, not an execution permit. Scheduler::admit
/// still checks flags, catalog, durable journal and live memory accounting.
pub struct Placement {
    binding: Binding,
    devices: Vec<Device>,
    pools: Vec<Pool>,
    topology: Topology,
    reservation: ReservationPlan,
    prepared_at: u64,
    valid_until: u64,
}

impl Placement {
    pub fn demands(&self) -> &[Demand] {
        &self.reservation.demands
    }

    /// The shortest reviewed evidence, reservation or link lifetime.
    pub fn valid_until(&self) -> u64 {
        self.valid_until
    }

    #[cfg(feature = "sqlite-experiments")]
    pub(crate) fn binding(&self) -> Binding {
        self.binding
    }

    /// Preview only the exact durable reservation for signing by the host.
    /// The backend v2 digest also binds the authenticated topology and its
    /// effective lifetime, in addition to boot, pools, job and revisions.
    #[cfg(feature = "sqlite-experiments")]
    pub fn durable_plan(
        &self,
        boot: Digest,
    ) -> Result<crate::experiments::campaign::backend::Plan, Error> {
        if !present(boot) {
            return Err(Error::Invalid);
        }
        let r = self.reservation.review;
        let p = crate::experiments::campaign::backend::Plan {
            attempt: r.attempt,
            boot,
            pool_snapshot: r.pool_snapshot,
            job: r.job,
            catalog_revision: r.catalog_revision,
            settings_revision: r.settings_revision,
            expires_at: self.valid_until,
            demands: self.reservation.demands.clone(),
            topology: Some(self.binding.plan_digest),
        };
        p.digest().map_err(|_| Error::Invalid)?;
        Ok(p)
    }
    pub(crate) fn revalidate(
        &self,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<&ReservationPlan, Error> {
        if now < self.prepared_at || now >= self.valid_until {
            return Err(Error::WrongState);
        }
        if !authority.verify(
            self.binding,
            &self.devices,
            &self.pools,
            &self.topology,
            &self.reservation,
        ) {
            return Err(Error::Unconfirmed);
        }
        Ok(&self.reservation)
    }
    pub fn into_reservation(
        self,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<ReservationPlan, Error> {
        self.revalidate(now, authority)?;
        Ok(self.reservation)
    }
}

fn add(demands: &mut BTreeMap<u64, Demand>, d: Demand) -> Result<(), Error> {
    let v = demands.entry(d.pool).or_insert(Demand {
        pool: d.pool,
        weights: 0,
        kv: 0,
        scratch: 0,
        other: 0,
    });
    v.weights = v.weights.checked_add(d.weights).ok_or(Error::Overflow)?;
    v.kv = v.kv.checked_add(d.kv).ok_or(Error::Overflow)?;
    v.scratch = v.scratch.checked_add(d.scratch).ok_or(Error::Overflow)?;
    v.other = v.other.checked_add(d.other).ok_or(Error::Overflow)?;
    v.weights
        .checked_add(v.kv)
        .and_then(|n| n.checked_add(v.scratch))
        .and_then(|n| n.checked_add(v.other))
        .ok_or(Error::Overflow)?;
    Ok(())
}

pub struct Inventory<'a> {
    pub devices: &'a [Device],
    pub pools: &'a [Pool],
}

pub fn prepare(
    binding: Binding,
    inventory: Inventory<'_>,
    topology: Topology,
    review: ReservationReview,
    now: u64,
    max_age: u64,
    authority: &mut impl Authority,
) -> Result<Placement, Error> {
    let Inventory { devices, pools } = inventory;
    let key = binding.key;
    if ![
        key.scope,
        key.model,
        key.architecture,
        key.quantization,
        key.runtime,
        key.driver,
        key.placement,
        key.route,
        key.variant,
        binding.snapshot,
        binding.plan_digest,
        binding.review,
        binding.upstream,
        binding.quality,
        review.attempt,
        review.scheduler_receipt,
    ]
    .into_iter()
    .all(present)
        || devices.len() < 2
        || devices.len() > MAX_DEVICES
        || pools.is_empty()
        || pools.len() > MAX_POOLS
        || review.job == 0
        || review.catalog_revision == 0
        || review.settings_revision == 0
        || max_age == 0
    {
        return Err(Error::Invalid);
    }
    if !binding.opt_in {
        return Err(Error::Unsupported);
    }
    if review.key != key
        || review.pool_snapshot != binding.snapshot
        || review.plan != binding.plan_digest
        || review.expires_at > binding.expires_at
    {
        return Err(Error::Drift);
    }
    if binding.upstream == binding.quality
        || binding.review == binding.upstream
        || binding.review == binding.quality
    {
        return Err(Error::MissingEvidence);
    }
    let fresh_until = binding
        .observed_at
        .checked_add(max_age)
        .ok_or(Error::Overflow)?;
    let mut valid_until = fresh_until.min(binding.expires_at).min(review.expires_at);
    if binding.observed_at > now || now >= valid_until {
        return Err(Error::WrongState);
    }

    let mut pool_map = BTreeMap::new();
    let mut host_nodes = BTreeSet::new();
    for p in pools {
        if p.id == 0
            || p.node == 0
            || p.budget == 0
            || p.os_reserve
                .checked_add(p.margin)
                .is_none_or(|v| v > p.budget)
        {
            return Err(Error::Invalid);
        }
        if pool_map.insert(p.id, p).is_some()
            || (p.kind == PoolKind::HostRam && !host_nodes.insert(p.node))
        {
            return Err(Error::Duplicate);
        }
    }
    let mut device_map = BTreeMap::new();
    for d in devices {
        if ![d.id, d.driver, d.effective_support]
            .into_iter()
            .all(present)
            || d.node == 0
        {
            return Err(Error::Invalid);
        }
        let p = pool_map.get(&d.pool).ok_or(Error::Drift)?;
        if p.node != d.node {
            return Err(Error::Drift);
        }
        if matches!(
            d.kind,
            DeviceKind::Cpu | DeviceKind::IntegratedGpu | DeviceKind::Npu
        ) && p.kind != PoolKind::HostRam
        {
            return Err(Error::TargetTopology);
        }
        if device_map.insert(d.id, d).is_some() {
            return Err(Error::Duplicate);
        }
    }
    let mut demands = BTreeMap::new();
    let mut used = BTreeSet::new();
    let mut manifests = BTreeSet::new();

    match &topology {
        Topology::Hybrid {
            total_layers,
            segments,
        } => {
            if key.kind != Kind::HybridPlacement
                || *total_layers == 0
                || !(2..=MAX_SEGMENTS).contains(&segments.len())
            {
                return Err(Error::Invalid);
            }
            let mut end = 0;
            let mut kinds = BTreeSet::new();
            for s in segments {
                let d = device_map.get(&s.device).ok_or(Error::Drift)?;
                if s.first_layer != end
                    || s.end_layer <= end
                    || s.end_layer > *total_layers
                    || !present(s.tensor_manifest)
                    || !present(s.support)
                {
                    return Err(Error::Drift);
                }
                if !manifests.insert(s.tensor_manifest) {
                    return Err(Error::Duplicate);
                }
                used.insert(d.id);
                kinds.insert(d.kind);
                add(&mut demands, s.memory.demand(d.pool)?)?;
                end = s.end_layer;
            }
            if end != *total_layers || kinds.len() < 2 {
                return Err(Error::TargetTopology);
            }
        }
        Topology::Tensor {
            collective,
            shards,
            links,
            policy,
        } => {
            if key.kind != Kind::Tensor
                || !present(*collective)
                || shards.len() != devices.len()
                || policy.min_measured_bps == 0
                || policy.max_p95_micros == 0
            {
                return Err(Error::Invalid);
            }
            // Conservative initial upstream implementation: full mesh of
            // authenticated pair observations, one rank per physical device.
            let expected = shards.len() * (shards.len() - 1) / 2;
            if links.len() != expected {
                return Err(Error::TargetTopology);
            }
            for (i, s) in shards.iter().enumerate() {
                let d = device_map.get(&s.device).ok_or(Error::Drift)?;
                if usize::from(s.rank) != i || !present(s.tensor_manifest) || !present(s.support) {
                    return Err(Error::Drift);
                }
                if !used.insert(d.id) || !manifests.insert(s.tensor_manifest) {
                    return Err(Error::Duplicate);
                }
                add(&mut demands, s.memory.demand(d.pool)?)?;
            }
            let mut pairs = BTreeSet::new();
            let mut evidence = BTreeSet::new();
            for l in links {
                let a = device_map.get(&l.a).ok_or(Error::Drift)?;
                let b = device_map.get(&l.b).ok_or(Error::Drift)?;
                if a.id == b.id
                    || !present(l.evidence)
                    || l.evidence == *collective
                    || !evidence.insert(l.evidence)
                {
                    return Err(Error::Invalid);
                }
                if !pairs.insert((l.a.min(l.b), l.a.max(l.b))) {
                    return Err(Error::Duplicate);
                }
                // Do not admit remote tensor collectives over 1GbE (or slower).
                // Same-node interconnect still requires real measured evidence.
                if (a.node != b.node && l.negotiated_bps <= 1_000_000_000)
                    || l.measured_bps < policy.min_measured_bps
                    || l.measured_bps > l.negotiated_bps
                    || l.p95_micros == 0
                    || l.p95_micros > policy.max_p95_micros
                {
                    return Err(Error::TargetTopology);
                }
                let until = l.observed_at.checked_add(max_age).ok_or(Error::Overflow)?;
                if l.observed_at > now || now >= until {
                    return Err(Error::WrongState);
                }
                valid_until = valid_until.min(until);
            }
        }
    }
    if used.len() != devices.len() {
        return Err(Error::Drift);
    }
    // Require entire reservation lifetime to stay inside the reviewed evidence
    // window, not merely the time at which this plan was constructed.
    if review.expires_at > valid_until {
        return Err(Error::WrongState);
    }
    for (id, d) in &demands {
        let p = pool_map.get(id).ok_or(Error::Drift)?;
        let bytes = d
            .weights
            .checked_add(d.kv)
            .and_then(|v| v.checked_add(d.scratch))
            .and_then(|v| v.checked_add(d.other))
            .ok_or(Error::Overflow)?;
        if bytes > p.budget - p.os_reserve - p.margin {
            return Err(Error::Budget);
        }
    }
    let reservation = ReservationPlan {
        review,
        demands: demands.into_values().collect(),
    };
    if !authority.verify(binding, devices, pools, &topology, &reservation) {
        return Err(Error::Unconfirmed);
    }
    Ok(Placement {
        binding,
        devices: devices.to_vec(),
        pools: pools.to_vec(),
        topology,
        reservation,
        prepared_at: now,
        valid_until,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::planning;

    fn d(n: u8) -> Digest {
        [n; 32]
    }
    fn fixture(kind: Kind) -> (Binding, ReservationReview, Vec<Device>, Vec<Pool>) {
        let key = Key {
            scope: d(1),
            kind,
            model: d(2),
            architecture: d(3),
            quantization: d(4),
            runtime: d(5),
            driver: d(6),
            placement: d(7),
            route: d(8),
            variant: d(9),
        };
        let b = Binding {
            key,
            snapshot: d(10),
            plan_digest: d(11),
            review: d(12),
            upstream: d(13),
            quality: d(14),
            observed_at: 90,
            expires_at: 120,
            opt_in: true,
        };
        let r = ReservationReview {
            attempt: d(15),
            key,
            catalog_revision: 1,
            settings_revision: 1,
            pool_snapshot: b.snapshot,
            plan: b.plan_digest,
            scheduler_receipt: d(16),
            job: 1,
            expires_at: 115,
        };
        let devices = vec![
            Device {
                id: d(21),
                node: 1,
                kind: DeviceKind::Cpu,
                pool: 1,
                driver: d(22),
                effective_support: d(23),
            },
            Device {
                id: d(24),
                node: 1,
                kind: DeviceKind::IntegratedGpu,
                pool: 1,
                driver: d(25),
                effective_support: d(26),
            },
        ];
        let pools = vec![Pool {
            id: 1,
            node: 1,
            kind: PoolKind::HostRam,
            budget: 200,
            os_reserve: 10,
            margin: 10,
        }];
        (b, r, devices, pools)
    }
    fn mem() -> Memory {
        Memory {
            weights: 50,
            kv: 10,
            scratch: 5,
            other: 5,
        }
    }
    fn hybrid() -> Topology {
        Topology::Hybrid {
            total_layers: 4,
            segments: vec![
                Segment {
                    device: d(21),
                    first_layer: 0,
                    end_layer: 2,
                    tensor_manifest: d(31),
                    memory: mem(),
                    support: d(32),
                },
                Segment {
                    device: d(24),
                    first_layer: 2,
                    end_layer: 4,
                    tensor_manifest: d(33),
                    memory: mem(),
                    support: d(34),
                },
            ],
        }
    }
    fn tensor() -> Topology {
        Topology::Tensor {
            collective: d(40),
            shards: vec![
                Shard {
                    device: d(21),
                    rank: 0,
                    tensor_manifest: d(41),
                    memory: mem(),
                    support: d(42),
                },
                Shard {
                    device: d(24),
                    rank: 1,
                    tensor_manifest: d(43),
                    memory: mem(),
                    support: d(44),
                },
            ],
            links: vec![Link {
                a: d(21),
                b: d(24),
                evidence: d(45),
                observed_at: 90,
                negotiated_bps: 10_000_000_000,
                measured_bps: 5_000_000_000,
                p95_micros: 10,
            }],
            policy: LinkPolicy {
                min_measured_bps: 2_000_000_000,
                max_p95_micros: 20,
            },
        }
    }
    struct Auth(bool);
    impl Authority for Auth {
        fn verify(
            &mut self,
            _: Binding,
            _: &[Device],
            _: &[Pool],
            _: &Topology,
            _: &ReservationPlan,
        ) -> bool {
            self.0
        }
    }

    #[test]
    fn hybrid_aggregates_shared_ram_and_live_ledger_still_enforces_capacity() -> Result<(), Error> {
        let (b, r, d, p) = fixture(Kind::HybridPlacement);
        let plan = prepare(
            b,
            Inventory {
                devices: &d,
                pools: &p,
            },
            hybrid(),
            r,
            100,
            30,
            &mut Auth(true),
        )?;
        assert_eq!(
            plan.demands(),
            &[Demand {
                pool: 1,
                weights: 100,
                kv: 20,
                scratch: 10,
                other: 10
            }]
        );
        let reservation = plan.into_reservation(101, &mut Auth(true))?;
        let mut ledger = planning::Ledger::new(
            &p,
            planning::Limits {
                pools: 1,
                demands: 4,
                candidates: 4,
                jobs: 4,
            },
        )
        .map_err(|_| Error::Invalid)?;
        ledger
            .reserve(
                2,
                &[Demand {
                    pool: 1,
                    weights: 50,
                    kv: 0,
                    scratch: 0,
                    other: 0,
                }],
            )
            .map_err(|_| Error::Invalid)?;
        assert_eq!(
            ledger.reserve(r.job, &reservation.demands),
            Err(planning::Error::Insufficient)
        );
        Ok(())
    }
    #[test]
    fn rejects_gap_alias_and_over_budget() {
        let (b, r, d, mut p) = fixture(Kind::HybridPlacement);
        let mut t = hybrid();
        if let Topology::Hybrid { segments, .. } = &mut t {
            segments[1].first_layer = 3;
        }
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                t,
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::Drift)
        ));
        p[0].budget = 150;
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                hybrid(),
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::Budget)
        ));
        p.push(Pool { id: 2, ..p[0] });
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                hybrid(),
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::Duplicate)
        ));
    }
    #[test]
    fn tensor_accepts_exact_reviewed_collective_and_rejects_stale_links() -> Result<(), Error> {
        let (b, r, d, p) = fixture(Kind::Tensor);
        let plan = prepare(
            b,
            Inventory {
                devices: &d,
                pools: &p,
            },
            tensor(),
            r,
            100,
            30,
            &mut Auth(true),
        )?;
        assert_eq!(plan.demands().len(), 1);
        let mut t = tensor();
        if let Topology::Tensor { links, .. } = &mut t {
            links[0].observed_at = 80;
        }
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                t,
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::WrongState)
        ));
        Ok(())
    }
    #[test]
    fn remote_tensor_over_one_gigabit_is_rejected() {
        let (b, r, mut d, mut p) = fixture(Kind::Tensor);
        d[1].node = 2;
        d[1].pool = 2;
        p.push(Pool {
            id: 2,
            node: 2,
            ..p[0]
        });
        let mut t = tensor();
        if let Topology::Tensor { links, policy, .. } = &mut t {
            links[0].negotiated_bps = 1_000_000_000;
            links[0].measured_bps = 900_000_000;
            policy.min_measured_bps = 800_000_000;
        }
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                t,
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::TargetTopology)
        ));
    }
    #[test]
    fn rejects_duplicate_rank_and_missing_collective_link() {
        let (b, r, d, p) = fixture(Kind::Tensor);
        let mut t = tensor();
        if let Topology::Tensor { shards, .. } = &mut t {
            shards[1].rank = 0;
        }
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                t,
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::Drift)
        ));
        let mut t = tensor();
        if let Topology::Tensor { links, .. } = &mut t {
            links.clear();
        }
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                t,
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::TargetTopology)
        ));
    }
    #[test]
    fn revocation_expiry_and_different_plan_cannot_yield_reservation() -> Result<(), Error> {
        let (b, mut r, d, p) = fixture(Kind::HybridPlacement);
        let plan = prepare(
            b,
            Inventory {
                devices: &d,
                pools: &p,
            },
            hybrid(),
            r,
            100,
            30,
            &mut Auth(true),
        )?;
        assert!(matches!(
            plan.into_reservation(101, &mut Auth(false)),
            Err(Error::Unconfirmed)
        ));
        let plan = prepare(
            b,
            Inventory {
                devices: &d,
                pools: &p,
            },
            hybrid(),
            r,
            100,
            30,
            &mut Auth(true),
        )?;
        assert!(matches!(
            plan.into_reservation(115, &mut Auth(true)),
            Err(Error::WrongState)
        ));
        r.plan = [99; 32];
        assert!(matches!(
            prepare(
                b,
                Inventory {
                    devices: &d,
                    pools: &p
                },
                hybrid(),
                r,
                100,
                30,
                &mut Auth(true)
            ),
            Err(Error::Drift)
        ));
        Ok(())
    }
}
