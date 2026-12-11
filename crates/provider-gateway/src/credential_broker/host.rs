//! Principal service: serialized ownership of both durable journals.
//! An authenticated F01 exclusive lease and real OS/anchor backends must
//! already be held by the caller for the entire service lifetime. This
//! module does not obtain OS identity, mTLS or a cross-process lease.
//! Do not expose this service directly as IPC; callers must authenticate
//! users, peers and live observations before invoking it.
use super::{Access, Dispatch, Error as BrokerError, Grant, Hash, Live, Node, Operation, Outcome, Review,
    connector_adapter, git_adapter, native_adapter, maintenance, remote_result, supervised,
    journal::{DurableBroker, JournalError}};
use crate::credential_vault::{OsStore, Slot, Secret, journal::DurableVault, lifecycle::Rotation};
use ai_domain::{EvidenceId, JobId};
use crate::AccountKey;
use std::{sync::Arc, time::Duration};
use tokio::sync::{Mutex, watch};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Authority(JournalError), Unanchored, Recovery, Clock, StopFailed, Configuration }
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self { Self::Authority(e) }
}

/// No mutable journal references are exposed. A single host lock serializes
/// maintenance, grants, revocations and adapter effects in this process.
pub struct Service<B> {
    broker: DurableBroker,
    vault: DurableVault<B>,
    emergency: Vec<Grant>,
    requested: Vec<Grant>,
    git_outcome: Option<(Grant, Outcome)>,
}

impl<B: OsStore> Service<B> {
    pub fn new(broker: DurableBroker, vault: DurableVault<B>) -> Result<Self, Error> {
        if !broker.anchored() || !vault.anchored() { return Err(Error::Unanchored); }
        broker.check_pair(&vault)?;
        if broker.recovery_required() || vault.pending().is_some() { return Err(Error::Recovery); }
        Ok(Self { broker, vault, emergency: Vec::new(), requested: Vec::new(), git_outcome: None })
    }

    pub fn shared(self) -> Arc<Mutex<Self>> { Arc::new(Mutex::new(self)) }
    pub fn available(&self) -> bool { self.broker.available() }
    pub fn dispatch_held(&self) -> bool { self.broker.dispatch_held() }
    pub fn revisions(&self) -> (u64, u64) { (self.broker.revision(), self.vault.revision()) }
    pub fn inspect(&self, now: u64, warning_ms: u64) -> Result<Vec<crate::credential_vault::lifecycle::Status>, Error> {
        self.vault.inspect(now, warning_ms).map_err(|_| Error::Authority(JournalError::Vault))
    }

    fn fail_closed(&mut self) {
        for grant in self.broker.emergency_stop() {
            if !self.emergency.contains(&grant) { self.emergency.push(grant); }
        }
    }

    async fn verify(&mut self) -> Result<(), Error> {
        let result = async {
            self.broker.check_pair(&self.vault)?;
            self.broker.verify_current().await?;
            self.vault.verify_current().await.map_err(|_| JournalError::Vault)?;
            Ok::<(), JournalError>(())
        }.await;
        if let Err(e) = result { self.fail_closed(); return Err(e.into()); }
        Ok(())
    }

    /// The native session is verified through the official supervisor,
    /// never through a generic vault read. Git/connector operations on this
    /// service require a current registered local slot in addition to Live.
    fn admit(&self, now: u64, access: &Access) -> Result<(), Error> {
        if !self.broker.available() { return Err(JournalError::Broker(BrokerError::Offline).into()); }
        if &access.credential.account.owner != self.broker.owner() {
            return Err(JournalError::Broker(BrokerError::Scope).into());
        }
        if !matches!(&access.operation, Operation::Native(_)) && !self.vault.is_current(&access.credential, now) {
            return Err(JournalError::Broker(BrokerError::Denied).into());
        }
        Ok(())
    }

