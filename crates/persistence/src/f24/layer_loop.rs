//! Instance-bound, explicit Linux trial orchestration for a trusted host.
//! Owns the paired F24 supervisor/F20 recovery handle, never a new ledger.
 //! No task spawning, automatic startup, IPC, or physical authority.
use super::{Bound, Project, trial, runner, Digest};
use ai_performance::{experiments::campaign::{Kind, adapter::{Adapter, Ticket}}, planning};
use ai_runtime_llamacpp::{
    f24_receipts::joint::{
        Error as JointError, adapter::{LayerAdapter, Recovery, store::{StoreHost,
            node::{NodePhysical, local::{Backend, LocalService}}}},
    },
    rpc_store::{self, RunStore},
};
use std::time::Duration;
use tokio::{sync::watch, time::{Instant, MissedTickBehavior}};

type Physical<S> = NodePhysical<LocalService<S>>;
type Host<S> = StoreHost<Physical<S>>;
type Runtime<S, B> = LayerAdapter<Host<S>, B>;

#[derive(Debug)]
pub enum Cause {
    Binding,
    Metadata(super::Error),
    Store(rpc_store::Error),
    Runtime(JointError),
    Trial(trial::Error),
    Cancelled,
    Deadline,
    Snapshot,
    CampaignFailed,
    Finalize(trial::evidence::FinalizeError),
}
#[derive(Debug)]
pub struct Failure {
    pub cause: Cause,
    /// If Some, the stop/Unknown SQL transition itself was unconfirmed.
    pub stop_error: Option<trial::Error>,
}
impl From<Cause> for Failure {
    fn from(cause: Cause) -> Self { Self { cause, stop_error: None } }
}

#[derive(Debug, Clone, Copy)]
pub struct Timing {
    pub poll: Duration,
    pub wall_budget: Duration,
    pub max_age: u64,
}
impl Timing {
    fn valid(self) -> bool {
        self.poll >= Duration::from_millis(10) && self.poll <= Duration::from_millis(250)
            && self.wall_budget >= self.poll && self.wall_budget <= Duration::from_secs(7200)
            && self.max_age > 0
    }
}

/// Caller obtains a fresh authoritative catalog/settings/manifest snapshot
/// on each tick. No persisted review is silently treated as a live permit.
pub type Snapshot = trial::PollSnapshot;

pub struct LayerTrials<'a, S: Backend, B: Adapter> {
    supervisor: Bound<'a, trial::Supervisor<Runtime<S, B>>>,
    recovery: Recovery<Host<S>, B>,
}
impl Project<'_> {
    /// The run store is derived from this leased instance, not a path
    /// provided by the caller. Construct both handles together so a
    /// supervisor cannot accidentally drive another trial's I/O.
    pub fn layer_trials<S: Backend, B: Adapter>(
        &mut self, run: runner::Campaign, physical: Physical<S>, baseline: B,
        approval: Digest, snapshot: Digest,
    ) -> Result<LayerTrials<'_, S, B>, Cause> {
        let manifest = run.spec().manifest;
        if manifest.key.scope != self.scope || manifest.key.kind != Kind::Layer
            || manifest.custom_stage {
            return Err(Cause::Binding);
        }
        let store = RunStore::open(self.instance.instance_directory()).map_err(Cause::Store)?;
        let (adapter, recovery) = LayerAdapter::new(manifest, StoreHost::new(store, physical), baseline)
            .map_err(Cause::Runtime)?;
        let supervisor = self.trials(run, adapter, approval, snapshot).map_err(Cause::Metadata)?;
        Ok(LayerTrials { supervisor, recovery })
    }
}

