//! F20/F21 bounded candidate enumeration. Predictions are not measured placement,
//! runtime flags, reservation or authority. No RPC, I/O or automatic selection.
use crate::distributed::{Backend, Device, Digest, LayerRange, Node, Workload};
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_LAYERS: usize = 1024;
pub const MAX_DEVICES: usize = 8;
pub const MAX_EVALUATIONS: u64 = 1_000_000;
pub const MAX_RESULTS: usize = 64;
pub type Pool = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Limit,
    Duplicate,
    Revision,
    Stale,
    MissingRoute,
    Overflow,
    Incompatible,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct Budget {
    pub pool: Pool,
    pub node: Node,
    /// Exact host-approved incremental budget after OS reserve and other jobs.
    pub available_bytes: u64,
    pub evidence: Digest,
    pub observed_at: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct LayerCost {
    pub weights: u64,
    pub kv: u64,
    /// Conservative incremental scratch bound, summed, not assumed reusable.
    pub scratch: u64,
    /// Predicted time per layer for this complete exact workload.
    pub predicted_prefill_us: u64,
    pub predicted_decode_us: u64,
}
impl LayerCost {
    fn bytes(self) -> Result<u64, Error> {
        self.weights
            .checked_add(self.kv)
            .and_then(|v| v.checked_add(self.scratch))
            .ok_or(Error::Overflow)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct DeviceCost {
    pub id: Device,
    pub node: Node,
    pub backend: Backend,
    pub pool: Pool,
    pub workload: Workload,
    pub build_evidence: Digest,
    pub calibration: Digest,
    pub observed_at: u64,
    /// Non-layer allocations on this device when used (driver, buffers, etc.).
    pub fixed_bytes: u64,
    pub layers: Vec<LayerCost>,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct RouteCost {
    pub remote: Node,
    pub evidence: Digest,
    pub observed_at: u64,
    /// Conservative coordinator-observed directional rates; not nominal NIC rate.
    pub send_bytes_per_second: u64,
    pub receive_bytes_per_second: u64,
    pub round_trip_us: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct TrafficEstimate {
    pub send_bytes: u64,
    pub receive_bytes: u64,
    pub round_trips: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct RemoteOverhead {
    pub remote: Node,
    /// Host calibration for this exact remote segment, not a pure pipeline assumption.
    pub start: u32,
    pub end: u32,
    pub device: Device,
    pub prefill: TrafficEstimate,
    pub decode: TrafficEstimate,
    pub evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct Policy {
    pub coordinator: Node,
    pub now: u64,
    pub max_age: u64,
    pub max_devices: usize,
    pub max_nodes: usize,
    pub evaluation_budget: u64,
    pub top_k: usize,
}
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(feature = "rpc-journal", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "rpc-journal", serde(deny_unknown_fields))]
pub struct Candidate {
    pub ranges: Vec<LayerRange>,
    pub pools: Vec<(Pool, u64)>,
    pub nodes: usize,
    pub predicted_prefill_us: u128,
    pub predicted_decode_us: u128,
    pub predicted_total_us: u128,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub candidates: Vec<Candidate>,
    pub examined: u64,
    pub excluded_memory: u64,
    pub excluded_calibration: u64,
    /// False means budget exhausted; candidates are not a complete search.
    pub complete: bool,
}
fn valid(d: Digest) -> bool {
    d != [0; 32]
}
fn fresh(at: u64, p: Policy) -> bool {
    at != 0 && p.max_age != 0 && p.now.checked_sub(at).is_some_and(|x| x <= p.max_age)
}
fn traffic_time(r: RouteCost, t: TrafficEstimate) -> Result<u128, Error> {
    if r.send_bytes_per_second == 0 || r.receive_bytes_per_second == 0 || r.round_trip_us == 0 {
        return Err(Error::Invalid);
    }
    let a = (u128::from(t.send_bytes) * 1_000_000).div_ceil(u128::from(r.send_bytes_per_second));
    let b =
        (u128::from(t.receive_bytes) * 1_000_000).div_ceil(u128::from(r.receive_bytes_per_second));
    let c = u128::from(t.round_trips) * u128::from(r.round_trip_us);
    a.checked_add(b)
        .and_then(|v| v.checked_add(c))
        .ok_or(Error::Overflow)
}
#[derive(Debug)]
struct Prefix {
    bytes: Vec<u128>,
    prefill: Vec<u128>,
    decode: Vec<u128>,
}
fn prefix(d: &DeviceCost) -> Result<Prefix, Error> {
    let mut p = Prefix {
        bytes: vec![0],
        prefill: vec![0],
        decode: vec![0],
    };
    let (mut b, mut f, mut g) = (0u128, 0u128, 0u128);
    for l in &d.layers {
        let n = l.bytes()?;
        if l.weights == 0 || l.predicted_prefill_us == 0 || l.predicted_decode_us == 0 {
            return Err(Error::Invalid);
        }
        b += u128::from(n);
        f += u128::from(l.predicted_prefill_us);
        g += u128::from(l.predicted_decode_us);
        p.bytes.push(b);
        p.prefill.push(f);
        p.decode.push(g);
    }
    Ok(p)
}
type SegmentKey = (Device, u32, u32);
struct Search<'a> {
    devices: &'a [DeviceCost],
    prefix: Vec<Prefix>,
    pools: BTreeMap<Pool, Budget>,
    routes: BTreeMap<Node, RouteCost>,
    remote: BTreeMap<SegmentKey, RemoteOverhead>,
    policy: Policy,
    layers: u32,
    result: SearchResult,
}
impl Search<'_> {
    fn evaluate(&mut self, segments: &[(usize, u32, u32)]) -> Result<(), Error> {
        if self.result.examined >= self.policy.evaluation_budget {
            self.result.complete = false;
            return Ok(());
        }
        self.result.examined += 1;
        let mut nodes = BTreeSet::new();
        let mut used = BTreeSet::new();
        let mut allocations = BTreeMap::<Pool, u128>::new();
        let (mut prefill, mut decode) = (0u128, 0u128);
        let mut ranges = Vec::with_capacity(segments.len());
        for &(i, start, end) in segments {
            let d = &self.devices[i];
            let p = &self.prefix[i];
            if !used.insert(i) || (d.node != self.policy.coordinator && nodes.contains(&d.node)) {
                return Ok(());
            }
            nodes.insert(d.node);
            let (a, b) = (start as usize, end as usize);
            let bytes = p.bytes[b] - p.bytes[a] + u128::from(d.fixed_bytes);
            let sum = allocations.entry(d.pool).or_default();
            *sum += bytes;
            prefill += p.prefill[b] - p.prefill[a];
            decode += p.decode[b] - p.decode[a];
            if d.node != self.policy.coordinator {
                let Some(t) = self.remote.get(&(d.id, start, end)) else {
                    self.result.excluded_calibration += 1;
                    return Ok(());
                };
                let r = *self.routes.get(&d.node).ok_or(Error::MissingRoute)?;
                prefill = prefill
                    .checked_add(traffic_time(r, t.prefill)?)
                    .ok_or(Error::Overflow)?;
                decode = decode
                    .checked_add(traffic_time(r, t.decode)?)
                    .ok_or(Error::Overflow)?;
            }
            ranges.push(LayerRange {
                start,
                end,
                device: d.id,
            });
        }
        if !nodes.contains(&self.policy.coordinator) || nodes.len() > self.policy.max_nodes {
            return Ok(());
        }
        let mut pools = Vec::new();
        for (pool, bytes) in allocations {
            if bytes > u128::from(self.pools.get(&pool).ok_or(Error::Invalid)?.available_bytes) {
                self.result.excluded_memory += 1;
                return Ok(());
            }
            pools.push((pool, u64::try_from(bytes).map_err(|_| Error::Overflow)?));
        }
        let total = prefill.checked_add(decode).ok_or(Error::Overflow)?;
        let c = Candidate {
            ranges,
            pools,
            nodes: nodes.len(),
            predicted_prefill_us: prefill,
            predicted_decode_us: decode,
            predicted_total_us: total,
        };
        self.result.candidates.push(c);
        self.result.candidates.sort_by(|a, b| {
            (a.predicted_total_us, a.nodes, a.ranges.len())
                .cmp(&(b.predicted_total_us, b.nodes, b.ranges.len()))
                .then_with(|| {
                    a.ranges
                        .iter()
                        .map(|r| (r.device, r.start, r.end))
                        .cmp(b.ranges.iter().map(|r| (r.device, r.start, r.end)))
                })
        });
        self.result.candidates.truncate(self.policy.top_k);
        Ok(())
    }
    /// At most three contiguous segments. Iterate deterministic input order.
    /// Count all complete partitions, even those later excluded.
    fn walk(&mut self, start: u32, path: &mut Vec<(usize, u32, u32)>) -> Result<(), Error> {
        if !self.result.complete {
            return Ok(());
        }
        for i in 0..self.devices.len() {
            if path.iter().any(|&(j, _, _)| i == j) {
                continue;
            }
            for end in start + 1..=self.layers {
                if end != self.layers && path.len() + 1 == self.policy.max_devices {
                    continue;
                }
                path.push((i, start, end));
                if end == self.layers {
                    self.evaluate(path)?;
                } else {
                    self.walk(end, path)?;
                }
                path.pop();
                if !self.result.complete {
                    return Ok(());
                }
            }
        }
        Ok(())
    }
}
/// Enumerate plausible contiguous placements with exact workload calibration.
/// One segment per device and at most one segment per remote node; the coordinator
/// must participate. All devices sharing a physical memory pool consume it once.
/// The estimate is additive and conservatively counts coordinator-mediated traffic;
/// it is not measured throughput and must not enter the measured ranker as evidence.
pub fn search(
    workload: Workload,
    devices: &[DeviceCost],
    budgets: &[Budget],
    routes: &[RouteCost],
    remote: &[RemoteOverhead],
    p: Policy,
) -> Result<SearchResult, Error> {
    let mut search = prepare(workload, devices, budgets, routes, remote, p)?;
    search.walk(0, &mut Vec::new())?;
    Ok(search.result)
}

fn prepare<'a>(
    workload: Workload,
    devices: &'a [DeviceCost],
    budgets: &[Budget],
    routes: &[RouteCost],
    remote: &[RemoteOverhead],
    p: Policy,
) -> Result<Search<'a>, Error> {
    let n = workload.layer_count as usize;
    if n == 0
        || n > MAX_LAYERS
        || devices.is_empty()
        || devices.len() > MAX_DEVICES
        || budgets.is_empty()
        || budgets.len() > MAX_DEVICES
        || routes.len() > MAX_DEVICES
        || remote.len() > MAX_EVALUATIONS as usize
        || !(1..=3).contains(&p.max_devices)
        || !(1..=3).contains(&p.max_nodes)
        || p.evaluation_budget == 0
        || p.evaluation_budget > MAX_EVALUATIONS
        || p.top_k == 0
        || p.top_k > MAX_RESULTS
    {
        return Err(Error::Limit);
    }
    if p.coordinator == 0
        || ![
            workload.model,
            workload.runtime_revision,
            workload.protocol_revision,
            workload.configuration,
        ]
        .into_iter()
        .all(valid)
    {
        return Err(Error::Invalid);
    }
    let mut pools = BTreeMap::new();
    for b in budgets {
        if b.pool == 0 || b.node == 0 || !valid(b.evidence) {
            return Err(Error::Invalid);
        }
        if !fresh(b.observed_at, p) {
            return Err(Error::Stale);
        }
        if pools.insert(b.pool, *b).is_some() {
            return Err(Error::Duplicate);
        }
    }
    let mut route_map = BTreeMap::new();
    for r in routes {
        if r.remote == 0
            || r.remote == p.coordinator
            || !valid(r.evidence)
            || r.send_bytes_per_second == 0
            || r.receive_bytes_per_second == 0
            || r.round_trip_us == 0
        {
            return Err(Error::Invalid);
        }
        if !fresh(r.observed_at, p) {
            return Err(Error::Stale);
        }
        if route_map.insert(r.remote, *r).is_some() {
            return Err(Error::Duplicate);
        }
    }
    let mut seen = BTreeSet::new();
    let mut prefixes = Vec::new();
    for d in devices {
        if d.id == 0
            || d.node == 0
            || !valid(d.build_evidence)
            || !valid(d.calibration)
            || d.layers.len() != n
            || d.fixed_bytes == 0
        {
            return Err(Error::Invalid);
        }
        if !seen.insert(d.id) {
            return Err(Error::Duplicate);
        }
        if d.workload != workload {
            return Err(Error::Revision);
        }
        if !fresh(d.observed_at, p) {
            return Err(Error::Stale);
        }
        if pools.get(&d.pool).is_none_or(|b| b.node != d.node) {
            return Err(Error::Incompatible);
        }
        if d.node != p.coordinator && !route_map.contains_key(&d.node) {
            return Err(Error::MissingRoute);
        }
        prefixes.push(prefix(d)?);
    }
    let mut remote_map = BTreeMap::new();
    for t in remote {
        let d = devices
            .iter()
            .find(|d| d.id == t.device)
            .ok_or(Error::Invalid)?;
        if t.remote != d.node
            || t.remote == p.coordinator
            || t.start >= t.end
            || t.end > workload.layer_count
            || !valid(t.evidence)
            || (t.prefill.round_trips == 0
                && t.prefill.send_bytes == 0
                && t.prefill.receive_bytes == 0)
            || (t.decode.round_trips == 0
                && t.decode.send_bytes == 0
                && t.decode.receive_bytes == 0)
        {
            return Err(Error::Invalid);
        }
        if remote_map.insert((t.device, t.start, t.end), *t).is_some() {
            return Err(Error::Duplicate);
        }
    }
    Ok(Search {
        devices,
        prefix: prefixes,
        pools,
        routes: route_map,
        remote: remote_map,
        policy: p,
        layers: workload.layer_count,
        result: SearchResult {
            candidates: Vec::new(),
            examined: 0,
            excluded_memory: 0,
            excluded_calibration: 0,
            complete: true,
        },
    })
}

/// A proposed split is not effective placement. Verify exact ranges after the
/// runtime is measured, including backend/revisions through Placement::validate.
pub fn observed_matches(
    candidate: &Candidate,
    observed: &crate::distributed::Placement,
    workload: Workload,
    limits: crate::distributed::Limits,
) -> Result<bool, crate::distributed::Error> {
    let summary = observed.validate(workload, limits)?;
    Ok(summary.nodes == candidate.nodes
        && summary.contiguous_per_device
        && observed.ranges == candidate.ranges)
}

/// Selection is a proposal only. The caller must acquire real reservations
/// and revalidate observed placement before authorizing an inference attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionMode<'a> {
    Automatic,
    LocalOnly,
    Manual(&'a [LayerRange]),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectionError {
    Input(Error),
    InvalidSelection,
    IncompleteSearch,
    NoFeasiblePlacement,
}

impl From<Error> for SelectionError {
    fn from(error: Error) -> Self {
        Self::Input(error)
    }
}

/// Restrict planning to the explicitly selected devices. LocalOnly never
/// uses a remote device. Automatic never silently accepts a partial search.
/// Manual uses the same memory, revision and route evaluator as automatic.
#[allow(clippy::too_many_arguments)]
pub fn select(
    workload: Workload,
    devices: &[DeviceCost],
    budgets: &[Budget],
    routes: &[RouteCost],
    remote: &[RemoteOverhead],
    policy: Policy,
    allowed: &[Device],
    mode: SelectionMode<'_>,
) -> Result<Candidate, SelectionError> {
    if allowed.is_empty()
        || allowed.len() > MAX_DEVICES
        || devices.len() > MAX_DEVICES
        || budgets.len() > MAX_DEVICES
        || routes.len() > MAX_DEVICES
        || remote.len() > MAX_EVALUATIONS as usize
    {
        return Err(SelectionError::InvalidSelection);
    }
    let ids: BTreeSet<_> = allowed.iter().copied().collect();
    let inventory: BTreeSet<_> = devices.iter().map(|d| d.id).collect();
    if ids.len() != allowed.len()
        || inventory.len() != devices.len()
        || ids.contains(&0)
        || !ids.is_subset(&inventory)
    {
        return Err(SelectionError::InvalidSelection);
    }
    let selected: Vec<_> = devices
        .iter()
        .filter(|d| {
            ids.contains(&d.id)
                && (mode != SelectionMode::LocalOnly || d.node == policy.coordinator)
        })
        .collect();
    if selected.is_empty() {
        return Err(SelectionError::NoFeasiblePlacement);
    }
    if workload.layer_count == 0
        || workload.layer_count as usize > MAX_LAYERS
        || selected
            .iter()
            .any(|d| d.layers.len() != workload.layer_count as usize)
    {
        return Err(SelectionError::Input(Error::Invalid));
    }
    let selected: Vec<_> = selected.into_iter().cloned().collect();
    let pools: BTreeSet<_> = selected.iter().map(|d| d.pool).collect();
    let nodes: BTreeSet<_> = selected.iter().map(|d| d.node).collect();
    let selected_ids: BTreeSet<_> = selected.iter().map(|d| d.id).collect();
    let budgets: Vec<_> = budgets
        .iter()
        .filter(|b| pools.contains(&b.pool))
        .copied()
        .collect();
    let routes: Vec<_> = routes
        .iter()
        .filter(|r| nodes.contains(&r.remote))
        .copied()
        .collect();
    let remote: Vec<_> = remote
        .iter()
        .filter(|r| selected_ids.contains(&r.device))
        .copied()
        .collect();
    let mut planner = prepare(workload, &selected, &budgets, &routes, &remote, policy)?;
    if let SelectionMode::Manual(ranges) = mode {
        if ranges.is_empty() || ranges.len() > policy.max_devices {
            return Err(SelectionError::InvalidSelection);
        }
        let mut cursor = 0;
        let mut used = BTreeSet::new();
        let mut segments = Vec::with_capacity(ranges.len());
        for r in ranges {
            let index = selected
                .iter()
                .position(|d| d.id == r.device)
                .ok_or(SelectionError::InvalidSelection)?;
            if r.start != cursor
                || r.end <= r.start
                || r.end > workload.layer_count
                || !used.insert(r.device)
            {
                return Err(SelectionError::InvalidSelection);
            }
            cursor = r.end;
            segments.push((index, r.start, r.end));
        }
        if cursor != workload.layer_count {
            return Err(SelectionError::InvalidSelection);
        }
        planner.evaluate(&segments)?;
    } else {
        planner.walk(0, &mut Vec::new())?;
    }
    if !planner.result.complete {
        return Err(SelectionError::IncompleteSearch);
    }
    planner
        .result
        .candidates
        .into_iter()
        .next()
        .ok_or(SelectionError::NoFeasiblePlacement)
}