    pub async fn review(&mut self, now: u64, access: Access, live: &Live, evidence: EvidenceId, ttl: u64) -> Result<Review, Error> {
        self.verify().await?;
        self.admit(now, &access)?;
        Ok(self.broker.review(now, access, live, evidence, ttl)?)
    }
    pub async fn issue(&mut self, now: u64, review: Review, live: &Live, nonce: Hash, confirmed: bool, push_confirmed: bool)
        -> Result<Grant, Error> {
        self.verify().await?;
        self.admit(now, review.access())?;
        Ok(self.broker.issue(now, review, live, nonce, confirmed, push_confirmed).await?)
    }
    pub async fn redeem(&mut self, now: u64, grant: Grant, peer: Node, live: &Live) -> Result<Dispatch, Error> {
        self.verify().await?;
        self.admit(now, &live.access)?;
        let dispatch = self.broker.redeem(now, grant, peer, live).await?;
        self.git_outcome = None;
        Ok(dispatch)
    }
    /// Synchronous laboratory adapter; does not support concurrent stops.
    pub async fn execute_git(&mut self, now: u64, d: &Dispatch, live: &Live, repo: &git_adapter::Repository,
        request: &git_adapter::Request, host: &git_adapter::HostObservation, adapter: &mut impl git_adapter::LocalGitAdapter)
        -> Result<Outcome, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let outcome = self.broker.execute_git(now, d, live, repo, request, host, adapter)?;
        self.git_outcome = Some((d.grant(), outcome));
        Ok(outcome)
    }
    /// Synchronous laboratory adapter; use launch_connector for supervision.
    pub async fn execute_connector(&mut self, now: u64, d: &Dispatch, live: &Live, request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation, adapter: &mut impl connector_adapter::LocalConnectorAdapter) -> Result<Outcome, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        Ok(self.broker.execute_connector(&mut self.vault, now, d, live, request, host, adapter).await?)
    }
    /// Synchronous laboratory adapter; use launch_native for supervision.
    pub async fn execute_native(&mut self, now: u64, d: &Dispatch, live: &Live, request: &[u8],
        host: &native_adapter::HostObservation, adapter: &mut impl native_adapter::LocalNativeAdapter)
        -> Result<native_adapter::Terminal, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        Ok(self.broker.execute_native(now, d, live, request, host, adapter)?)
    }
    /// Preferred production-facing contract: launch briefly under the
    /// service lock, then let the external supervisor run independently.
    /// The caller must release the mutex after each launch/terminal call.
    pub async fn launch_git(&mut self, now: u64, d: &Dispatch, live: &Live, repo: &git_adapter::Repository,
        request: &git_adapter::Request, host: &git_adapter::HostObservation, supervisor: &mut impl supervised::GitSupervisor)
        -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self.vault.current_deadline(&d.access().credential, now).ok_or(JournalError::Vault)?;
        let result = self.broker.launch_git(now, d, live, repo, request, host, deadline, supervisor);
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn launch_connector(&mut self, now: u64, d: &Dispatch, live: &Live, request: &connector_adapter::Request,
        host: &connector_adapter::HostObservation, supervisor: &mut impl supervised::ConnectorSupervisor)
        -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let deadline = self.vault.current_deadline(&d.access().credential, now).ok_or(JournalError::Vault)?;
        let result = self.broker.launch_connector(&mut self.vault, now, d, live, request, host, deadline, supervisor).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn launch_native(&mut self, now: u64, d: &Dispatch, live: &Live, request: &[u8],
        host: &native_adapter::HostObservation, supervisor: &mut impl supervised::NativeSupervisor)
        -> Result<supervised::Ticket, Error> {
        self.verify().await?;
        self.admit(now, d.access())?;
        let result = self.broker.launch_native(now, d, live, request, host, supervisor);
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn accept_terminal(&mut self, now: u64, d: &Dispatch, live: &Live, ticket: supervised::Ticket,
        event: supervised::Observation) -> Result<Outcome, Error> {
        self.verify().await?;
        let grant = d.grant();
        if !matches!(&d.access().operation, Operation::Native(_))
            && !self.vault.current_for_completion(&d.access().credential, &grant, now) {
            self.broker.interrupt(now, &grant)?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let result = self.broker.accept_terminal(now, d, live, ticket, event)?;
        if matches!(&d.access().operation, Operation::Git(_)) { self.git_outcome = Some((grant, result)); }
        Ok(result)
    }

    pub async fn complete(&mut self, now: u64, d: Dispatch, evidence: EvidenceId, result: remote_result::Completion, live: &Live)
        -> Result<remote_result::PendingReceipt, Error> {
        self.verify().await?;
        let grant = d.grant();
        if (!matches!(&d.access().operation, Operation::Native(_))
                && !self.vault.current_for_completion(&d.access().credential, &grant, now))
            || (matches!(&d.access().operation, Operation::Git(_))
                && self.git_outcome != Some((grant, result.outcome))) {
            self.broker.interrupt(now, &grant)?;
            return Err(JournalError::Broker(BrokerError::Evidence).into());
        }
        let receipt = self.broker.complete_remote(now, d, evidence, result, live).await?;
        self.broker.close_dispatch(&mut self.vault, &grant).await?;
        self.git_outcome = None;
        Ok(receipt)
    }
    pub async fn publish(&mut self, now: u64, receipt: remote_result::PendingReceipt, peer: Node, live: &Live)
        -> Result<Vec<u8>, Error> {
        self.verify().await?;
        self.admit(now, &live.access)?;
        Ok(self.broker.publish_remote(now, receipt, peer, live)?)
    }

    pub async fn create(&mut self, now: u64, slot: Slot, secret: Secret, confirmed: bool) -> Result<(), Error> {
        self.verify().await?;
        if !self.broker.available() || self.broker.dispatch_held() { return Err(JournalError::Busy.into()); }
        self.broker.check_new_slot(&slot)?;
        self.vault.create(now, slot, secret, confirmed).await.map_err(|_| JournalError::Vault.into())
    }
    pub async fn rotate(&mut self, now: u64, old: &Slot, new: Slot, secret: Secret, mode: Rotation, confirmed: bool)
        -> Result<(), Error> {
        self.verify().await?;
        Ok(self.broker.rotate_vault(&mut self.vault, now, old, new, secret, mode, confirmed).await?)
    }
    pub async fn remove(&mut self, now: u64, slot: &Slot, confirmed: bool) -> Result<(), Error> {
        self.verify().await?;
        Ok(self.broker.remove_vault(&mut self.vault, now, slot, confirmed).await?)
    }
    pub async fn revoke_account(&mut self, now: u64, account: &AccountKey) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_account(now, account).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn revoke_node(&mut self, now: u64, node: Hash) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_node(now, node).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn revoke_job(&mut self, now: u64, job: &JobId) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.revoke_job(now, job).await;
        self.broker.signal_stops();
        Ok(result?)
    }
    pub async fn interrupt(&mut self, now: u64, grant: &Grant) -> Result<(), Error> {
        self.verify().await?;
        let result = self.broker.interrupt(now, grant);
        self.broker.signal_stops();
        Ok(result?)
    }
    /// Stop request acceptance is not evidence that effects have stopped.
    /// Only the trusted host/operator may reconcile with fresh evidence.
    pub async fn reconcile(&mut self, now: u64, grant: &Grant, evidence: EvidenceId, confirmed: bool,
        effects_resolved: bool, zero_additional_cost: bool) -> Result<(), Error> {
        self.verify().await?;
        self.broker.reconcile_live(now, grant, evidence, confirmed, effects_resolved, zero_additional_cost).await?;
        self.broker.signal_stops();
        self.broker.close_dispatch(&mut self.vault, grant).await?;
        self.git_outcome = None;
        Ok(())
    }
    pub async fn set_available(&mut self, now: u64, available: bool, confirmed: bool) -> Result<Vec<Grant>, Error> {
        self.verify().await?;
        let result = self.broker.set_available(now, available, confirmed).await;
        self.broker.signal_stops();
        Ok(result?)
    }

    async fn tick(&mut self, now: u64, warning_ms: u64) -> Result<maintenance::Report, Error> {
        self.verify().await?;
        match self.broker.maintenance_tick(&mut self.vault, now, warning_ms).await {
            Ok(report) => Ok(report),
            Err(error) => { self.fail_closed(); Err(error.into()) },
        }
    }
    fn pending_stops(&mut self) -> Vec<Grant> {
        let mut stops = self.broker.stop_required();
        for grant in &self.emergency { if !stops.contains(grant) { stops.push(*grant); } }
        self.requested.retain(|grant| stops.contains(grant));
        stops.retain(|grant| !self.requested.contains(grant));
        stops
    }
    fn send_stops(&mut self, stopper: &mut impl Stopper) -> Result<(), Error> {
        let mut failed = false;
        for grant in self.pending_stops() {
            // At most one automatic request per unresolved grant. Failure
            // also requires explicit operator action, not an automatic loop.
            self.requested.push(grant);
            if stopper.request_stop(&grant).is_err() { failed = true; }
        }
        if failed { self.fail_closed(); return Err(Error::StopFailed); }
        Ok(())
    }
}