fn running_ticket(record: &trial::Record) -> Result<Ticket, Cause> {
    if record.state != trial::State::Running || record.plan.digest().map_err(Cause::Trial)? != record.reservation
        || !matches!(record.plan.route().map_err(Cause::Trial)?,
            trial::Route::StableBaseline | trial::Route::Experimental(Kind::Layer)) {
        return Err(Cause::Binding);
    }
    let execution = record.execution.filter(|d| *d != [0; 32] && *d != record.reservation)
        .ok_or(Cause::Binding)?;
    Ok(Ticket { step: record.plan.step, execution, reservation: record.reservation })
}
fn cancelled(rx: &watch::Receiver<bool>) -> bool {
    *rx.borrow() || rx.has_changed().is_err()
}
fn check_time(cancel: &watch::Receiver<bool>, wall: Instant, now: u64, deadline: u64)
    -> Result<(), Cause> {
    if cancelled(cancel) { return Err(Cause::Cancelled); }
    if Instant::now() >= wall || now >= deadline { return Err(Cause::Deadline); }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
async fn poll<A: Adapter>(
    supervisor: &mut trial::Supervisor<A>, ledger: &mut planning::Ledger,
    authority: &mut impl trial::Authority, evidence: &mut impl trial::evidence::Store,
    snapshot: &mut impl FnMut() -> Option<Snapshot>, clock: &mut impl FnMut() -> u64,
    max_age: u64, ticket: Ticket, wall: Instant, cancel: &watch::Receiver<bool>,
) -> Result<bool, Cause> {
    let record = supervisor.active().ok_or(Cause::Binding)?;
    if running_ticket(record)? != ticket { return Err(Cause::Binding); }
    let s = snapshot().ok_or(Cause::Snapshot)?;
    check_time(cancel, wall, clock(), record.plan.deadline)?;
    let mut refresh = || {
        if cancelled(cancel) || Instant::now() >= wall { return None; }
        let fresh = snapshot()?;
        if cancelled(cancel) || Instant::now() >= wall { return None; }
        Some(fresh)
    };
    supervisor.poll_stored_refreshed(ledger, &s, authority, evidence, clock,
        max_age, &mut refresh).await.map_err(Cause::Trial)
}

impl<S: Backend, B: Adapter> LayerTrials<'_, S, B> {
    /// The existing trial API remains responsible for reserve/intent/start,
    /// baseline polling, seal and explicit reconciliation.
    pub fn supervisor(&self) -> &trial::Supervisor<Runtime<S, B>> { &self.supervisor }
    pub fn supervisor_mut(&mut self) -> &mut trial::Supervisor<Runtime<S, B>> { &mut self.supervisor }

    /// Explicit start of one reviewed baseline/Layer step with fresh host
    /// snapshots across SQL boundaries. No implicit next-step scheduling.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_step(
        &mut self, ledger: &mut planning::Ledger, plan: trial::Plan,
        authority: &mut impl trial::Authority,
        snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64, timing: Timing, cancel: &watch::Receiver<bool>,
    ) -> Result<Ticket, Cause> {
        if !timing.valid() { return Err(Cause::Binding); }
        self.start_step_until(ledger, plan, authority, snapshot, clock, timing,
            cancel, Instant::now() + timing.wall_budget).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn start_step_until(
        &mut self, ledger: &mut planning::Ledger, plan: trial::Plan,
        authority: &mut impl trial::Authority,
        snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64, timing: Timing, cancel: &watch::Receiver<bool>,
        wall: Instant,
    ) -> Result<Ticket, Cause> {
        check_time(cancel, wall, clock(), plan.deadline)?;
        let initial = snapshot().ok_or(Cause::Snapshot)?;
        check_time(cancel, wall, clock(), plan.deadline)?;
        let mut refresh = || {
            if cancelled(cancel) || Instant::now() >= wall { return None; }
            let fresh = snapshot()?;
            if cancelled(cancel) || Instant::now() >= wall { return None; }
            Some(fresh)
        };
        let result = self.supervisor.start_refreshed(ledger, &initial, plan, authority,
            clock, timing.max_age, &mut refresh).await;
        if result.is_err() && self.supervisor.requires_recovery() {
            let _ = self.supervisor.request_stop_only();
        }
        result.map_err(Cause::Trial)
    }

    /// Drive the complete, explicitly reviewed worklist from its beginning.
    /// No generated plans, resumed prefixes, automatic retries or new ledger.
    /// All steps share one wall deadline. Stable baseline uses only its own
    /// adapter; candidate work uses the paired F20 HTTP/physical lifecycle.
    /// Complete is not eligibility: sealing and evaluation stay separate.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_campaign(
        &mut self, plans: &[trial::Plan], ledger: &mut planning::Ledger,
        authority: &mut impl trial::Authority, evidence: &mut impl trial::evidence::Store,
        snapshot: &mut impl FnMut() -> Option<Snapshot>, clock: &mut impl FnMut() -> u64,
        timing: Timing, cancel: &mut watch::Receiver<bool>,
    ) -> Result<usize, Failure> {
        if !timing.valid() { return Err(Cause::Binding.into()); }
        self.supervisor.validate_worklist(plans).map_err(Cause::Trial)?;
        let wall = Instant::now() + timing.wall_budget;
        for plan in plans {
            check_time(cancel, wall, clock(), plan.deadline)?;
            self.start_step_until(ledger, plan.clone(), authority, snapshot, clock,
                timing, cancel, wall).await?;
            self.drive_step_until(ledger, authority, evidence, snapshot, clock,
                timing, cancel, wall).await?;
            if self.supervisor.campaign().state() == runner::State::Failed {
                return Err(Cause::CampaignFailed.into());
            }
        }
        let run = self.supervisor.campaign();
        if run.state() != runner::State::Complete || run.receipts().len() != plans.len()
            || self.supervisor.raw().len() != plans.len() || self.supervisor.active().is_some()
            || self.supervisor.requires_recovery()
        {
            return Err(Cause::Binding.into());
        }
        Ok(plans.len())
    }

    /// Close a completed campaign under an explicit independent finalization
    /// wall budget. Cancel signals are sampled at safe I/O boundaries.
    /// Drop this handle before Project::register_finalized; no admission.
    #[allow(clippy::too_many_arguments)]
    pub async fn finalize_campaign(
        &self, bundle: ai_performance::experiments::campaign::collector::Bundle,
        provenance: Digest, store: &mut impl trial::evidence::RootStore,
        authority: &mut impl trial::Authority,
        verifier: impl ai_performance::experiments::campaign::codec::Authority,
        collection: ai_performance::experiments::campaign::collector::CollectionPolicy,
        assessment: trial::evidence::Assessment<'_>,
        snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64,
        wall_budget: Duration, cancel: &watch::Receiver<bool>,
    ) -> Result<trial::evidence::Finalized, Cause> {
        if wall_budget.is_zero() || wall_budget > Duration::from_secs(7200) {
            return Err(Cause::Binding);
        }
        let wall = Instant::now() + wall_budget;
        let deadline = self.supervisor.campaign().spec().deadline;
        check_time(cancel, wall, clock(), deadline)?;
        let mut refresh = || {
            if cancelled(cancel) || Instant::now() >= wall { return None; }
            let fresh = snapshot()?;
            if cancelled(cancel) || Instant::now() >= wall { return None; }
            Some(fresh)
        };
        self.supervisor.finalize_stored(bundle, provenance, store, authority, verifier,
            collection, assessment, clock, &mut refresh).await.map_err(Cause::Finalize)
    }

    /// Drive exactly one already started experimental candidate. No implicit
    /// start or next step. Keep normal polling while one HTTP future awaits.
    /// Never select/drop a SQL or CAS write in response to cancellation:
    /// cancellation is handled at the next safe boundary. If the enclosing
    /// future is forcibly dropped, durable recovery remains mandatory.
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_candidate(
        &mut self, ledger: &mut planning::Ledger, authority: &mut impl trial::Authority,
        evidence: &mut impl trial::evidence::Store, snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64, timing: Timing, cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), Failure> {
        let record = self.supervisor.active().ok_or(Cause::Binding)?;
        if record.plan.route().map_err(Cause::Trial)? != trial::Route::Experimental(Kind::Layer) {
            return Err(Cause::Binding.into());
        }
        self.drive_step(ledger, authority, evidence, snapshot, clock, timing, cancel).await
    }

    /// Poll either exact route. Baseline never invokes candidate HTTP I/O.
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_step(
        &mut self, ledger: &mut planning::Ledger, authority: &mut impl trial::Authority,
        evidence: &mut impl trial::evidence::Store, snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64, timing: Timing, cancel: &mut watch::Receiver<bool>,
    ) -> Result<(), Failure> {
        let record = self.supervisor.active().ok_or(Cause::Binding)?;
        let _ = running_ticket(record)?;
        if !timing.valid() {
            // A correctly identified running trial must not be left live
            // merely because the caller supplied invalid polling limits.
            let stop_error = self.supervisor.stop().await.err();
            return Err(Failure { cause: Cause::Binding, stop_error });
        }
        self.drive_step_until(ledger, authority, evidence, snapshot, clock,
            timing, cancel, Instant::now() + timing.wall_budget).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn drive_step_until(
        &mut self, ledger: &mut planning::Ledger, authority: &mut impl trial::Authority,
        evidence: &mut impl trial::evidence::Store, snapshot: &mut impl FnMut() -> Option<Snapshot>,
        clock: &mut impl FnMut() -> u64, timing: Timing, cancel: &mut watch::Receiver<bool>,
        wall: Instant,
    ) -> Result<(), Failure> {
        let record = self.supervisor.active().ok_or(Cause::Binding)?;
        let ticket = running_ticket(record)?;
        let deadline = record.plan.deadline;
        let baseline = record.plan.route().map_err(Cause::Trial)? == trial::Route::StableBaseline;
        let mut ticks = tokio::time::interval(timing.poll);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        // Keep the entire work future inside this scope, so it is dropped
        // before asking the outer supervisor to stop.
        let result: Result<(), Cause> = async {
            loop {
                check_time(cancel, wall, clock(), deadline)?;
                if poll(&mut *self.supervisor, ledger, authority, evidence,
                    snapshot, clock, timing.max_age, ticket, wall, cancel).await? { return Ok(()); }
                check_time(cancel, wall, clock(), deadline)?;
                if baseline {
                    tokio::select! {
                        biased;
                        _ = cancel.changed() => {
                            if cancelled(cancel) { return Err(Cause::Cancelled); }
                        }
                        _ = tokio::time::sleep_until(wall) => return Err(Cause::Deadline),
                        _ = ticks.tick() => {}
                    }
                    continue;
                }
                let work = self.recovery.drive_local_io_once(ticket);
                tokio::pin!(work);
                loop {
                    tokio::select! {
                        biased;
                        _ = cancel.changed() => {
                            if cancelled(cancel) { return Err(Cause::Cancelled); }
                        }
                        _ = tokio::time::sleep_until(wall) => return Err(Cause::Deadline),
                        _ = ticks.tick() => {
                            check_time(cancel, wall, clock(), deadline)?;
                            if poll(&mut *self.supervisor, ledger, authority, evidence,
                                snapshot, clock, timing.max_age, ticket, wall, cancel).await? { return Ok(()); }
                        }
                        result = &mut work => {
                            result.map_err(Cause::Runtime)?;
                            break;
                        }
                    }
                }
                // Do not busy-loop when readiness or I/O is idle. Stop
                // signals still interrupt this wait.
                tokio::select! {
                    biased;
                    _ = cancel.changed() => {
                        if cancelled(cancel) { return Err(Cause::Cancelled); }
                    }
                    _ = tokio::time::sleep_until(wall) => return Err(Cause::Deadline),
                    _ = ticks.tick() => {}
                }
            }
        }.await;
        match result {
            Ok(()) => Ok(()), // SQL Finished and credits already returned.
            Err(cause) => {
                let stop_error = if self.supervisor.active().is_some_and(|r| r.state == trial::State::Running) {
                    self.supervisor.stop().await.err()
                } else {
                    if self.supervisor.requires_recovery() {
                        let _ = self.supervisor.request_stop_only();
                    }
                    None
                };
                Err(Failure { cause, stop_error })
            }
        }
    }

    /// Explicit bounded stop-only step. A positive F20 terminal return is
    /// NOT authorization to release F21 credits: use Supervisor::reconcile
    /// with independently authenticated cleanup. No automatic retry.
    pub fn drain(&self, ticket: Ticket) -> Result<bool, JointError> {
        self.recovery.drain(ticket)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn timing_has_explicit_bounds() {
        let good = Timing { poll: Duration::from_millis(50), wall_budget: Duration::from_secs(10), max_age: 1 };
        assert!(good.valid());
        assert!(!Timing { poll: Duration::ZERO, ..good }.valid());
        assert!(!Timing { wall_budget: Duration::ZERO, ..good }.valid());
        assert!(!Timing { max_age: 0, ..good }.valid());
    }
    #[tokio::test]
    async fn cancellation_and_deadline_are_fail_closed() {
        let (tx, rx) = watch::channel(false);
        let wall = Instant::now() + Duration::from_secs(1);
        assert!(check_time(&rx, wall, 1, 2).is_ok());
        assert!(matches!(check_time(&rx, wall, 2, 2), Err(Cause::Deadline)));
        tx.send_replace(true);
        assert!(matches!(check_time(&rx, wall, 1, 2), Err(Cause::Cancelled)));
        let (tx, rx) = watch::channel(false);
        drop(tx);
        assert!(matches!(check_time(&rx, wall, 1, 2), Err(Cause::Cancelled)));
    }
}
