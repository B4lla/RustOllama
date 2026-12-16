//! D198 dense-stage experimental scheduler. Schedules real work descriptions,
//! not tensors: the upstream executor owns weight/KV allocations, binary
//! activations and actual dispatch. Never substitutes for F23 RPC.
use super::{Error, Session, present};
use crate::transport::Digest;
use std::collections::{BTreeMap, BTreeSet};

pub const MAX_STAGES: usize = 64;
pub const MAX_BATCHES: usize = 128;
pub const MAX_ROUNDS: u32 = 8192;
/// Bound retained receipt identities for the whole reservation, independent
/// of the maximum theoretical number of batches x rounds x stages.
pub const MAX_RECEIPTS: usize = 262_144;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stage {
    pub node: Digest,
    pub first_layer: u32,
    pub end_layer: u32,
    pub weights: Digest,
    pub resident_weights_receipt: Digest,
    pub resident_kv_receipt: Digest,
    /// Maximum bytes of the actual binary activation or final logits.
    pub max_output_bytes: u64,
    /// Outgoing bounded buffer (also bounds retained final logits).
    pub output_slots: u16,
    pub output_budget_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub scope: Digest,
    pub model: Digest,
    pub runtime: Digest,
    pub placement: Digest,
    pub dense_architecture: Digest,
    pub upstream_stage_support: Digest,
    pub f23a_failure: Digest,
    pub route_evidence: Digest,
    pub reservation: Digest,
    pub total_layers: u32,
    pub max_batches: usize,
    pub max_rounds: u32,
    pub max_input_bytes: u64,
    pub opt_in: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Payload {
    pub content: Digest,
    pub bytes: u64,
}
impl Payload {
    fn valid(self, max: u64) -> bool {
        present(self.content) && self.bytes > 0 && self.bytes <= max
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Prefill,
    Decode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Input {
    pub session: Session,
    pub history: Digest,
    pub payload: Payload,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Task {
    pub reservation: Digest,
    pub serial: u64,
    pub batch: u32,
    pub session: Session,
    pub round: u32,
    pub phase: Phase,
    pub stage: u16,
    pub node: Digest,
    pub first_layer: u32,
    pub end_layer: u32,
    pub history: Digest,
    pub input: Payload,
    pub max_output_bytes: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Receipt {
    pub task: Task,
    pub output: Payload,
    pub evidence: Digest,
    pub elapsed_micros: u64,
    /// Actual measured ingress+egress wire bytes in an agreed nonoverlapping
    /// attribution scope, not logical activation size or theoretical bandwidth.
    pub wire_bytes: u64,
    pub input_released: bool,
    pub weights_and_kv_resident: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Output {
    pub batch: u32,
    pub session: Session,
    pub round: u32,
    pub phase: Phase,
    pub history: Digest,
    /// Final logits/output artifact; NOT a verified token or user-visible text.
    pub payload: Payload,
    pub evidence: Digest,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Commit {
    pub output: Output,
    pub target_receipt: Digest,
    pub next_history: Digest,
    /// Confirmed release of final logits buffer by the target runtime.
    pub output_released: bool,
    pub finished: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Counters {
    pub stages_completed: u64,
    pub stage_elapsed_micros: u64,
    pub wire_bytes: u64,
    pub rounds_committed: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Open,
    Draining,
    Unknown,
    Released,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Position {
    Ready { stage: usize, input: Payload },
    Running(Task),
    Output(Output),
    AwaitingDecode,
    Done,
}
#[derive(Debug, Clone, Copy)]
struct Batch {
    session: Session,
    round: u32,
    history: Digest,
    position: Position,
}
#[derive(Debug, Clone, Copy, Default)]
struct Credit {
    slots: u16,
    bytes: u64,
}
pub struct Scheduler {
    config: Config,
    stages: Vec<Stage>,
    credits: Vec<Credit>,
    busy: Vec<Option<u64>>,
    batches: BTreeMap<u32, Batch>,
    serial: u64,
    seen: BTreeSet<Digest>,
    cursors: Vec<u32>,
    counters: Counters,
    input_bytes: u64,
    input_budget: u64,
    planned_receipts: usize,
    state: State,
}
impl Scheduler {
    pub fn new(config: Config, stages: &[Stage]) -> Result<Self, Error> {
        if ![
            config.scope,
            config.model,
            config.runtime,
            config.placement,
            config.dense_architecture,
            config.reservation,
        ]
        .into_iter()
        .all(present)
            || config.total_layers == 0
            || !(2..=MAX_STAGES).contains(&stages.len())
            || !(2..=MAX_BATCHES).contains(&config.max_batches)
            || !(1..=MAX_ROUNDS).contains(&config.max_rounds)
            || config.max_input_bytes == 0
        {
            return Err(Error::Invalid);
        }
        // Explicit F23a failure and actual upstream stage support are mandatory;
        // never infer support from model size, advertised bandwidth or a flag.
        if !config.opt_in
            || ![
                config.upstream_stage_support,
                config.f23a_failure,
                config.route_evidence,
            ]
            .into_iter()
            .all(present)
        {
            return Err(Error::Unsupported);
        }
        let input_budget = config
            .max_input_bytes
            .checked_mul(config.max_batches as u64)
            .ok_or(Error::Overflow)?;
        let mut end = 0;
        for s in stages {
            if ![
                s.node,
                s.weights,
                s.resident_weights_receipt,
                s.resident_kv_receipt,
            ]
            .into_iter()
            .all(present)
                || s.first_layer != end
                || s.end_layer <= s.first_layer
                || s.end_layer > config.total_layers
                || s.max_output_bytes == 0
                || s.output_slots == 0
                || usize::from(s.output_slots) > config.max_batches
                || s.output_budget_bytes < s.max_output_bytes
            {
                return Err(Error::Invalid);
            }
            end = s.end_layer;
        }
        if end != config.total_layers {
            return Err(Error::Drift);
        }
        if stages.iter().map(|s| s.node).collect::<BTreeSet<_>>().len() < 2 {
            return Err(Error::Unsupported);
        }
        Ok(Self {
            config,
            stages: stages.to_vec(),
            credits: vec![Credit::default(); stages.len()],
            busy: vec![None; stages.len()],
            batches: BTreeMap::new(),
            serial: 0,
            seen: BTreeSet::new(),
            cursors: vec![0; stages.len()],
            counters: Counters::default(),
            input_bytes: 0,
            input_budget,
            planned_receipts: 0,
            state: State::Open,
        })
    }
    pub fn state(&self) -> State {
        self.state
    }
    pub fn counters(&self) -> Counters {
        self.counters
    }
    pub fn credit(&self, stage: usize) -> Option<(u16, u64)> {
        self.credits.get(stage).map(|c| (c.slots, c.bytes))
    }
    /// Stage-zero inputs retained until their physical consumption is
    /// confirmed. Budget is a conservative host accounting bound, not an
    /// allocator; actual input storage must be reserved by the host.
    pub fn input_credit(&self) -> (u64, u64) {
        (self.input_bytes, self.input_budget)
    }
    pub fn planned_receipts(&self) -> usize {
        self.planned_receipts
    }
    fn round_credit(&self, input: Payload) -> Result<(u64, usize), Error> {
        let bytes = self
            .input_bytes
            .checked_add(input.bytes)
            .ok_or(Error::Overflow)?;
        let receipts = self
            .planned_receipts
            .checked_add(self.stages.len() + 1)
            .ok_or(Error::Overflow)?;
        if bytes > self.input_budget || receipts > MAX_RECEIPTS {
            return Err(Error::Budget);
        }
        Ok((bytes, receipts))
    }
    fn check_input(&self, i: Input) -> Result<(), Error> {
        if !i.session.valid()
            || i.session.scope != self.config.scope
            || i.session.model != self.config.model
            || i.session.runtime != self.config.runtime
            || i.session.placement != self.config.placement
            || !present(i.history)
            || !i.payload.valid(self.config.max_input_bytes)
        {
            return Err(Error::Drift);
        }
        Ok(())
    }
    pub fn submit(&mut self, batch: u32, input: Input) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        self.check_input(input)?;
        if batch == 0
            || self.batches.contains_key(&batch)
            || self
                .batches
                .values()
                .any(|b| b.session.session == input.session.session)
        {
            return Err(Error::Duplicate);
        }
        if self.batches.len() >= self.config.max_batches {
            return Err(Error::Budget);
        }
        let (bytes, receipts) = self.round_credit(input.payload)?;
        self.input_bytes = bytes;
        self.planned_receipts = receipts;
        self.batches.insert(
            batch,
            Batch {
                session: input.session,
                round: 0,
                history: input.history,
                position: Position::Ready {
                    stage: 0,
                    input: input.payload,
                },
            },
        );
        Ok(())
    }
    /// A decode round can begin only after target-verified commit of previous
    /// round. No transparent migration; same generation and placement.
    pub fn decode(&mut self, batch: u32, input: Input) -> Result<(), Error> {
        if self.state != State::Open {
            return Err(Error::WrongState);
        }
        self.check_input(input)?;
        let b = self.batches.get(&batch).ok_or(Error::Unknown)?;
        if b.position != Position::AwaitingDecode {
            return Err(Error::Busy);
        }
        if b.session != input.session || b.history != input.history {
            return Err(Error::Drift);
        }
        let next = b.round.checked_add(1).ok_or(Error::Overflow)?;
        if next >= self.config.max_rounds {
            return Err(Error::Budget);
        }
        let (bytes, receipts) = self.round_credit(input.payload)?;
        let b = self.batches.get_mut(&batch).ok_or(Error::Unknown)?;
        b.round = next;
        b.position = Position::Ready {
            stage: 0,
            input: input.payload,
        };
        self.input_bytes = bytes;
        self.planned_receipts = receipts;
        Ok(())
    }
    /// Downstream-first avoids withholding available consumers behind new
    /// producers. Round-robin within each stage prevents one batch monopolizing.
    /// Each dispatch reserves worst-case output credit BEFORE runtime work.
    pub fn dispatch(&mut self) -> Result<Option<Task>, Error> {
        if !matches!(self.state, State::Open | State::Draining) {
            return Err(Error::WrongState);
        }
        for stage in (0..self.stages.len()).rev() {
            if self.busy[stage].is_some() {
                continue;
            }
            let s = self.stages[stage];
            let c = self.credits[stage];
            // Until the host provides a reviewed independent lane budget,
            // two logical stages on one node are not two physical executors.
            if self
                .busy
                .iter()
                .enumerate()
                .any(|(i, b)| b.is_some() && self.stages[i].node == s.node)
            {
                continue;
            }
            let Some(bytes) = c.bytes.checked_add(s.max_output_bytes) else {
                continue;
            };
            if c.slots >= s.output_slots || bytes > s.output_budget_bytes {
                continue;
            }
            let ready = |b: &Batch| matches!(b.position,Position::Ready{stage:j,..} if j==stage);
            let chosen = self
                .batches
                .range((
                    std::ops::Bound::Excluded(self.cursors[stage]),
                    std::ops::Bound::Unbounded,
                ))
                .find(|(_, b)| ready(b))
                .or_else(|| self.batches.iter().find(|(_, b)| ready(b)));
            let Some((&id, b)) = chosen else {
                continue;
            };
            let Position::Ready { input, .. } = b.position else {
                return Err(Error::WrongState);
            };
            let serial = self.serial.checked_add(1).ok_or(Error::Overflow)?;
            let task = Task {
                reservation: self.config.reservation,
                serial,
                batch: id,
                session: b.session,
                round: b.round,
                phase: if b.round == 0 {
                    Phase::Prefill
                } else {
                    Phase::Decode
                },
                stage: stage as u16,
                node: s.node,
                first_layer: s.first_layer,
                end_layer: s.end_layer,
                history: b.history,
                input,
                max_output_bytes: s.max_output_bytes,
            };
            self.credits[stage] = Credit {
                slots: c.slots + 1,
                bytes,
            };
            self.busy[stage] = Some(serial);
            self.serial = serial;
            self.cursors[stage] = id;
            self.batches.get_mut(&id).ok_or(Error::Unknown)?.position = Position::Running(task);
            return Ok(Some(task));
        }
        Ok(None)
    }
    /// Only call with independently authenticated upstream receipt. An invalid
    /// or ambiguous result quarantines the entire pipeline and retains credits.
    pub fn complete(&mut self, r: Receipt) -> Result<Option<Output>, Error> {
        if !matches!(self.state, State::Open | State::Draining) {
            return Err(Error::WrongState);
        }
        let result = self.complete_inner(r);
        if result.is_err() {
            self.state = State::Unknown;
        }
        result
    }
    fn complete_inner(&mut self, r: Receipt) -> Result<Option<Output>, Error> {
        let t = r.task;
        let stage = usize::from(t.stage);
        if self.busy.get(stage).copied().flatten() != Some(t.serial)
            || self.batches.get(&t.batch).map(|b| b.position) != Some(Position::Running(t))
        {
            return Err(Error::Drift);
        }
        if !r.output.valid(t.max_output_bytes)
            || !present(r.evidence)
            || r.elapsed_micros == 0
            || !r.input_released
            || !r.weights_and_kv_resident
        {
            return Err(Error::Unconfirmed);
        }
        if self.seen.contains(&r.evidence) {
            return Err(Error::Duplicate);
        }
        let mut counters = self.counters;
        counters.stages_completed = counters
            .stages_completed
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        counters.stage_elapsed_micros = counters
            .stage_elapsed_micros
            .checked_add(r.elapsed_micros)
            .ok_or(Error::Overflow)?;
        counters.wire_bytes = counters
            .wire_bytes
            .checked_add(r.wire_bytes)
            .ok_or(Error::Overflow)?;
        // Validate both credit transitions before mutating.
        let current = self.credits[stage];
        let out_bytes = current
            .bytes
            .checked_sub(t.max_output_bytes)
            .and_then(|b| b.checked_add(r.output.bytes))
            .ok_or(Error::Overflow)?;
        let input_bytes = if stage == 0 {
            self.input_bytes
                .checked_sub(t.input.bytes)
                .ok_or(Error::Overflow)?
        } else {
            self.input_bytes
        };
        let previous = if stage > 0 {
            let c = self.credits[stage - 1];
            Some(Credit {
                slots: c.slots.checked_sub(1).ok_or(Error::Overflow)?,
                bytes: c.bytes.checked_sub(t.input.bytes).ok_or(Error::Overflow)?,
            })
        } else {
            None
        };
        let position = if stage + 1 == self.stages.len() {
            Position::Output(Output {
                batch: t.batch,
                session: t.session,
                round: t.round,
                phase: t.phase,
                history: t.history,
                payload: r.output,
                evidence: r.evidence,
            })
        } else {
            Position::Ready {
                stage: stage + 1,
                input: r.output,
            }
        };
        if let Some(c) = previous {
            self.credits[stage - 1] = c;
        }
        self.input_bytes = input_bytes;
        self.credits[stage].bytes = out_bytes;
        self.busy[stage] = None;
        self.seen.insert(r.evidence);
        self.counters = counters;
        self.batches
            .get_mut(&t.batch)
            .ok_or(Error::Unknown)?
            .position = position;
        Ok(match position {
            Position::Output(o) => Some(o),
            _ => None,
        })
    }
    /// Target sampling/commit is external. Only a correlated authenticated
    /// commit releases final buffer credit. No logits or draft exposed as text.
    pub fn commit(&mut self, c: Commit) -> Result<(), Error> {
        if !matches!(self.state, State::Open | State::Draining) {
            return Err(Error::WrongState);
        }
        let result = self.commit_inner(c);
        if result.is_err() {
            self.state = State::Unknown;
        }
        result
    }
    fn commit_inner(&mut self, c: Commit) -> Result<(), Error> {
        let o = c.output;
        let b = self.batches.get(&o.batch).ok_or(Error::Unknown)?;
        if b.position != Position::Output(o) {
            return Err(Error::Drift);
        }
        if !present(c.target_receipt)
            || !present(c.next_history)
            || c.next_history == o.history
            || !c.output_released
        {
            return Err(Error::Unconfirmed);
        }
        if self.seen.contains(&c.target_receipt) {
            return Err(Error::Duplicate);
        }
        let stage = self.stages.len() - 1;
        let credit = self.credits[stage];
        let next = Credit {
            slots: credit.slots.checked_sub(1).ok_or(Error::Overflow)?,
            bytes: credit
                .bytes
                .checked_sub(o.payload.bytes)
                .ok_or(Error::Overflow)?,
        };
        let count = self
            .counters
            .rounds_committed
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        let b = self.batches.get_mut(&o.batch).ok_or(Error::Unknown)?;
        b.history = c.next_history;
        b.position = if c.finished {
            Position::Done
        } else {
            Position::AwaitingDecode
        };
        self.credits[stage] = next;
        self.counters.rounds_committed = count;
        self.seen.insert(c.target_receipt);
        Ok(())
    }
    pub fn drain(&mut self) -> Result<(), Error> {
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
    /// External receipt must attest release of every activation, resident
    /// weight/KV allocation and stage process. Loss/timeout alone never frees.
    pub fn release(
        &mut self,
        reservation: Digest,
        cleanup: Digest,
        confirmed: bool,
    ) -> Result<(), Error> {
        if !matches!(self.state, State::Draining | State::Unknown) {
            return Err(Error::WrongState);
        }
        if reservation != self.config.reservation {
            return Err(Error::Drift);
        }
        if !confirmed || !present(cleanup) || self.seen.contains(&cleanup) {
            return Err(Error::Unconfirmed);
        }
        self.credits.fill(Credit::default());
        self.busy.fill(None);
        self.batches.clear();
        self.input_bytes = 0;
        self.state = State::Released;
        Ok(())
    }
}

/// Host boundary for authenticated stage dispatch and target commits. No
/// upstream stage executor is provided by this crate.
pub trait Authority {
    fn admit(&mut self, config: Config, stages: &[Stage], deadline: u64) -> bool;
    fn input(&mut self, reservation: Digest, batch: u32, input: Input, phase: Phase) -> bool;
    fn dispatch(&mut self, task: Task) -> bool;
    fn complete(&mut self, receipt: Receipt) -> bool;
    fn commit(&mut self, reservation: Digest, commit: Commit) -> bool;
    fn cleanup(&mut self, reservation: Digest, evidence: Digest) -> bool;
}

/// Owns the low-level scheduler, so a runtime consumer cannot bypass its
/// authentication and deadline checks via a mutable Scheduler reference.
/// Host dispatches returned tasks once, and must stop/reconcile on failure.
pub struct Authenticated {
    scheduler: Scheduler,
    deadline: u64,
    last_clock: u64,
}
impl Authenticated {
    pub fn new(
        config: Config,
        stages: &[Stage],
        now: u64,
        deadline: u64,
        authority: &mut impl Authority,
    ) -> Result<Self, Error> {
        if now >= deadline {
            return Err(Error::Invalid);
        }
        let scheduler = Scheduler::new(config, stages)?;
        if !authority.admit(config, stages, deadline) {
            return Err(Error::Unconfirmed);
        }
        Ok(Self {
            scheduler,
            deadline,
            last_clock: now,
        })
    }
    pub fn state(&self) -> State {
        self.scheduler.state()
    }
    pub fn counters(&self) -> Counters {
        self.scheduler.counters()
    }
    pub fn credit(&self, stage: usize) -> Option<(u16, u64)> {
        self.scheduler.credit(stage)
    }
    /// Exact currently outstanding tasks. Preserve their identity after loss
    /// so the host can cancel/reconcile the corresponding physical effects.
    pub fn pending(&self) -> Vec<Task> {
        self.scheduler
            .batches
            .values()
            .filter_map(|b| match b.position {
                Position::Running(t) => Some(t),
                _ => None,
            })
            .collect()
    }
    fn fence(&mut self) {
        let _ = self.scheduler.lost();
    }
    fn live(&mut self, now: u64, authority: &mut impl Authority) -> Result<(), Error> {
        if !matches!(self.state(), State::Open | State::Draining) {
            return Err(Error::WrongState);
        }
        if now < self.last_clock
            || now >= self.deadline
            || !authority.admit(self.scheduler.config, &self.scheduler.stages, self.deadline)
        {
            self.fence();
            return Err(Error::Unconfirmed);
        }
        self.last_clock = now;
        Ok(())
    }
    pub fn expire(&mut self, now: u64) -> bool {
        if matches!(self.state(), State::Open | State::Draining)
            && (now < self.last_clock || now >= self.deadline)
        {
            self.fence();
            return true;
        }
        false
    }
    pub fn submit(
        &mut self,
        batch: u32,
        input: Input,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        self.live(now, authority)?;
        if !authority.input(
            self.scheduler.config.reservation,
            batch,
            input,
            Phase::Prefill,
        ) {
            return Err(Error::Unconfirmed);
        }
        self.scheduler.submit(batch, input)
    }
    pub fn decode(
        &mut self,
        batch: u32,
        input: Input,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        self.live(now, authority)?;
        if !authority.input(
            self.scheduler.config.reservation,
            batch,
            input,
            Phase::Decode,
        ) {
            return Err(Error::Unconfirmed);
        }
        self.scheduler.decode(batch, input)
    }
    pub fn dispatch(
        &mut self,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<Option<Task>, Error> {
        self.live(now, authority)?;
        let task = self.scheduler.dispatch()?;
        if let Some(t) = task {
            if !authority.dispatch(t) {
                // Even if authorization was denied, retain the exact intent
                // and credit; do not assume there were no external effects.
                self.fence();
                return Err(Error::Unconfirmed);
            }
        }
        Ok(task)
    }
    pub fn complete(
        &mut self,
        receipt: Receipt,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<Option<Output>, Error> {
        self.live(now, authority)?;
        if !authority.complete(receipt) {
            self.fence();
            return Err(Error::Unconfirmed);
        }
        self.scheduler.complete(receipt)
    }
    pub fn commit(
        &mut self,
        commit: Commit,
        now: u64,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        self.live(now, authority)?;
        if !authority.commit(self.scheduler.config.reservation, commit) {
            self.fence();
            return Err(Error::Unconfirmed);
        }
        self.scheduler.commit(commit)
    }
    pub fn drain(&mut self) -> Result<(), Error> {
        self.scheduler.drain()
    }
    pub fn lost(&mut self) -> Result<(), Error> {
        self.scheduler.lost()
    }
    pub fn release(
        &mut self,
        evidence: Digest,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        let reservation = self.scheduler.config.reservation;
        if !matches!(self.state(), State::Draining | State::Unknown) {
            return Err(Error::WrongState);
        }
        if !present(evidence) || !authority.cleanup(reservation, evidence) {
            return Err(Error::Unconfirmed);
        }
        self.scheduler.release(reservation, evidence, true)
    }
}
