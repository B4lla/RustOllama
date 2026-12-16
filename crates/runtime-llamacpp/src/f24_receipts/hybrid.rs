//! F20 observed ranges can establish a reviewed hybrid placement, but never
//! tensor collectives or an NPU backend not represented by this runtime.
use super::{Authority, Error, Observation, collect_single, present, rpc};
use ai_performance::{
    experiments::{
        Strategy,
        campaign::{Kind, Manifest, collector::Raw, runner::Phase},
        strategy_state::placement::{Device, DeviceKind, MAX_DEVICES, MAX_SEGMENTS, Segment},
    },
    transport::Digest,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mapping {
    pub device: Device,
    pub runtime_device: rpc::Device,
    pub backend: rpc::Backend,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    /// Digest persisted in the trial placement record, resolved by the host.
    pub topology: Digest,
    pub reservation: Digest,
    pub mappings: Vec<Mapping>,
    pub segments: Vec<Segment>,
}

pub trait HybridAuthority: Authority {
    /// Verify the actual durable trial record, review, topology digest,
    /// device mapping, physical pool, weights/KV, upstream receipt and
    /// effective device (including actual iGPU/dGPU distinction).
    fn verify_hybrid(
        &mut self,
        manifest: Manifest,
        receipt: &rpc::RunReceipt,
        observation: &Observation,
        review: &Review,
    ) -> bool;
}

fn supported(m: Mapping) -> bool {
    match (m.device.kind, m.backend) {
        (DeviceKind::Cpu, rpc::Backend::Cpu) => true,
        (DeviceKind::IntegratedGpu, rpc::Backend::Vulkan | rpc::Backend::Sycl) => true,
        (
            DeviceKind::DiscreteGpu,
            rpc::Backend::Cuda | rpc::Backend::Vulkan | rpc::Backend::Sycl,
        ) => true,
        _ => false,
    }
}

/// A baseline uses its own authenticated local configuration. For every
/// candidate, exact reviewed layer ranges and effective device IDs must
/// match the F20 receipt; no substitute CPU, reordering or partial coverage.
pub fn collect(
    manifest: Manifest,
    receipt: &rpc::RunReceipt,
    observation: Observation,
    review: Option<&Review>,
    limits: rpc::Limits,
    authority: &mut impl HybridAuthority,
) -> Result<Raw, Error> {
    if manifest.key.kind != Kind::HybridPlacement || manifest.custom_stage {
        return Err(Error::Unsupported);
    }
    let baseline = matches!(
        observation.step.phase,
        Phase::WarmupBaseline | Phase::Baseline(_)
    );
    if baseline {
        if review.is_some() {
            return Err(Error::Drift);
        }
    } else {
        let review = review.ok_or(Error::Unauthenticated)?;
        if !present(review.topology)
            || review.reservation != observation.reservation
            || !(2..=MAX_DEVICES).contains(&review.mappings.len())
            || !(2..=MAX_SEGMENTS).contains(&review.segments.len())
            || review.mappings.len() != receipt.placement.devices.len()
            || review.segments.len() != receipt.placement.ranges.len()
        {
            return Err(Error::Drift);
        }
        let mut map = BTreeMap::new();
        let mut numeric = BTreeSet::new();
        let mut kinds = BTreeSet::new();
        for m in &review.mappings {
            if !supported(*m) {
                return Err(Error::Unsupported);
            }
            if ![m.device.id, m.device.driver, m.device.effective_support]
                .into_iter()
                .all(present)
                || m.runtime_device == 0
                || m.device.node == 0
                || m.device.pool == 0
                || !numeric.insert(m.runtime_device)
                || map.insert(m.device.id, m).is_some()
            {
                return Err(Error::Drift);
            }
            let actual = receipt
                .placement
                .devices
                .iter()
                .find(|d| d.id == m.runtime_device)
                .ok_or(Error::Drift)?;
            if actual.node != m.device.node || actual.backend != m.backend {
                return Err(Error::Drift);
            }
            kinds.insert(m.device.kind);
        }
        if kinds.len() < 2 {
            return Err(Error::Drift);
        }
        let mut cursor = 0;
        for (expected, actual) in review.segments.iter().zip(&receipt.placement.ranges) {
            let mapping = map.get(&expected.device).ok_or(Error::Drift)?;
            if expected.first_layer != cursor
                || expected.end_layer <= cursor
                || expected.first_layer != actual.start
                || expected.end_layer != actual.end
                || mapping.runtime_device != actual.device
                || !present(expected.tensor_manifest)
                || !present(expected.support)
            {
                return Err(Error::Drift);
            }
            cursor = expected.end_layer;
        }
        if cursor != receipt.workload.layer_count {
            return Err(Error::Drift);
        }
        // Structural checks above are not proof of actual GPU placement.
        // Authenticate the full plan against the durable reservation.
        if !authority.verify_hybrid(manifest, receipt, &observation, review) {
            return Err(Error::Unauthenticated);
        }
    }
    collect_single(
        manifest,
        receipt,
        observation,
        limits,
        Strategy::HybridPlacement,
        authority,
    )
}

#[cfg(test)]
mod tests {
    use super::super::tests::{d, fixture, limits};
    use super::*;
    use ai_performance::experiments::strategy_state::placement::Memory;
    struct Auth(bool);
    impl Authority for Auth {
        fn verify(&mut self, _: Manifest, _: &rpc::RunReceipt, _: &Observation) -> bool {
            true
        }
    }
    impl HybridAuthority for Auth {
        fn verify_hybrid(
            &mut self,
            _: Manifest,
            _: &rpc::RunReceipt,
            _: &Observation,
            _: &Review,
        ) -> bool {
            self.0
        }
    }
    fn setup() -> (Manifest, rpc::RunReceipt, Observation, Review) {
        let (mut m, mut r, o) = fixture(false);
        m.key.kind = Kind::HybridPlacement;
        // Same physical node, CPU and CUDA. Local link counters are empty.
        r.placement.devices[1].node = 1;
        r.placement.devices[1].backend = rpc::Backend::Cuda;
        r.placement.links.clear();
        for b in &mut r.boundaries {
            b.counters.clear();
        }
        let mapping = |n: u8, kind, backend| Mapping {
            device: Device {
                id: d(n),
                node: 1,
                kind,
                pool: u64::from(n),
                driver: d(n + 2),
                effective_support: d(n + 4),
            },
            runtime_device: u64::from(n - 40),
            backend,
        };
        let mem = Memory {
            weights: 10,
            kv: 5,
            scratch: 2,
            other: 1,
        };
        let review = Review {
            topology: d(60),
            reservation: o.reservation,
            mappings: vec![
                mapping(41, DeviceKind::Cpu, rpc::Backend::Cpu),
                mapping(42, DeviceKind::DiscreteGpu, rpc::Backend::Cuda),
            ],
            segments: vec![
                Segment {
                    device: d(41),
                    first_layer: 0,
                    end_layer: 2,
                    tensor_manifest: d(61),
                    memory: mem,
                    support: d(62),
                },
                Segment {
                    device: d(42),
                    first_layer: 2,
                    end_layer: 4,
                    tensor_manifest: d(63),
                    memory: mem,
                    support: d(64),
                },
            ],
        };
        (m, r, o, review)
    }
    #[test]
    fn exact_cpu_cuda_hybrid_on_one_node() -> Result<(), Error> {
        let (m, r, o, p) = setup();
        let raw = collect(m, &r, o, Some(&p), limits(), &mut Auth(true))?;
        assert_eq!(raw.strategy, Some(Strategy::HybridPlacement));
        assert_eq!(raw.committed_tokens, 5);
        assert_eq!(raw.decode_wire_bytes, 0);
        Ok(())
    }
    #[test]
    fn rejects_fallback_npu_and_range_drift() {
        let (m, mut r, o, mut p) = setup();
        r.placement.devices[1].backend = rpc::Backend::Cpu;
        assert_eq!(
            collect(m, &r, o.clone(), Some(&p), limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
        r.placement.devices[1].backend = rpc::Backend::Cuda;
        p.mappings[1].device.kind = DeviceKind::Npu;
        assert_eq!(
            collect(m, &r, o.clone(), Some(&p), limits(), &mut Auth(true)),
            Err(Error::Unsupported)
        );
        p.mappings[1].device.kind = DeviceKind::DiscreteGpu;
        p.segments[0].end_layer = 3;
        assert_eq!(
            collect(m, &r, o, Some(&p), limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
    }
    #[test]
    fn refuses_unbound_or_revoked_topology() {
        let (m, r, o, mut p) = setup();
        assert_eq!(
            collect(m, &r, o.clone(), None, limits(), &mut Auth(true)),
            Err(Error::Unauthenticated)
        );
        assert_eq!(
            collect(m, &r, o.clone(), Some(&p), limits(), &mut Auth(false)),
            Err(Error::Unauthenticated)
        );
        p.reservation = d(99);
        assert_eq!(
            collect(m, &r, o, Some(&p), limits(), &mut Auth(true)),
            Err(Error::Drift)
        );
    }
    #[test]
    fn baseline_remains_independent() -> Result<(), Error> {
        let (mut m, r, o) = fixture(true);
        m.key.kind = Kind::HybridPlacement;
        let raw = collect(m, &r, o, None, limits(), &mut Auth(false))?;
        assert_eq!(raw.strategy, None);
        Ok(())
    }
}
