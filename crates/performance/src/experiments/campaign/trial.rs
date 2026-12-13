//! D196/D202 trial-only supervisor. One shared F21 ledger, scoped SQLite
//! intent records, runtime-neutral adapter. No network, UI or product activation.
//! The daemon must own the global lease and authenticate all physical receipts.
use super::{
    Kind, Manifest,
    adapter::{self, Adapter},
    codec,
    collector::Raw,
    integration::{Catalog, MAX_DEMANDS, Mode, Settings},
    provenance, runner,
};
use crate::{experiments::strategy_state::placement, planning, transport::Digest};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use std::collections::BTreeSet;

pub mod evidence;

/// Fresh, independently authorized inputs for a stored poll. The host must
/// reload these after asynchronous evidence I/O, not replay the prior snapshot.
pub struct PollSnapshot {
    pub catalog: Catalog,
    pub settings: Settings,
    pub manifest: Manifest,
}

const MAX_RECORD_BYTES: usize = 32 * 1024;
const MAX_RECOVERY: usize = 512;
/// Explicit per-scope history bound. Never automatically delete evidence.
pub const MAX_TRIAL_RECORDS: i64 = 4096;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Drift,
    Disabled,
    Expired,
    Busy,
    Unauthorized,
    RecoveryRequired,
    Storage,
    Conflict,
    Corrupt,
    Uncertain,
    Ledger(planning::Error),
    Runner(runner::Error),
    Placement(crate::experiments::strategy_state::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Demand {
    pub pool: u64,
    pub weights: u64,
    pub kv: u64,
    pub scratch: u64,
    pub other: u64,
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Plan {
    pub scope: Digest,
    pub boot: Digest,
    pub pool_snapshot: Digest,
    pub step: runner::Step,
    pub manifest: Manifest,
    pub job: u64,
    pub deadline: u64,
    pub catalog_revision: u64,
    pub settings_revision: u64,
    pub approval: Digest,
    pub demands: Vec<Demand>,
    /// Optional for legacy records; required for new hybrid/tensor candidate starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub placement: Option<Digest>,
}
impl Plan {
    pub fn digest(&self) -> Result<Digest, Error> {
        if self.scope != self.manifest.key.scope
            || !self.manifest.valid()
            || ![
                self.boot,
                self.pool_snapshot,
                self.step.campaign,
                self.step.variant,
                self.step.work,
                self.approval,
            ]
            .into_iter()
            .all(super::present)
            || self.step.sequence == 0
            || self.step.sequence as usize > 2 * super::MAX_REPEATS + 3
            || self.job == 0
            || self.deadline == 0
            || self.catalog_revision == 0
            || self.settings_revision == 0
            || self.demands.is_empty()
            || self.demands.len() > MAX_DEMANDS
        {
            return Err(Error::Invalid);
        }
        if let Some(topology) = self.placement {
            if !super::present(topology)
                || !matches!(
                    self.route()?,
                    Route::Experimental(Kind::HybridPlacement | Kind::Tensor)
                )
            {
                return Err(Error::Invalid);
            }
        }
        let mut previous = 0;
        for d in &self.demands {
            if d.pool <= previous {
                return Err(Error::Invalid);
            }
            previous = d.pool;
            if d.weights
                .checked_add(d.kv)
                .and_then(|v| v.checked_add(d.scratch))
                .and_then(|v| v.checked_add(d.other))
                .is_none_or(|v| v == 0)
            {
                return Err(Error::Invalid);
            }
        }
        let bytes =
            codec::encode("f24-trial-plan", self, MAX_RECORD_BYTES).map_err(|_| Error::Invalid)?;
        Ok(codec::hash(&bytes))
    }
    fn ledger_demands(&self) -> Vec<planning::Demand> {
        self.demands
            .iter()
            .map(|d| planning::Demand {
                pool: d.pool,
                weights: d.weights,
                kv: d.kv,
                scratch: d.scratch,
                other: d.other,
            })
            .collect()
    }
}
/// Stable baseline and each experimental strategy are explicitly separated.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Route {
    StableBaseline,
    Experimental(Kind),
}
impl Plan {
    pub fn route(&self) -> Result<Route, Error> {
        match self.step.phase {
            runner::Phase::WarmupBaseline | runner::Phase::Baseline(_)
                if self.step.variant == self.manifest.baseline_variant
                    && self.manifest.goal == super::Goal::Speed =>
            {
                Ok(Route::StableBaseline)
            }
            runner::Phase::WarmupCandidate | runner::Phase::Candidate(_) | runner::Phase::Soak
                if self.step.variant == self.manifest.key.variant =>
            {
                Ok(Route::Experimental(self.manifest.key.kind))
            }
            _ => Err(Error::Drift),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    Intent,
    Running,
    Finished,
    Cancelled,
    Unknown,
}
impl State {
    fn code(self) -> i64 {
        match self {
            Self::Intent => 0,
            Self::Running => 1,
            Self::Finished => 2,
            Self::Cancelled => 3,
            Self::Unknown => 4,
        }
    }
    fn unresolved(self) -> bool {
        matches!(self, Self::Intent | Self::Running | Self::Unknown)
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Record {
    pub plan: Plan,
    pub reservation: Digest,
    pub state: State,
    pub execution: Option<Digest>,
    pub raw: Option<Digest>,
    pub cleanup: Option<Digest>,
}
impl Record {
    fn bytes(&self) -> Result<Vec<u8>, Error> {
        if self.plan.digest()? != self.reservation
            || self.plan.route().is_err()
            || [self.execution, self.raw, self.cleanup]
                .into_iter()
                .flatten()
                .any(|d| !super::present(d))
        {
            return Err(Error::Corrupt);
        }
        let shape = match self.state {
            State::Intent => {
                self.execution.is_none() && self.raw.is_none() && self.cleanup.is_none()
            }
            State::Running => {
                self.execution.is_some() && self.raw.is_none() && self.cleanup.is_none()
            }
            State::Unknown => self.raw.is_none() && self.cleanup.is_none(),
            State::Finished => {
                self.execution.is_some() && self.raw.is_some() && self.cleanup.is_some()
            }
            State::Cancelled => self.raw.is_none() && self.cleanup.is_some(),
        };
        if !shape {
            return Err(Error::Corrupt);
        }
        codec::encode("f24-trial-record", self, MAX_RECORD_BYTES).map_err(|_| Error::Corrupt)
    }
    fn transition(
        &self,
        next: State,
        execution: Option<Digest>,
        raw: Option<Digest>,
        cleanup: Option<Digest>,
    ) -> Result<Self, Error> {
        if !matches!(
            (self.state, next),
            (
                State::Intent,
                State::Running | State::Unknown | State::Cancelled
            ) | (State::Running, State::Finished | State::Unknown)
                | (State::Unknown, State::Cancelled)
        ) {
            return Err(Error::Drift);
        }
        if self.execution.is_some() && self.execution != execution {
            return Err(Error::Drift);
        }
        let mut r = self.clone();
        r.state = next;
        r.execution = execution;
        r.raw = raw;
        r.cleanup = cleanup;
        r.bytes()?;
        Ok(r)
    }
}
/// Existing CAS/identity/supervisor boundary. TrialOnly is not product permission.
pub trait Authority {
    fn global_ready(&mut self, boot: Digest, pool_snapshot: Digest) -> bool;
    fn authorize(&mut self, plan: &Plan, route: Route, reservation: Digest) -> bool;
    fn started(&mut self, record: &Record, ticket: adapter::Ticket) -> bool;
    fn no_effect(&mut self, record: &Record) -> Option<Digest>;
    /// Must verify exact ticket, strategy route, actual metrics and physical
    /// release, persist raw bytes in scoped CAS, and return cleanup evidence.
    fn finished(
        &mut self,
        record: &Record,
        ticket: adapter::Ticket,
        raw: &Raw,
        raw_digest: Digest,
    ) -> Option<Digest>;
    /// Explicit async-store path: authenticate completion and actual cleanup
    /// without writing raw bytes. Must independently validate the exact ticket
    /// and digest. Called again after storage; evidence must remain identical.
    /// Legacy authorities cannot silently authorize this path.
    fn verify_finished_for_storage(
        &mut self, _record: &Record, _ticket: adapter::Ticket, _raw: &Raw, _digest: Digest,
    ) -> Option<Digest> { None }
    fn cleanup(&mut self, record: &Record, recovery_boot: Digest, receipt: Digest) -> bool;
}
/// Historical, read-only data. Deliberately cannot yield a runnable Campaign
/// or an Eligible decision; an old clock/approval is not current permission.
#[derive(Debug)]
pub struct Archive {
    pub review: runner::Review,
    pub boot: Digest,
    pub records: Vec<Record>,
    pub raw: Vec<Raw>,
}
pub struct Journal {
    pool: SqlitePool,
    scope: Digest,
    boot: Digest,
}
impl Journal {
    pub fn new(pool: SqlitePool, scope: Digest, boot: Digest) -> Result<Self, Error> {
        if !super::present(scope) || !super::present(boot) {
            return Err(Error::Invalid);
        }
        Ok(Self { pool, scope, boot })
    }
    async fn insert(&self, r: &Record) -> Result<(), Error> {
        if r.plan.scope != self.scope || r.plan.boot != self.boot || r.state != State::Intent {
            return Err(Error::Drift);
        }
        let bytes = r.bytes()?;
        let digest = codec::hash(&bytes);
        let mut tx = self.pool.begin().await.map_err(|_| Error::Storage)?;
        // Scope-level single unresolved trial; central daemon also gates all scopes.
        let n=sqlx::query("INSERT INTO f24_trial_steps(scope,campaign,sequence,state,payload,digest)
            SELECT ?,?,?,?,?,? WHERE NOT EXISTS(SELECT 1 FROM f24_trial_steps WHERE scope=? AND state IN (0,1,4))
            AND (SELECT count(*) FROM f24_trial_steps WHERE scope=?) < ?
            AND (SELECT count(*) FROM f24_trial_steps WHERE scope=? AND campaign=?) = ?
            AND NOT EXISTS(SELECT 1 FROM f24_trial_steps WHERE scope=? AND campaign=? AND state<>2)
            ON CONFLICT(scope,campaign,sequence) DO NOTHING")
            .bind(self.scope.as_slice()).bind(r.plan.step.campaign.as_slice()).bind(i64::from(r.plan.step.sequence))
            .bind(r.state.code()).bind(bytes).bind(digest.as_slice()).bind(self.scope.as_slice())
            .bind(self.scope.as_slice()).bind(MAX_TRIAL_RECORDS)
            .bind(self.scope.as_slice()).bind(r.plan.step.campaign.as_slice()).bind(i64::from(r.plan.step.sequence)-1)
            .bind(self.scope.as_slice()).bind(r.plan.step.campaign.as_slice())
            .execute(&mut *tx).await.map_err(|_|Error::Storage)?.rows_affected();
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().await.map_err(|_| Error::Uncertain)
    }
    async fn replace(&self, old: &Record, next: &Record) -> Result<(), Error> {
        if old.plan.scope != self.scope
            || old.plan != next.plan
            || old.reservation != next.reservation
        {
            return Err(Error::Drift);
        }
        let prior = codec::hash(&old.bytes()?);
        let bytes = next.bytes()?;
        let digest = codec::hash(&bytes);
        let mut tx = self.pool.begin().await.map_err(|_| Error::Storage)?;
        let n=sqlx::query("UPDATE f24_trial_steps SET state=?,payload=?,digest=? WHERE scope=? AND campaign=? AND sequence=? AND state=? AND digest=?")
            .bind(next.state.code()).bind(bytes).bind(digest.as_slice()).bind(self.scope.as_slice())
            .bind(old.plan.step.campaign.as_slice()).bind(i64::from(old.plan.step.sequence)).bind(old.state.code())
            .bind(prior.as_slice()).execute(&mut *tx).await.map_err(|_|Error::Storage)?.rows_affected();
        if n != 1 {
            return Err(Error::Conflict);
        }
        tx.commit().await.map_err(|_| Error::Uncertain)
    }
    /// Read bounded unresolved records across campaigns. The daemon must
    /// perform this for every owned scope under its global recovery barrier.
    pub async fn unresolved(&self) -> Result<Vec<Record>, Error> {
        let rows:Vec<(Vec<u8>,i64,i64,Option<Vec<u8>>,Vec<u8>)>=sqlx::query_as(
            "SELECT campaign,sequence,state,CASE WHEN length(payload)<=? THEN payload ELSE NULL END,digest FROM f24_trial_steps WHERE scope=? AND state IN (0,1,4) ORDER BY campaign,sequence LIMIT ?")
            .bind(MAX_RECORD_BYTES as i64).bind(self.scope.as_slice()).bind((MAX_RECOVERY+1) as i64)
            .fetch_all(&self.pool).await.map_err(|_|Error::Storage)?;
        if rows.len() > MAX_RECOVERY {
            return Err(Error::Corrupt);
        }
        let mut out = Vec::with_capacity(rows.len());
        for (campaign, seq, state, bytes, digest) in rows {
            let bytes = bytes.ok_or(Error::Corrupt)?;
            if digest.as_slice() != codec::hash(&bytes).as_slice() {
                return Err(Error::Corrupt);
            }
            let r: Record = codec::decode("f24-trial-record", &bytes, MAX_RECORD_BYTES)
                .map_err(|_| Error::Corrupt)?;
            if r.plan.scope != self.scope
                || r.plan.step.campaign.as_slice() != campaign.as_slice()
                || i64::from(r.plan.step.sequence) != seq
                || r.state.code() != state
                || !r.state.unresolved()
            {
                return Err(Error::Corrupt);
            }
            r.bytes()?;
            out.push(r);
        }
        Ok(out)
    }
    /// Verify a bounded ordered history prefix, without opening a runtime.
    /// The caller supplies the original reviewed specification, not a new
    /// opt-in. A terminal cancellation/uncertain step must be last.
    pub async fn history(&self, review: runner::Review) -> Result<Vec<Record>, Error> {
        let spec = review.spec;
        if spec.manifest.key.scope != self.scope {
            return Err(Error::Drift);
        }
        let expected = runner::worklist(review).map_err(Error::Runner)?;
        let rows: Vec<(i64, i64, Option<Vec<u8>>, Vec<u8>)> = sqlx::query_as(
            "SELECT sequence,state,CASE WHEN length(payload)<=? THEN payload ELSE NULL END,digest
             FROM f24_trial_steps WHERE scope=? AND campaign=? ORDER BY sequence LIMIT ?",
        )
        .bind(MAX_RECORD_BYTES as i64)
        .bind(self.scope.as_slice())
        .bind(spec.campaign.as_slice())
        .bind((expected.len() + 1) as i64)
        .fetch_all(&self.pool)
        .await
        .map_err(|_| Error::Storage)?;
        if rows.len() > expected.len() {
            return Err(Error::Corrupt);
        }
        let count = rows.len();
        let mut out = Vec::with_capacity(count);
        let mut seen = BTreeSet::new();
        let mut jobs = BTreeSet::new();
        for (i, ((seq, state, bytes, digest), step)) in rows.into_iter().zip(&expected).enumerate()
        {
            let bytes = bytes.ok_or(Error::Corrupt)?;
            if digest.as_slice() != codec::hash(&bytes).as_slice() {
                return Err(Error::Corrupt);
            }
            let r: Record = codec::decode("f24-trial-record", &bytes, MAX_RECORD_BYTES)
                .map_err(|_| Error::Corrupt)?;
            r.bytes()?;
            if seq != i64::from(step.sequence)
                || state != r.state.code()
                || (i + 1 < count && r.state != State::Finished)
                || r.plan.scope != self.scope
                || r.plan.step != *step
                || r.plan.manifest != spec.manifest
                || r.plan.approval != review.approval
                || r.plan.catalog_revision != spec.catalog_revision
                || r.plan.settings_revision != spec.settings_revision
                || r.plan.deadline > spec.deadline
            {
                return Err(Error::Corrupt);
            }
            if out.first().is_some_and(|first: &Record| {
                first.plan.boot != r.plan.boot || first.plan.pool_snapshot != r.plan.pool_snapshot
            }) || !jobs.insert(r.plan.job)
            {
                return Err(Error::Corrupt);
            }
            for d in [Some(r.reservation), r.execution, r.raw, r.cleanup]
                .into_iter()
                .flatten()
            {
                if !seen.insert(d) {
                    return Err(Error::Corrupt);
                }
            }
            out.push(r);
        }
        Ok(out)
    }
    pub async fn completed(&self, campaign: &runner::Campaign) -> Result<Vec<Record>, Error> {
        if campaign.state() != runner::State::Complete {
            return Err(Error::Busy);
        }
        let records = self.history(campaign.review()).await?;
        if records.len() != campaign.steps().len()
            || records.iter().any(|r| r.state != State::Finished)
        {
            return Err(Error::Corrupt);
        }
        Ok(records)
    }
    /// Read back exact raw CAS bytes for historical inspection, even after
    /// restart. Scope authorization is enforced by the host read callback.
    /// Never issues an approval, reconstructs a runnable campaign or claims
    /// the old physical observations remain fresh.
    pub async fn archive(
        &self,
        review: runner::Review,
        read: impl FnMut(Digest, Digest, usize) -> Option<Vec<u8>>,
    ) -> Result<Archive, Error> {
        self.archive_stored(review, &mut evidence::SyncReader(read)).await
    }

    /// Reopen history through the asynchronous shared store without blocking
    /// an executor or accepting a caller-provided digest/record list.
    pub async fn archive_stored(
        &self, review: runner::Review, read: &mut impl evidence::Reader,
    ) -> Result<Archive, Error> {
        let records = self.history(review).await?;
        if records.len() != runner::worklist(review).map_err(Error::Runner)?.len()
            || records.iter().any(|r| r.state != State::Finished)
        {
            return Err(Error::Busy);
        }
        let boot = records.first().ok_or(Error::Corrupt)?.plan.boot;
        let mut raw = Vec::with_capacity(records.len());
        let mut bytes_total = 0usize;
        let mut samples = 0usize;
        let mut last = 0;
        let mut traces = BTreeSet::new();
        for r in &records {
            let digest = r.raw.ok_or(Error::Corrupt)?;
            let remaining = (codec::MAX_BUNDLE_BYTES - 64 * 1024)
                .checked_sub(bytes_total)
                .ok_or(Error::Corrupt)?;
            let limit = remaining.min(provenance::MAX_ARTIFACT_BYTES);
            if limit == 0 {
                return Err(Error::Corrupt);
            }
            let bytes = read.read(self.scope, digest, limit).await.ok_or(Error::Storage)?;
            if bytes.len() > limit {
                return Err(Error::Corrupt);
            }
            bytes_total = bytes_total.checked_add(bytes.len()).ok_or(Error::Corrupt)?;
            let v = provenance::decode_raw(&bytes, digest).map_err(|_| Error::Corrupt)?;
            let receipt = v.receipt;
            if receipt.step != r.plan.step
                || v.actual_variant != r.plan.step.variant
                || receipt.observed_at < last
                || receipt.observed_at >= r.plan.deadline
                || !super::present(receipt.trace)
                || receipt.elapsed_micros == 0
                || !receipt.cleanup_confirmed
                || !receipt.completed
                || !receipt.quality_passed
                || (receipt.step.phase == runner::Phase::Soak
                    && receipt.elapsed_micros < super::MIN_SOAK_MICROS)
                || !traces.insert(receipt.trace)
            {
                return Err(Error::Corrupt);
            }
            samples = samples
                .checked_add(v.ttft_samples_micros.len())
                .ok_or(Error::Corrupt)?;
            if samples > super::collector::MAX_TTFT_TOTAL {
                return Err(Error::Corrupt);
            }
            last = receipt.observed_at;
            raw.push(v);
        }
        Ok(Archive {
            review,
            boot,
            records,
            raw,
        })
    }
    async fn preflight(
        &self,
        campaign: &runner::Campaign,
        raw: &[Raw],
        plan: &Plan,
    ) -> Result<(), Error> {
        let records = self.history(campaign.review()).await?;
        if records.len() != raw.len() {
            return Err(Error::Conflict);
        }
        for (r, v) in records.iter().zip(raw) {
            if r.state != State::Finished
                || r.plan.boot != self.boot
                || r.plan.pool_snapshot != plan.pool_snapshot
                || r.plan.job == plan.job
                || r.raw != Some(provenance::raw_digest(v).map_err(|_| Error::Corrupt)?)
            {
                return Err(Error::Conflict);
            }
        }
        let count: i64 = sqlx::query_scalar("SELECT count(*) FROM f24_trial_steps WHERE scope=?")
            .bind(self.scope.as_slice())
            .fetch_one(&self.pool)
            .await
            .map_err(|_| Error::Storage)?;
        if count >= MAX_TRIAL_RECORDS {
            return Err(Error::Conflict);
        }
        Ok(())
    }
    /// Called only at startup while the daemon holds the exclusive instance
    /// lease. Quarantine every unresolved durable record, retaining all
    /// execution/reservation identities. Never release accounting here.
    pub async fn quarantine_startup(&self) -> Result<Vec<Record>, Error> {
        let records = self.unresolved().await?;
        let mut out = Vec::with_capacity(records.len());
        for old in records {
            if old.state == State::Unknown {
                out.push(old);
                continue;
            }
            if old.plan.boot == self.boot {
                return Err(Error::Drift);
            }
            let next = old.transition(State::Unknown, old.execution, None, None)?;
            self.replace(&old, &next).await?;
            out.push(next);
        }
        Ok(out)
    }
    /// Reconcile old boot only. Never reissue a launch or release an old job
    /// ID in a newly rebuilt ledger. A crash mid-reconciliation is fail closed.
    pub async fn reconcile_old(
        &self,
        old: &Record,
        receipt: Digest,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        if old.plan.boot == self.boot || old.plan.scope != self.scope || !old.state.unresolved() {
            return Err(Error::Drift);
        }
        if !super::present(receipt) || !authority.cleanup(old, self.boot, receipt) {
            return Err(Error::Unauthorized);
        }
        let unknown = if old.state == State::Unknown {
            old.clone()
        } else {
            let next = old.transition(State::Unknown, old.execution, None, None)?;
            self.replace(old, &next).await?;
            next
        };
        let next = unknown.transition(State::Cancelled, unknown.execution, None, Some(receipt))?;
        self.replace(&unknown, &next).await
    }
}
pub struct Supervisor<A: Adapter> {
    journal: Journal,
    campaign: runner::Campaign,
    adapter: A,
    approval: Digest,
    pool_snapshot: Digest,
    active: Option<Record>,
    raw: Vec<Raw>,
    seen: BTreeSet<Digest>,
    uncertain: bool,
    samples: usize,
    raw_bytes: usize,
}
impl<A: Adapter> Supervisor<A> {
    pub fn new(
        journal: Journal,
        campaign: runner::Campaign,
        adapter: A,
        approval: Digest,
        pool_snapshot: Digest,
    ) -> Result<Self, Error> {
        if campaign.state() != runner::State::Ready
            || !campaign.receipts().is_empty()
            || campaign.spec().manifest.key.scope != journal.scope
            || approval != campaign.approval()
            || !super::present(approval)
            || !super::present(pool_snapshot)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            journal,
            campaign,
            adapter,
            approval,
            pool_snapshot,
            active: None,
            raw: Vec::new(),
            seen: BTreeSet::new(),
            uncertain: false,
            samples: 0,
            raw_bytes: 0,
        })
    }
    pub fn campaign(&self) -> &runner::Campaign {
        &self.campaign
    }
    pub fn raw(&self) -> &[Raw] {
        &self.raw
    }
    pub fn active(&self) -> Option<&Record> {
        self.active.as_ref()
    }

    /// Validate the complete, explicitly supplied worklist before its first
    /// step. This is structural preflight only: each start still rechecks
    /// live authority, SQL history, deadlines and the shared ledger.
    pub fn validate_worklist(&self, plans: &[Plan]) -> Result<(), Error> {
        if self.uncertain {
            return Err(Error::RecoveryRequired);
        }
        if self.active.is_some() || self.campaign.state() != runner::State::Ready
            || !self.campaign.receipts().is_empty() || !self.raw.is_empty()
        {
            return Err(Error::Busy);
        }
        let spec = self.campaign.spec();
        let steps = self.campaign.steps();
        if plans.len() != steps.len() {
            return Err(Error::Drift);
        }
        let mut jobs = BTreeSet::new();
        let mut reservations = BTreeSet::new();
        for (plan, step) in plans.iter().zip(steps) {
            if plan.step != *step || plan.manifest != spec.manifest
                || plan.scope != self.journal.scope || plan.boot != self.journal.boot
                || plan.pool_snapshot != self.pool_snapshot || plan.approval != self.approval
                || plan.catalog_revision != spec.catalog_revision
                || plan.settings_revision != spec.settings_revision
                || plan.deadline > spec.deadline
                || !jobs.insert(plan.job) || !reservations.insert(plan.digest()?)
            {
                return Err(Error::Drift);
            }
            let needs_placement = matches!(plan.route()?,
                Route::Experimental(Kind::HybridPlacement | Kind::Tensor));
            if needs_placement != plan.placement.is_some() {
                return Err(Error::Unauthorized);
            }
        }
        Ok(())
    }

    /// True also for an ambiguous SQL write whose in-memory record has not
    /// reached Unknown. It is not proof of any physical state.
    pub fn requires_recovery(&self) -> bool {
        self.uncertain
    }

    /// Best-effort stop for the exact known ticket even when a cancelled or
    /// ambiguous write fenced normal transitions. Never changes SQL, clears
    /// uncertainty, retries dispatch or releases ledger credits.
    pub fn request_stop_only(&mut self) -> Option<adapter::Ticket> {
        let r = self.active.as_ref()?;
        if !r.state.unresolved() || r.plan.digest().ok()? != r.reservation {
            return None;
        }
        let t = Self::ticket(r).ok()?;
        if !super::present(t.execution) || t.execution == t.reservation {
            return None;
        }
        self.adapter.request_stop(t);
        Some(t)
    }
    /// Seal only a complete campaign whose raw receipts match the durable
    /// terminal records. Provenance authorization remains a separate gate.
    pub async fn seal(
        &self,
        bundle: super::collector::Bundle,
    ) -> Result<(super::collector::Bundle, Vec<u8>), Error> {
        if self.uncertain || self.active.is_some() {
            return Err(Error::RecoveryRequired);
        }
        let records = self.journal.completed(&self.campaign).await?;
        let spec = self.campaign.spec();
        if records.len() != self.raw.len()
            || bundle.manifest != spec.manifest
            || bundle.campaign != spec.campaign
            || bundle.support.key != spec.manifest.key
        {
            return Err(Error::Drift);
        }
        for (r, raw) in records.iter().zip(&self.raw) {
            if r.raw != Some(provenance::raw_digest(raw).map_err(|_| Error::Corrupt)?)
                || r.plan.step != raw.receipt.step
            {
                return Err(Error::Corrupt);
            }
        }
        codec::seal_bundle(bundle, &self.raw).map_err(|_| Error::Invalid)
    }

    /// Finish the explicit campaign using SQL history, actual scoped CAS
    /// readback and independently authenticated provenance. No historical
    /// archive is promoted and no strategy is enabled or admitted here.
    #[allow(clippy::too_many_arguments)]
    pub async fn finalize_stored<T: Authority>(
        &self, bundle: super::collector::Bundle, provenance_id: Digest,
        store: &mut impl evidence::RootStore, authority: &mut T,
        verifier: impl codec::Authority, collection: super::collector::CollectionPolicy,
        assessment: evidence::Assessment<'_>, clock: &mut impl FnMut() -> u64,
        refresh: &mut impl FnMut() -> Option<PollSnapshot>,
    ) -> Result<evidence::Finalized, evidence::FinalizeError> {
        use evidence::FinalizeError as F;
        if self.uncertain || self.active.is_some() {
            return Err(F::Trial(Error::RecoveryRequired));
        }
        if self.campaign.state() != runner::State::Complete
            || assessment.goal() != self.campaign.spec().manifest.goal
            || bundle.manifest != self.campaign.spec().manifest
            || !super::present(provenance_id) || collection.max_age == 0
        {
            return Err(F::Binding);
        }
        let mut last = 0;
        // The host can return None to signal revocation or cancellation.
        // Each read is at a safe boundary, never interrupting a durable write.
        let mut boundary = |authority: &mut T| -> Result<u64, F> {
            let fresh = refresh().ok_or(F::Trial(Error::Unauthorized))?;
            let now = clock();
            if now < last { return Err(F::Expired); }
            self.live(&fresh.catalog, &fresh.settings, fresh.manifest, now, collection.max_age)?;
            if fresh.catalog.capability(fresh.manifest.key) != Some(bundle.support) {
                return Err(F::Binding);
            }
            if !authority.global_ready(self.journal.boot, self.pool_snapshot) {
                return Err(F::Trial(Error::Unauthorized));
            }
            last = now;
            Ok(now)
        };
        boundary(authority)?;
        let (sealed, bytes) = self.seal(bundle).await?;
        let archive = self.journal.archive_stored(self.campaign.review(), store).await?;
        if archive.boot != self.journal.boot || archive.raw != self.raw {
            return Err(F::Integrity);
        }
        boundary(authority)?;
        let root = evidence::Root::new(sealed, bytes)?;
        if !store.persist_root(&root).await { return Err(F::Storage); }
        let stored = store.read_root(root.scope(), root.digest(), root.bytes().len())
            .await.ok_or(F::Storage)?;
        if stored != root.bytes() { return Err(F::Integrity); }
        let now = boundary(authority)?;
        let mut verified = codec::CasVerifier::new(root.scope(), root.digest(),
            provenance_id, stored, verifier).map_err(F::Codec)?;
        let collected = super::collector::collect(&self.campaign, sealed, &archive.raw,
            collection, &mut verified, now).map_err(F::Collection)?;
        // A synchronous verifier may still observe a changed host state.
        // Assess using the latest clock and recheck freshness in the evaluator.
        let now = boundary(authority)?;
        evidence::Finalized::assess(sealed, collected, assessment, now,
            self.campaign.spec(), self.journal.boot, self.pool_snapshot, collection.max_age)
    }

    fn ticket(r: &Record) -> Result<adapter::Ticket, Error> {
        Ok(adapter::Ticket {
            step: r.plan.step,
            reservation: r.reservation,
            execution: r.execution.ok_or(Error::Drift)?,
        })
    }
    fn live(
        &self,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        now: u64,
        max_age: u64,
    ) -> Result<(), Error> {
        let s = self.campaign.spec();
        if current != s.manifest
            || catalog.revision() != s.catalog_revision
            || settings.revision() != s.settings_revision
        {
            return Err(Error::Drift);
        }
        if now >= s.deadline {
            return Err(Error::Expired);
        }
        if settings.effective(current.key, catalog, now, max_age) == Mode::Off {
            return Err(Error::Disabled);
        }
        Ok(())
    }
    /// Persist intent before physical start; any cancellation at an await after
    /// accounting reserve leaves this supervisor fenced. No automatic retry.
    #[allow(clippy::too_many_arguments)]
    pub async fn start(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        plan: Plan,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<adapter::Ticket, Error> {
        // The baseline remains independent; a candidate must consume a
        // reviewed topology. Historical records without placement are readable
        // for recovery, never a means to start another candidate.
        if plan.placement.is_some()
            || matches!(
                plan.route()?,
                Route::Experimental(Kind::HybridPlacement | Kind::Tensor)
            )
        {
            return Err(Error::Unauthorized);
        }
        self.start_inner(
            ledger, catalog, settings, current, plan, authority, now, max_age,
            &mut || now, None::<&mut fn() -> Option<PollSnapshot>>,
        )
        .await
    }

    /// Live host launch path. Refresh after SQL preflight, durable intent and
    /// durable acknowledgement; no physical start under a stale permit.
    /// The compatibility start API is only for immutable input/clock fixtures.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_refreshed(
        &mut self,
        ledger: &mut planning::Ledger,
        initial: &PollSnapshot,
        plan: Plan,
        authority: &mut impl Authority,
        clock: &mut impl FnMut() -> u64,
        max_age: u64,
        refresh: &mut impl FnMut() -> Option<PollSnapshot>,
    ) -> Result<adapter::Ticket, Error> {
        if plan.placement.is_some()
            || matches!(plan.route()?, Route::Experimental(Kind::HybridPlacement | Kind::Tensor))
        {
            return Err(Error::Unauthorized);
        }
        let now = clock();
        self.start_inner(ledger, &initial.catalog, &initial.settings, initial.manifest,
            plan, authority, now, max_age, clock, Some(refresh)).await
    }

    /// The topology digest becomes part of the durable trial reservation and
    /// the adapter ticket. One reserve, one journal intent, one start.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_placement(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        plan: Plan,
        placement: placement::Placement,
        placement_authority: &mut impl placement::Authority,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<adapter::Ticket, Error> {
        self.check_placement(catalog, settings, current, &plan, placement,
            placement_authority, now, max_age)?;
        self.start_inner(
            ledger, catalog, settings, current, plan, authority, now, max_age,
            &mut || now, None::<&mut fn() -> Option<PollSnapshot>>,
        )
        .await
    }

    /// Placement variant of the live launch path. The exact reviewed topology
    /// remains mandatory and its validity bounds the reservation deadline.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_placement_refreshed(
        &mut self,
        ledger: &mut planning::Ledger,
        initial: &PollSnapshot,
        plan: Plan,
        placement: placement::Placement,
        placement_authority: &mut impl placement::Authority,
        authority: &mut impl Authority,
        clock: &mut impl FnMut() -> u64,
        max_age: u64,
        refresh: &mut impl FnMut() -> Option<PollSnapshot>,
    ) -> Result<adapter::Ticket, Error> {
        let now = clock();
        self.check_placement(&initial.catalog, &initial.settings, initial.manifest,
            &plan, placement, placement_authority, now, max_age)?;
        self.start_inner(ledger, &initial.catalog, &initial.settings, initial.manifest,
            plan, authority, now, max_age, clock, Some(refresh)).await
    }

    #[allow(clippy::too_many_arguments)]
    fn check_placement(
        &self, catalog: &Catalog, settings: &Settings, current: Manifest,
        plan: &Plan, placement: placement::Placement,
        placement_authority: &mut impl placement::Authority, now: u64, max_age: u64,
    ) -> Result<(), Error> {
        if self.uncertain {
            return Err(Error::RecoveryRequired);
        }
        if self.active.is_some() || self.campaign.state() != runner::State::Ready {
            return Err(Error::Busy);
        }
        self.live(catalog, settings, current, now, max_age)?;
        let binding = placement.binding();
        if !matches!(
            plan.route()?,
            Route::Experimental(Kind::HybridPlacement | Kind::Tensor)
        ) || binding.key != current.key
            || plan.manifest != current
            || plan.placement != Some(binding.plan_digest)
            || binding.review != plan.approval
            || binding.snapshot != plan.pool_snapshot
        {
            return Err(Error::Drift);
        }
        if plan.deadline > placement.valid_until() {
            return Err(Error::Expired);
        }
        let reservation = placement
            .into_reservation(now, placement_authority)
            .map_err(Error::Placement)?;
        let review = reservation.review;
        if review.attempt != plan.step.campaign
            || review.key != current.key
            || review.pool_snapshot != plan.pool_snapshot
            || review.job != plan.job
            || review.catalog_revision != plan.catalog_revision
            || review.settings_revision != plan.settings_revision
            || review.expires_at != plan.deadline
            || review.plan != binding.plan_digest
            || reservation.demands != plan.ledger_demands()
        {
            return Err(Error::Drift);
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn start_boundary<F: FnMut() -> Option<PollSnapshot>>(
        &self, catalog: &Catalog, settings: &Settings, current: Manifest,
        plan: &Plan, previous: u64, max_age: u64,
        clock: &mut impl FnMut() -> u64, refresh: &mut Option<&mut F>,
    ) -> Result<(u64, Option<PollSnapshot>), Error> {
        let snapshot = match refresh.as_mut() {
            Some(read) => Some(read().ok_or(Error::Unauthorized)?),
            None => None,
        };
        let now = clock();
        if now < previous || now >= plan.deadline { return Err(Error::Expired); }
        match snapshot.as_ref() {
            Some(s) => self.live(&s.catalog, &s.settings, s.manifest, now, max_age)?,
            None => self.live(catalog, settings, current, now, max_age)?,
        }
        Ok((now, snapshot))
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_inner<F: FnMut() -> Option<PollSnapshot>>(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        plan: Plan,
        authority: &mut impl Authority,
        mut now: u64,
        max_age: u64,
        clock: &mut impl FnMut() -> u64,
        mut refresh: Option<&mut F>,
    ) -> Result<adapter::Ticket, Error> {
        if self.uncertain {
            return Err(Error::RecoveryRequired);
        }
        if self.active.is_some() || self.campaign.state() != runner::State::Ready {
            return Err(Error::Busy);
        }
        self.live(catalog, settings, current, now, max_age)?;
        if !authority.global_ready(self.journal.boot, self.pool_snapshot)
            || !self.journal.unresolved().await?.is_empty()
        {
            return Err(Error::RecoveryRequired);
        }
        let s = self.campaign.spec();
        if plan.scope != self.journal.scope
            || plan.boot != self.journal.boot
            || plan.pool_snapshot != self.pool_snapshot
            || plan.manifest != current
            || plan.approval != self.approval
            || plan.catalog_revision != s.catalog_revision
            || plan.settings_revision != s.settings_revision
            || plan.deadline > s.deadline
            || self.campaign.steps().get(self.campaign.receipts().len()) != Some(&plan.step)
        {
            return Err(Error::Drift);
        }
        if now >= plan.deadline {
            return Err(Error::Expired);
        }
        let reservation = plan.digest()?;
        let route = plan.route()?;
        self.journal
            .preflight(&self.campaign, &self.raw, &plan)
            .await?;
        let (after, fresh) = self.start_boundary(catalog, settings, current, &plan,
            now, max_age, clock, &mut refresh)?;
        now = after;
        if !authority.global_ready(self.journal.boot, self.pool_snapshot)
            || !authority.authorize(&plan, route, reservation)
        {
            return Err(Error::Unauthorized);
        }
        let (dispatch_catalog, dispatch_settings, dispatch_manifest) = match fresh.as_ref() {
            Some(s) => (&s.catalog, &s.settings, s.manifest),
            None => (catalog, settings, current),
        };
        ledger
            .reserve(plan.job, &plan.ledger_demands())
            .map_err(Error::Ledger)?;
        if let Err(e) = self
            .campaign
            .dispatch(dispatch_catalog, dispatch_settings, dispatch_manifest, now, max_age)
        {
            ledger.release(plan.job, true).map_err(Error::Ledger)?;
            return Err(Error::Runner(e));
        }
        let r = Record {
            plan,
            reservation,
            state: State::Intent,
            execution: None,
            raw: None,
            cleanup: None,
        };
        self.active = Some(r.clone());
        self.uncertain = true;
        self.journal.insert(&r).await?;
        // No physical dispatch until the durable intent and a new live
        // snapshot/clock agree. Even a confirmed local no-dispatch is kept
        // Unknown until the independent cleanup authority reconciles it.
        let launch = self.start_boundary(catalog, settings, current, &r.plan,
            now, max_age, clock, &mut refresh).and_then(|(at, _)| {
            self.campaign.observe_poll(at).map_err(Error::Runner)?;
            Ok(at)
        });
        if launch.is_err()
            || !authority.global_ready(self.journal.boot, self.pool_snapshot)
            || !authority.authorize(&r.plan, route, reservation)
        {
            self.campaign.cancel().map_err(Error::Runner)?;
            let next = r.transition(State::Unknown, None, None, None)?;
            self.journal.replace(&r, &next).await?;
            self.active = Some(next);
            return Err(launch.err().unwrap_or(Error::Unauthorized));
        }
        now = launch?;
        let start = match ledger.active_allocation(r.plan.job, &r.plan.ledger_demands()) {
            Ok(allocation) => self.adapter.start_reserved(
                r.plan.step, reservation, &allocation, r.plan.deadline,
            ),
            Err(_) => Err(adapter::StartError::Unknown),
        };
        match start {
            Ok(t)
                if t.step == r.plan.step
                    && t.reservation == reservation
                    && super::present(t.execution)
                    && !self.seen.contains(&t.execution)
                    && authority.started(&r, t) =>
            {
                let next = r.transition(State::Running, Some(t.execution), None, None)?;
                // Retain the actual ticket even if the durable acknowledgement fails.
                self.active = Some(next.clone());
                if let Err(e) = self.journal.replace(&r, &next).await {
                    self.adapter.request_stop(t);
                    self.campaign.cancel().map_err(Error::Runner)?;
                    return Err(e);
                }
                self.seen.insert(t.execution);
                self.uncertain = false;
                // The Running acknowledgement itself awaited durable SQL.
                // Do not hand out a live ticket after cancellation/expiry.
                let ack = self.start_boundary(catalog, settings, current, &r.plan,
                    now, max_age, clock, &mut refresh).and_then(|(at, _)| {
                    self.campaign.observe_poll(at).map_err(Error::Runner)
                });
                if ack.is_err()
                    || !authority.global_ready(self.journal.boot, self.pool_snapshot)
                    || !authority.authorize(&r.plan, route, reservation)
                {
                    self.stop().await?;
                    return Err(ack.err().unwrap_or(Error::Unauthorized));
                }
                Ok(t)
            }
            Ok(t)
                if t.step == r.plan.step && t.reservation == reservation
                    && super::present(t.execution) && !self.seen.contains(&t.execution) =>
            {
                // A correlated but unauthorized ACK may already have caused
                // physical effects. Keep the actual ticket for reconciliation
                // and stop it; never release the accounting reservation here.
                self.adapter.request_stop(t);
                self.campaign.cancel().map_err(Error::Runner)?;
                let next = r.transition(State::Unknown, Some(t.execution), None, None)?;
                self.active = Some(next.clone());
                self.journal.replace(&r, &next).await?;
                Err(Error::Uncertain)
            }
            Err(adapter::StartError::NoEffect) => {
                self.campaign.cancel().map_err(Error::Runner)?;
                let Some(cleanup) = authority
                    .no_effect(&r)
                    .filter(|d| super::present(*d) && !self.seen.contains(d))
                else {
                    let next = r.transition(State::Unknown, None, None, None)?;
                    self.journal.replace(&r, &next).await?;
                    self.active = Some(next);
                    return Err(Error::Uncertain);
                };
                let next = r.transition(State::Cancelled, None, None, Some(cleanup))?;
                self.journal.replace(&r, &next).await?;
                ledger.release(r.plan.job, true).map_err(Error::Ledger)?;
                self.campaign
                    .confirm_no_effect(r.plan.step)
                    .map_err(Error::Runner)?;
                self.active = None;
                self.uncertain = false;
                Err(Error::Invalid)
            }
            _ => {
                self.campaign.cancel().map_err(Error::Runner)?;
                let next = r.transition(State::Unknown, None, None, None)?;
                self.journal.replace(&r, &next).await?;
                self.active = Some(next);
                Err(Error::Uncertain)
            }
        }
    }
    /// Rechecks flags and deadline on every poll; no subsequent step is
    /// dispatched until exact raw evidence and cleanup are durably recorded.
    #[allow(clippy::too_many_arguments)]
    pub async fn poll(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        authority: &mut impl Authority,
        now: u64,
        max_age: u64,
    ) -> Result<bool, Error> {
        self.poll_inner(ledger, catalog, settings, current, authority,
            None::<&mut evidence::Legacy>, &mut || now, max_age,
            None::<&mut fn() -> Option<PollSnapshot>>).await
    }

    /// Explicit asynchronous CAS path. Authority still authenticates physical
    /// completion/cleanup; the sink must persist and read back canonical bytes
    /// before the SQL Finished transition or accounting release.
    /// This compatibility path is for immutable input snapshots only. Hosts
    /// with revocable settings or cancellation must use poll_stored_refreshed.
    #[allow(clippy::too_many_arguments)]
    pub async fn poll_stored(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        authority: &mut impl Authority,
        store: &mut impl evidence::Store,
        clock: &mut impl FnMut() -> u64,
        max_age: u64,
    ) -> Result<bool, Error> {
        self.poll_inner(ledger, catalog, settings, current, authority,
            Some(store), clock, max_age, None::<&mut fn() -> Option<PollSnapshot>>).await
    }

    /// Stored poll with an explicit post-I/O authorization boundary.
    /// The host supplies fresh catalog/settings/manifest (or None if revoked,
    /// cancelled or unavailable). Never drops an in-flight durable CAS write.
    #[allow(clippy::too_many_arguments)]
    pub async fn poll_stored_refreshed(
        &mut self,
        ledger: &mut planning::Ledger,
        initial: &PollSnapshot,
        authority: &mut impl Authority,
        store: &mut impl evidence::Store,
        clock: &mut impl FnMut() -> u64,
        max_age: u64,
        refresh: &mut impl FnMut() -> Option<PollSnapshot>,
    ) -> Result<bool, Error> {
        self.poll_inner(ledger, &initial.catalog, &initial.settings, initial.manifest,
            authority, Some(store), clock, max_age, Some(refresh)).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn poll_inner<S: evidence::Store, F: FnMut() -> Option<PollSnapshot>>(
        &mut self,
        ledger: &mut planning::Ledger,
        catalog: &Catalog,
        settings: &Settings,
        current: Manifest,
        authority: &mut impl Authority,
        store: Option<&mut S>,
        clock: &mut impl FnMut() -> u64,
        max_age: u64,
        refresh: Option<&mut F>,
    ) -> Result<bool, Error> {
        let mut now = clock();
        if self.uncertain {
            return Err(Error::RecoveryRequired);
        }
        let r = self.active.clone().ok_or(Error::Busy)?;
        let t = Self::ticket(&r)?;
        if self.live(catalog, settings, current, now, max_age).is_err()
            || now >= r.plan.deadline
            || !authority.global_ready(self.journal.boot, self.pool_snapshot)
            || self.campaign.observe_poll(now).is_err()
        {
            self.stop().await?;
            return Err(Error::Uncertain);
        }
        match self.adapter.poll(t) {
            adapter::Poll::Pending => Ok(false),
            adapter::Poll::Unknown => {
                self.stop().await?;
                Err(Error::Uncertain)
            }
            adapter::Poll::Finished(raw) => {
                let raw = *raw;
                if raw.receipt.step != t.step
                    || raw.actual_variant != t.step.variant
                    || !raw.receipt.cleanup_confirmed
                    || raw.receipt.observed_at >= r.plan.deadline
                {
                    self.stop().await?;
                    return Err(Error::Drift);
                }
                // Bound the campaign's retained raw evidence before accepting
                // another receipt. Leave room for the canonical bundle header.
                let samples = self.samples.checked_add(raw.ttft_samples_micros.len());
                if raw.ttft_samples_micros.len() > super::collector::MAX_TTFT_PER_RUN
                    || raw.peaks.len() > super::collector::MAX_DOMAINS
                {
                    self.stop().await?;
                    return Err(Error::Invalid);
                }
                let encoded =
                    codec::encode("f24-raw-receipt", &raw, provenance::MAX_ARTIFACT_BYTES);
                let (digest, bytes) = match encoded {
                    Ok(bytes)
                        if samples.is_some_and(|n| n <= super::collector::MAX_TTFT_TOTAL)
                            && raw.ttft_samples_micros.len()
                                <= super::collector::MAX_TTFT_PER_RUN
                            && raw.peaks.len() <= super::collector::MAX_DOMAINS =>
                    {
                        let d = codec::hash(&bytes);
                        match self.raw_bytes.checked_add(bytes.len()) {
                            Some(n)
                                if n <= codec::MAX_BUNDLE_BYTES - 64 * 1024
                                    && !self.seen.contains(&d)
                                    && !self.seen.contains(&raw.receipt.trace) =>
                            {
                                (d, n)
                            }
                            _ => {
                                self.stop().await?;
                                return Err(Error::Invalid);
                            }
                        }
                    }
                    _ => {
                        self.stop().await?;
                        return Err(Error::Invalid);
                    }
                };
                let verified = if store.is_some() {
                    authority.verify_finished_for_storage(&r, t, &raw, digest)
                } else {
                    authority.finished(&r, t, &raw, digest)
                };
                let Some(cleanup) = verified.filter(|d| {
                    super::present(*d)
                        && !self.seen.contains(d)
                        && *d != digest
                        && *d != raw.receipt.trace
                }) else {
                    self.stop().await?;
                    return Err(Error::Unauthorized);
                };
                if let Some(store) = store {
                    let object = match evidence::Object::new(&r, t, &raw, digest) {
                        Ok(object) => object,
                        Err(e) => {
                            self.stop().await?;
                            return Err(e);
                        }
                    };
                    // A cancelled or ambiguous asynchronous storage operation
                    // leaves this supervisor fenced. No polling/relaunch or
                    // release of credits until explicit recovery.
                    self.uncertain = true;
                    let stored = store.persist(&object).await;
                    self.uncertain = false;
                    // Read a fresh host snapshot after the await. A removed
                    // review, unavailable catalog or stop signal must not
                    // publish Finished just because the bytes reached CAS.
                    let refreshed = match refresh {
                        Some(refresh) if stored => match refresh() {
                            Some(snapshot) => Some(snapshot),
                            None => {
                                self.stop().await?;
                                return Err(Error::Unauthorized);
                            }
                        },
                        _ => None,
                    };
                    let after = clock();
                    let live = match refreshed.as_ref() {
                        Some(s) => self.live(&s.catalog, &s.settings, s.manifest, after, max_age),
                        None => self.live(catalog, settings, current, after, max_age),
                    };
                    if !stored || after < now || after >= r.plan.deadline
                        || live.is_err()
                        || !authority.global_ready(self.journal.boot, self.pool_snapshot)
                        || !authority.authorize(&r.plan, r.plan.route()?, r.reservation)
                        || authority.verify_finished_for_storage(&r, t, &raw, digest) != Some(cleanup)
                    {
                        self.stop().await?;
                        return Err(Error::Unauthorized);
                    }
                    now = after;
                }
                if let Err(e) = self.campaign.finish(raw.receipt, now) {
                    self.stop().await?;
                    return Err(Error::Runner(e));
                }
                self.uncertain = true;
                let next = r.transition(
                    State::Finished,
                    Some(t.execution),
                    Some(digest),
                    Some(cleanup),
                )?;
                self.journal.replace(&r, &next).await?;
                ledger.release(r.plan.job, true).map_err(Error::Ledger)?;
                self.seen.insert(cleanup);
                self.seen.insert(digest);
                self.seen.insert(raw.receipt.trace);
                self.samples = samples.ok_or(Error::Invalid)?;
                self.raw_bytes = bytes;
                self.raw.push(raw);
                self.active = None;
                self.uncertain = false;
                Ok(true)
            }
        }
    }
    pub async fn stop(&mut self) -> Result<(), Error> {
        if self.uncertain {
            let _ = self.request_stop_only();
            return Err(Error::RecoveryRequired);
        }
        let Some(r) = self.active.clone() else {
            self.campaign.cancel().map_err(Error::Runner)?;
            return Ok(());
        };
        self.uncertain = true;
        if let Ok(t) = Self::ticket(&r) {
            self.adapter.request_stop(t);
        }
        if self.campaign.state() != runner::State::Unknown {
            self.campaign.cancel().map_err(Error::Runner)?;
        }
        let next = r.transition(State::Unknown, r.execution, None, None)?;
        self.journal.replace(&r, &next).await?;
        self.active = Some(next);
        Ok(())
    }
    /// Current-boot reconciliation only for a known committed Unknown record.
    /// Ambiguous DB commits require the global host recovery procedure instead.
    pub async fn reconcile(
        &mut self,
        ledger: &mut planning::Ledger,
        receipt: Digest,
        authority: &mut impl Authority,
    ) -> Result<(), Error> {
        let r = self.active.clone().ok_or(Error::Busy)?;
        if !self.uncertain
            || r.state != State::Unknown
            || self.campaign.state() != runner::State::Unknown
        {
            return Err(Error::RecoveryRequired);
        }
        if !super::present(receipt)
            || self.seen.contains(&receipt)
            || !authority.cleanup(&r, self.journal.boot, receipt)
        {
            return Err(Error::Unauthorized);
        }
        let next = r.transition(State::Cancelled, r.execution, None, Some(receipt))?;
        self.journal.replace(&r, &next).await?;
        ledger.release(r.plan.job, true).map_err(Error::Ledger)?;
        self.campaign
            .reconcile(r.plan.step, receipt)
            .map_err(Error::Runner)?;
        self.active = None;
        self.uncertain = false;
        Ok(())
    }
}