/// Host clock must be an authenticated local clock, never a worker timestamp.
pub trait Clock { fn now_ms(&self) -> Result<u64, Error>; }
/// Must be a bounded, nonblocking request to the real process supervisor.
/// Returning Ok means request accepted only, not process death or cleanup.
pub trait Stopper { fn request_stop(&mut self, grant: &Grant) -> Result<(), Error>; }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Schedule { max_poll_ms: u64, warning_ms: u64 }
impl Schedule {
    pub fn new(max_poll_ms: u64, warning_ms: u64) -> Result<Self, Error> {
        if !(100..=60_000).contains(&max_poll_ms) || warning_ms > 30 * 24 * 60 * 60 * 1000 {
            return Err(Error::Configuration);
        }
        Ok(Self { max_poll_ms, warning_ms })
    }
}

/// Run until shutdown or failure, without cancellation of a journal write.
/// The caller must await this future rather than abort the task. Closing
/// the watch sender also requests shutdown. No background task is spawned.
/// A failed clock/storage/stop closes the in-memory service and returns an
/// error; the supervisor must not start another service without recovery.
pub async fn maintain<B: OsStore>(service: Arc<Mutex<Service<B>>>, clock: &impl Clock,
    stopper: &mut impl Stopper, schedule: Schedule, mut shutdown: watch::Receiver<bool>) -> Result<(), Error> {
    loop {
        let stop = *shutdown.borrow() || shutdown.has_changed().is_err();
        let delay = {
            let mut service = service.lock().await;
            let now = match clock.now_ms() {
                Ok(now) => now,
                Err(_) => {
                    service.fail_closed();
                    service.send_stops(stopper)?;
                    return Err(Error::Clock);
                }
            };
            if stop {
                let result = service.set_available(now, false, false).await;
                if result.is_err() { service.fail_closed(); }
                service.send_stops(stopper)?;
                return result.map(|_| ());
            }
            let report = service.tick(now, schedule.warning_ms).await;
            service.send_stops(stopper)?;
            let report = report?;
            report.next_deadline_ms.map_or(schedule.max_poll_ms, |deadline|
                deadline.saturating_sub(now).max(100).min(schedule.max_poll_ms))
        };
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(delay)) => {},
            _ = shutdown.changed() => {},
        }
    }
}
