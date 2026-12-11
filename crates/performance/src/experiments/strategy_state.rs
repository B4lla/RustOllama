//! F24 D199-D201: host-side state and evidence contracts for experimental strategies.
//! Does not manipulate tensors, execute models, move bytes or authorize work.
//! All digests and receipts must be authenticated and resolved by the host.
use crate::transport::Digest;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_PAGES: usize = 65_536;
pub const MAX_DRAFT_TOKENS: usize = 256;
pub const MAX_EXPERTS: usize = 65_536;

fn present(d: Digest) -> bool {
    d != [0; 32]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Drift,
    Unsupported,
    Budget,
    Busy,
    Unknown,
    WrongState,
    Duplicate,
    MissingEvidence,
    Unconfirmed,
    Overflow,
    Routing,
    TargetTopology,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Session {
    pub scope: Digest,
    pub session: Digest,
    pub model: Digest,
    pub runtime: Digest,
    pub placement: Digest,
    pub generation: u64,
}
impl Session {
    fn valid(self) -> bool {
        self.generation > 0
            && [
                self.scope,
                self.session,
                self.model,
                self.runtime,
                self.placement,
            ]
            .into_iter()
            .all(present)
    }
}

pub mod kv {
    use super::*;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Layout {
        pub session: Session,
        pub format: Digest,
        pub upstream_support: Digest,
        pub history: Digest,
        pub page_bytes: u64,
        pub max_pages: usize,
        pub max_bytes: u64,
        pub paging_opt_in: bool,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Page {
        pub index: u32,
        pub content: Digest,
        pub allocated_bytes: u64,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum State {
        Open,
        Draining,
        Unknown,
        Released,
    }
    #[derive(Debug)]
    pub struct Lease {
        layout: Layout,
        pages: BTreeMap<u32, Page>,
        used: u64,
        state: State,
    }
    impl Lease {
        pub fn new(layout: Layout) -> Result<Self, Error> {
            if !layout.session.valid()
                || !present(layout.format)
                || !present(layout.history)
                || layout.page_bytes == 0
                || !(1..=MAX_PAGES).contains(&layout.max_pages)
                || layout.max_bytes < layout.page_bytes
            {
                return Err(Error::Invalid);
            }
            if !layout.paging_opt_in || !present(layout.upstream_support) {
                return Err(Error::Unsupported);
            }
            Ok(Self {
                layout,
                pages: BTreeMap::new(),
                used: 0,
                state: State::Open,
            })
        }
        fn exact(&self, owner: Session, format: Digest) -> Result<(), Error> {
            if owner != self.layout.session || format != self.layout.format {
                return Err(Error::Drift);
            }
            Ok(())
        }
        pub fn state(&self) -> State {
            self.state
        }
        pub fn used_bytes(&self) -> u64 {
            self.used
        }
        pub fn page_count(&self) -> usize {
            self.pages.len()
        }
        /// Account a page whose allocation is confirmed by the upstream adapter.
        /// Physical reservations MUST precede that allocation, outside this ledger.
        pub fn record(&mut self, owner: Session, format: Digest, page: Page) -> Result<(), Error> {
            self.exact(owner, format)?;
            if self.state != State::Open {
                return Err(Error::WrongState);
            }
            if !present(page.content) || page.allocated_bytes < self.layout.page_bytes {
                return Err(Error::Invalid);
            }
            if self.pages.contains_key(&page.index) {
                return Err(Error::Duplicate);
            }
            let next = self
                .used
                .checked_add(page.allocated_bytes)
                .ok_or(Error::Overflow)?;
            if self.pages.len() == self.layout.max_pages || next > self.layout.max_bytes {
                return Err(Error::Budget);
            }
            self.pages.insert(page.index, page);
            self.used = next;
            Ok(())
        }
        /// Read only a page descriptor; no bytes leave this object.
        pub fn lookup(
            &self,
            owner: Session,
            format: Digest,
            index: u32,
        ) -> Result<Option<Page>, Error> {
            self.exact(owner, format)?;
            if self.state != State::Open {
                return Err(Error::WrongState);
            }
            Ok(self.pages.get(&index).copied())
        }
        /// Never account an eviction until the actual allocation is released.
        pub fn evict(
            &mut self,
            owner: Session,
            format: Digest,
            expected: Page,
            release_receipt: Digest,
        ) -> Result<(), Error> {
            self.exact(owner, format)?;
            if self.state != State::Open {
                return Err(Error::WrongState);
            }
            if self.pages.get(&expected.index) != Some(&expected) {
                return Err(Error::Drift);
            }
            if !present(release_receipt) {
                return Err(Error::Unconfirmed);
            }
            self.pages.remove(&expected.index);
            self.used -= expected.allocated_bytes;
            Ok(())
        }
        pub fn stop(&mut self) -> Result<(), Error> {
            if self.state != State::Open {
                return Err(Error::WrongState);
            }
            self.state = State::Draining;
            Ok(())
        }
        pub fn lost(&mut self) -> Result<(), Error> {
            if !matches!(self.state, State::Open | State::Draining) {
                return Err(Error::WrongState);
            }
            self.state = State::Unknown;
            Ok(())
        }
        /// Loss does not free capacity; exact, authenticated cleanup must arrive.
        pub fn confirm_release(
            &mut self,
            owner: Session,
            format: Digest,
            receipt: Digest,
        ) -> Result<(), Error> {
            self.exact(owner, format)?;
            if !matches!(self.state, State::Draining | State::Unknown) {
                return Err(Error::WrongState);
            }
            if !present(receipt) {
                return Err(Error::Unconfirmed);
            }
            self.pages.clear();
            self.used = 0;
            self.state = State::Released;
            Ok(())
        }
        /// Recovery is reconstruction from authorized history in a NEW generation;
        /// never a transfer of an old device's live KV.
        pub fn reconstruct(&self, next: Layout, authorized_history: Digest) -> Result<Self, Error> {
            if self.state != State::Released {
                return Err(Error::Busy);
            }
            let old = self.layout.session;
            let new = next.session;
            if old.scope != new.scope
                || old.session != new.session
                || old.model != new.model
                || new.generation <= old.generation
                || !present(authorized_history)
                || next.history != authorized_history
            {
                return Err(Error::Drift);
            }
            Self::new(next)
        }
    }
}

pub mod speculative {
    use super::*;
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Configuration {
        pub session: Session,
        pub draft_model: Digest,
        pub draft_runtime: Digest,
        pub draft_device: Digest,
        pub target_device: Digest,
        pub tokenizer: Digest,
        pub sampling: Digest,
        pub compatibility_receipt: Digest,
        pub max_proposal: usize,
        pub opt_in: bool,
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Proposal {
        pub session: Session,
        pub step: u64,
        pub history: Digest,
        pub evidence: Digest,
        pub tokens: Vec<u32>,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Verification {
        pub session: Session,
        pub step: u64,
        pub proposal: Digest,
        pub target_model: Digest,
        pub target_device: Digest,
        pub sampling: Digest,
        pub accepted_prefix: usize,
        /// A correction/bonus produced by the TARGET, not by the draft.
        pub target_token: Option<u32>,
        pub receipt: Digest,
        pub next_history: Digest,
        pub coordination_micros: u64,
    }
    #[derive(Debug, Clone, PartialEq, Eq)]
    pub struct Verified {
        pub tokens: Vec<u32>,
        pub step: u64,
        pub receipt: Digest,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Counters {
        pub proposed: u64,
        pub accepted: u64,
        pub committed: u64,
        pub coordination_micros: u64,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum State {
        Ready,
        WaitingForTarget,
        Stopped,
        Unknown,
    }
    #[derive(Debug)]
    pub struct Coordinator {
        config: Configuration,
        next: u64,
        history: Digest,
        pending: Option<Proposal>,
        counters: Counters,
        state: State,
    }
    impl Coordinator {
        pub fn new(config: Configuration, history: Digest) -> Result<Self, Error> {
            if !config.session.valid()
                || !present(history)
                || ![
                    config.draft_model,
                    config.draft_runtime,
                    config.draft_device,
                    config.target_device,
                    config.tokenizer,
                    config.sampling,
                ]
                .into_iter()
                .all(present)
                || !(1..=MAX_DRAFT_TOKENS).contains(&config.max_proposal)
            {
                return Err(Error::Invalid);
            }
            if !config.opt_in || !present(config.compatibility_receipt) {
                return Err(Error::Unsupported);
            }
            Ok(Self {
                config,
                next: 1,
                history,
                pending: None,
                counters: Counters {
                    proposed: 0,
                    accepted: 0,
                    committed: 0,
                    coordination_micros: 0,
                },
                state: State::Ready,
            })
        }
        pub fn state(&self) -> State {
            self.state
        }
        pub fn counters(&self) -> Counters {
            self.counters
        }
        pub fn propose(&mut self, proposal: Proposal) -> Result<(), Error> {
            if self.state != State::Ready {
                return Err(Error::Busy);
            }
            if proposal.session != self.config.session
                || proposal.step != self.next
                || proposal.history != self.history
            {
                return Err(Error::Drift);
            }
            if !present(proposal.evidence)
                || proposal.tokens.is_empty()
                || proposal.tokens.len() > self.config.max_proposal
            {
                return Err(Error::Invalid);
            }
            let n = self
                .counters
                .proposed
                .checked_add(proposal.tokens.len() as u64)
                .ok_or(Error::Overflow)?;
            self.pending = Some(proposal);
            self.counters.proposed = n;
            self.state = State::WaitingForTarget;
            Ok(())
        }
        /// Only a correlated, host-authenticated target receipt releases output.
        /// This code does not perform sampling or prove numerical equivalence.
        pub fn verify(&mut self, v: Verification) -> Result<Verified, Error> {
            if self.state != State::WaitingForTarget {
                return Err(Error::WrongState);
            }
            let p = self.pending.as_ref().ok_or(Error::Unknown)?;
            if v.session != self.config.session
                || v.step != p.step
                || v.proposal != p.evidence
                || v.target_model != self.config.session.model
                || v.target_device != self.config.target_device
                || v.sampling != self.config.sampling
            {
                return Err(Error::Drift);
            }
            if v.accepted_prefix > p.tokens.len()
                || !present(v.receipt)
                || v.receipt == p.evidence
                || !present(v.next_history)
                || v.next_history == self.history
                || v.coordination_micros == 0
                || (v.accepted_prefix < p.tokens.len() && v.target_token.is_none())
            {
                return Err(Error::Invalid);
            }
            let mut tokens = p.tokens[..v.accepted_prefix].to_vec();
            if let Some(t) = v.target_token {
                tokens.push(t);
            }
            let accepted = self
                .counters
                .accepted
                .checked_add(v.accepted_prefix as u64)
                .ok_or(Error::Overflow)?;
            let committed = self
                .counters
                .committed
                .checked_add(tokens.len() as u64)
                .ok_or(Error::Overflow)?;
            let coordination_micros = self
                .counters
                .coordination_micros
                .checked_add(v.coordination_micros)
                .ok_or(Error::Overflow)?;
            let next = self.next.checked_add(1).ok_or(Error::Overflow)?;
            self.counters.accepted = accepted;
            self.counters.committed = committed;
            self.counters.coordination_micros = coordination_micros;
            self.next = next;
            self.history = v.next_history;
            self.pending = None;
            self.state = State::Ready;
            Ok(Verified {
                tokens,
                step: v.step,
                receipt: v.receipt,
            })
        }
        /// Loss/cancel while waiting is uncertain: never replay or expose draft.
        pub fn stop(&mut self) -> Result<(), Error> {
            match self.state {
                State::Ready => self.state = State::Stopped,
                State::WaitingForTarget => self.state = State::Unknown,
                _ => return Err(Error::WrongState),
            }
            self.pending = None;
            Ok(())
        }
    }
}

pub mod moe {
    use super::*;
    #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
    pub struct ExpertId {
        pub layer: u32,
        pub expert: u32,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Residency {
        Resident,
        Cached,
        LocalOffload,
        RemoteOffload,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Expert {
        pub id: ExpertId,
        pub pool: Digest,
        pub weights: Digest,
        pub bytes: u64,
        pub residency: Residency,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Layer {
        pub id: u32,
        pub experts: u32,
        pub top_k: u32,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Pool {
        pub id: Digest,
        pub weight_budget: u64,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Configuration {
        pub session: Session,
        pub architecture: Digest,
        pub router: Digest,
        pub upstream_support: Digest,
        pub actual_placement: Digest,
        pub target_1gbe: bool,
        pub opt_in: bool,
    }
    #[derive(Debug)]
    pub struct Plan {
        config: Configuration,
        layers: BTreeMap<u32, Layer>,
        experts: BTreeMap<ExpertId, Expert>,
        weight_bytes: BTreeMap<Digest, u64>,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Observation {
        pub id: ExpertId,
        pub pool: Digest,
        pub activations: u64,
        /// On-wire weights, not local cache reads.
        pub wire_weight_bytes: u64,
        pub wire_activation_bytes: u64,
        pub per_token_remote_weights: bool,
    }
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Report {
        pub routed_tokens: u64,
        pub activations: u64,
        pub wire_weight_bytes: u64,
        pub wire_activation_bytes: u64,
    }
    impl Plan {
        /// Full coverage, one assignment per expert (no replication assumption).
        /// Weight budgets are inventory bounds, not physical allocation.
        pub fn new(
            config: Configuration,
            layers: &[Layer],
            pools: &[Pool],
            experts: &[Expert],
        ) -> Result<Self, Error> {
            if !config.session.valid()
                || !present(config.architecture)
                || !present(config.router)
                || !present(config.actual_placement)
                || layers.is_empty()
                || pools.is_empty()
                || experts.is_empty()
                || experts.len() > MAX_EXPERTS
                || layers.len() > MAX_EXPERTS
                || pools.len() > MAX_EXPERTS
            {
                return Err(Error::Invalid);
            }
            if !config.opt_in || !present(config.upstream_support) {
                return Err(Error::Unsupported);
            }
            let mut layer_map = BTreeMap::new();
            let mut expected = 0usize;
            for l in layers {
                if l.experts == 0 || l.top_k == 0 || l.top_k > l.experts {
                    return Err(Error::Invalid);
                }
                if layer_map.insert(l.id, *l).is_some() {
                    return Err(Error::Duplicate);
                }
                expected = expected
                    .checked_add(l.experts as usize)
                    .ok_or(Error::Overflow)?;
                if expected > MAX_EXPERTS {
                    return Err(Error::Budget);
                }
            }
            if experts.len() != expected {
                return Err(Error::Routing);
            }
            let mut caps = BTreeMap::new();
            let mut used = BTreeMap::<Digest, u64>::new();
            for p in pools {
                if !present(p.id) || p.weight_budget == 0 {
                    return Err(Error::Invalid);
                }
                if caps.insert(p.id, p.weight_budget).is_some() {
                    return Err(Error::Duplicate);
                }
            }
            let mut assignments = BTreeMap::new();
            for e in experts {
                let l = layer_map.get(&e.id.layer).ok_or(Error::Routing)?;
                if e.id.expert >= l.experts || !present(e.weights) || e.bytes == 0 {
                    return Err(Error::Invalid);
                }
                let cap = caps.get(&e.pool).ok_or(Error::Drift)?;
                let sum = used.entry(e.pool).or_default();
                *sum = sum.checked_add(e.bytes).ok_or(Error::Overflow)?;
                if *sum > *cap {
                    return Err(Error::Budget);
                }
                if assignments.insert(e.id, *e).is_some() {
                    return Err(Error::Duplicate);
                }
            }
            Ok(Self {
                config,
                layers: layer_map,
                experts: assignments,
                weight_bytes: used,
            })
        }
        pub(super) fn cache_expert(&self, id: ExpertId) -> Option<Expert> {
            self.experts.get(&id).copied()
        }
        pub(super) fn cache_session(&self) -> Session {
            self.config.session
        }
        pub(super) fn target_1gbe(&self) -> bool {
            self.config.target_1gbe
        }
        pub(super) fn routing_layers(&self) -> Vec<Layer> {
            self.layers.values().copied().collect()
        }
        pub fn weight_bytes(&self, pool: Digest) -> Option<u64> {
            self.weight_bytes.get(&pool).copied()
        }
        /// Explicit zero observations are required for non-activated experts;
        /// aggregate counts cannot prove token-level routing, so the exact
        /// authenticated router/corpus receipt remains a required host gate.
        pub fn observe(
            &self,
            session: Session,
            router: Digest,
            placement: Digest,
            routing_receipt: Digest,
            routed_tokens: u64,
            observations: &[Observation],
        ) -> Result<Report, Error> {
            if session != self.config.session
                || router != self.config.router
                || placement != self.config.actual_placement
            {
                return Err(Error::Drift);
            }
            if !present(routing_receipt) || routed_tokens == 0 {
                return Err(Error::MissingEvidence);
            }
            if observations.len() != self.experts.len() {
                return Err(Error::Routing);
            }
            let mut seen = BTreeSet::new();
            let mut layer_counts = BTreeMap::<u32, u64>::new();
            let (mut activations, mut weights, mut activation_bytes) = (0u64, 0u64, 0u64);
            for o in observations {
                if !seen.insert(o.id) {
                    return Err(Error::Duplicate);
                }
                let e = self.experts.get(&o.id).ok_or(Error::Routing)?;
                if o.pool != e.pool {
                    return Err(Error::Drift);
                }
                if o.activations > routed_tokens {
                    return Err(Error::Routing);
                }
                if o.per_token_remote_weights && o.wire_weight_bytes == 0 {
                    return Err(Error::Invalid);
                }
                if self.config.target_1gbe && o.per_token_remote_weights {
                    return Err(Error::TargetTopology);
                }
                let sum = layer_counts.entry(o.id.layer).or_default();
                *sum = sum.checked_add(o.activations).ok_or(Error::Overflow)?;
                activations = activations
                    .checked_add(o.activations)
                    .ok_or(Error::Overflow)?;
                weights = weights
                    .checked_add(o.wire_weight_bytes)
                    .ok_or(Error::Overflow)?;
                activation_bytes = activation_bytes
                    .checked_add(o.wire_activation_bytes)
                    .ok_or(Error::Overflow)?;
            }
            for l in self.layers.values() {
                let expected = routed_tokens
                    .checked_mul(u64::from(l.top_k))
                    .ok_or(Error::Overflow)?;
                if layer_counts.get(&l.id).copied() != Some(expected) {
                    return Err(Error::Routing);
                }
            }
            Ok(Report {
                routed_tokens,
                activations,
                wire_weight_bytes: weights,
                wire_activation_bytes: activation_bytes,
            })
        }
    }
}

/// Bounded dense-stage scheduler for D198, gated by F23a failure evidence.
pub mod pipeline;

/// D198 independent-job replica coordination over the shared F21 ledger.
pub mod data_parallel;
/// D200 exact reviewed draft selection and effective-device evidence.
pub mod draft_selection;
/// D199 pre-allocation and reconstruction coordinator.
pub mod kv_execution;
/// D201 bounded expert prefetch and release receipts.
pub mod moe_cache;
/// D201 token-level routing comparison.
pub mod moe_routing;
/// D198 hybrid and tensor placement admission plans.
pub mod placement;
/// D198/D199 explicit bounded prefill/decode handoff.
pub mod prefill_decode;
/// D200 target-verified draft/target cycle.
pub mod spec_execution;
