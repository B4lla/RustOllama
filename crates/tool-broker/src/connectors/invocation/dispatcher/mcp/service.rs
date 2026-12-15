//! Principal-local composition of F17 catalog, F10 registry, MCP router and
//! durable dispatcher. Not an authenticated daemon, IPC endpoint or SDK.
use super::{ReviewedCatalog, SdkSession, router::Router};
use super::super::{Cancellation, Confirmation, ConsumerResult, Dispatcher, Journal, ScopedRule};
use crate::{Decision, Scope, connectors::{self, AccountKey, Binding, ConnectorManager, Manifest,
    MarketplaceSnapshot, invocation::{Outcome, Output, Phase, Review, ReviewDetails}},
    toolset::{PromptSnapshot, ToolExposureMode, ToolKey, ToolRegistry}};
use ai_domain::{EvidenceId, RunId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Catalog(connectors::Error), Route(super::Error), Dispatch(super::super::Error),
    Registry, Stale, Denied,
}
impl From<connectors::Error> for Error {
    fn from(e: connectors::Error) -> Self { Self::Catalog(e) }
}
impl From<super::Error> for Error {
    fn from(e: super::Error) -> Self { Self::Route(e) }
}
impl From<super::super::Error> for Error {
    fn from(e: super::super::Error) -> Self { Self::Dispatch(e) }
}

/// Non-cloneable result fence. Only terminal metadata is visible by default.
/// Never serialize or persist a delivery, and never retry an effect to get one.
pub struct CompletedCall {
    audit: Output,
    delivery: Option<Delivery>,
}
impl CompletedCall {
    pub fn audit(&self) -> &Output { &self.audit }
}
struct Delivery {
    gate_instance: u64,
    scope: Scope,
    run: RunId,
    turn: u64,
    key: ToolKey,
    binding: Binding,
    incarnation: [u8;32],
    manager_revision: u64,
    registry_revision: u64,
    permission_revision: u64,
    deadline: u64,
    observed: u64,
    cancellation: Cancellation,
    result: ConsumerResult,
}

/// Metadata for independent host egress approval, not a credential or grant.
/// The host decides whether a particular consumer may receive these fields.
pub struct Egress<'a> {
    pub scope: &'a Scope,
    pub run: &'a RunId,
    pub turn: u64,
    pub key: &'a ToolKey,
    pub fingerprint: [u8;32],
    pub destination: &'a str,
    pub field_names: Vec<&'a str>,
}

/// Owns the mutable security components together. All mutation APIs require
/// a trusted, authenticated local host. The host must enforce a single lease
/// and authoritative journal for the conversation across processes.
pub struct Service<J> {
    manager: ConnectorManager,
    registry: ToolRegistry,
    router: Router,
    dispatcher: Dispatcher<J>,
}
impl<J: Journal> Service<J> {
    pub fn new(scope: Scope, epoch: [u8;32], run: RunId, journal: J) -> Result<Self, Error> {
        let manager = ConnectorManager::new(scope.clone(), epoch)?;
        let registry = ToolRegistry::new(scope.clone()).map_err(|_| Error::Registry)?;
        let router = Router::new(scope)?;
        let dispatcher = Dispatcher::new(&manager, run, journal)?;
        Ok(Self { manager, registry, router, dispatcher })
    }
    pub fn phase(&self) -> Phase { self.dispatcher.phase() }
    pub fn blocked(&self) -> bool { self.dispatcher.blocked() }
    pub fn permission_revision(&self) -> u64 { self.dispatcher.permission_revision() }
    pub fn records(&self) -> &[Output] { self.dispatcher.records() }
    pub fn journal(&self) -> &J { self.dispatcher.journal() }

    fn invalidate(&mut self, now: u64) -> Result<(), Error> {
        self.dispatcher.gate.snapshot = None;
        let disconnected = self.registry.disconnect().map_err(|_| Error::Registry);
        if matches!(self.dispatcher.gate.phase(), Phase::Dispatched | Phase::Unknown) {
            self.dispatcher.uncertain();
        }
        self.dispatcher.gate.interrupt(now).map_err(super::super::Error::from)?;
        disconnected
    }
    fn close_all(&mut self, now: u64) -> Result<(), Error> {
        self.router.revoke_all();
        let revoked = self.manager.revoke_all();
        let invalidated = self.invalidate(now);
        revoked?;
        invalidated
    }
    /// Reconcile both registries when a live SDK session expires or closes.
    /// On clock regression stop exposure and sessions, never restore tickets.
    pub fn maintain(&mut self, now: u64) -> Result<(), Error> {
        if now < self.manager.observed_ms || now < self.dispatcher.gate.now
            || self.router.expire(now).is_err() {
            let last = self.dispatcher.gate.now;
            self.close_all(last)?;
            return Err(Error::Stale);
        }
        let dead: Vec<_> = self.manager.accounts.iter().filter(|(_, a)|
            now >= a.expires_ms || !self.router.is_live(&a.binding))
            .map(|(key, _)| key.clone()).collect();
        if !dead.is_empty() {
            for key in dead {
                self.router.disconnect(&key);
                self.manager.disconnect(&key)?;
            }
            self.invalidate(now)?;
        }
        self.manager.observe(now)?;
        self.dispatcher.gate.advance(now).map_err(super::super::Error::from)?;
        Ok(())
    }
    // An authority mismatch must withdraw the whole mounted projection,
    // not merely fail a future invocation while the UI advertises stale
    // sessions. Unknown/dispatch holds remain in the durable journal.
    fn ready_or_retire(&mut self,now:u64)->Result<(),Error>{
        if let Err(e)=self.dispatcher.ready(){
            self.close_all(now)?;
            return Err(e.into());
        }
        Ok(())
    }
    pub fn marketplace(&mut self, now: u64) -> Result<MarketplaceSnapshot, Error> {
        self.maintain(now)?;
        self.ready_or_retire(now)?;
        Ok(self.manager.marketplace_snapshot(now)?)
    }
    pub fn install(&mut self, expected: u64, manifest: Manifest, now: u64) -> Result<(), Error> {
        self.maintain(now)?;
        let connector = manifest.connector.clone();
        self.manager.install_at_revision(expected, manifest)?;
        self.router.revoke_connector(&connector);
        self.invalidate(now)
    }
    pub fn uninstall(&mut self, expected: u64, connector: &str, now: u64) -> Result<(), Error> {
        self.maintain(now)?;
        self.manager.uninstall_at_revision(expected, connector)?;
        self.router.revoke_connector(connector);
        self.invalidate(now)
    }
    /// Publish only the grant-filtered reviewed catalog after verified SDK
    /// negotiation. Failed refresh never leaves the old account available.
    pub fn connect(&mut self, expected: u64, catalog: ReviewedCatalog,
        mut sdk: Box<dyn SdkSession>, now: u64, expires: u64) -> Result<(), Error> {
        if let Err(e) = self.maintain(now).and_then(|_| self.manager.require_revision(expected).map_err(Error::from)) {
            sdk.close(); return Err(e);
        }
        let binding = catalog.session().binding.clone();
        self.router.disconnect(&binding.key);
        if let Err(e) = self.manager.disconnect(&binding.key).map_err(Error::from)
            .and_then(|_| self.invalidate(now)) {
            sdk.close(); return Err(e);
        }
        if let Err(e) = self.ready_or_retire(now) {
            sdk.close(); return Err(e);
        }
        let descriptors = catalog.descriptors().iter().filter(|d|
            self.dispatcher.permissions.decide(&self.manager.scope, &d.key, d.action) != Decision::Deny)
            .cloned().collect();
        if let Err(e) = self.router.register(catalog, sdk, now, expires) {
            return Err(e.into());
        }
        if let Err(e) = self.manager.observe_connection(binding.clone(), descriptors, now, expires) {
            self.router.disconnect(&binding.key);
            return Err(e.into());
        }
        Ok(())
    }
    pub fn disconnect(&mut self, expected: u64, key: &AccountKey, now: u64) -> Result<(), Error> {
        self.maintain(now)?;
        self.manager.disconnect_at_revision(expected, key)?;
        self.router.disconnect(key);
        self.invalidate(now)
    }
    pub fn select(&mut self, expected: u64, binding: &Binding, key: &ToolKey,
        mode: ToolExposureMode, now: u64) -> Result<(), Error> {
        self.maintain(now)?;
        self.ready_or_retire(now)?;
        if !self.router.is_live(binding) { return Err(Error::Stale); }
        self.manager.select_at_revision(expected, binding, key, mode, now)?;
        self.invalidate(now)
    }
    /// Persist policy first, then revoke all cached grants and sessions. No
    /// active credential/session or prior confirmation survives a change.
    pub fn replace_permissions(&mut self, expected: u64, rules: Vec<ScopedRule>, now: u64)
        -> Result<u64, Error> {
        self.maintain(now)?;
        let result = self.dispatcher.replace_permissions(expected, rules, now);
        self.close_all(now)?;
        Ok(result?)
    }
    /// Another authenticated host may have updated the journal. Always
    /// discard observed grants and require a fresh negotiation on reload.
    pub fn reload_permissions(&mut self, now: u64) -> Result<u64, Error> {
        self.maintain(now)?;
        self.close_all(now)?;
        Ok(self.dispatcher.reload_permissions(now)?)
    }
    pub fn begin_turn(&mut self, turn: u64, on_demand: &[ToolKey], max_bytes: usize,
        now: u64) -> Result<PromptSnapshot, Error> {
        self.maintain(now)?;
        self.ready_or_retire(now)?;
        if self.phase() != Phase::Idle { return Err(Error::Stale); }
        let revision = self.manager.revision;
        self.manager.sync_registry(&mut self.registry, &self.dispatcher.permissions, revision, now)?;
        let snapshot = self.router.snapshot(&mut self.manager, &mut self.registry, turn, on_demand, max_bytes, now)?;
        self.dispatcher.begin_turn(&mut self.registry, snapshot.clone(), now)?;
        Ok(snapshot)
    }
    pub fn prepare(&mut self, binding: &Binding, key: &ToolKey, args: &str,
        now: u64, ttl: u64) -> Result<Review, Error> {
        self.maintain(now)?;
        self.ready_or_retire(now)?;
        let (_, expires) = self.router.session_fence(binding).ok_or(Error::Stale)?;
        Ok(self.dispatcher.prepare(&mut self.manager, &mut self.registry, binding, key,
            args, now, ttl.min(expires.saturating_sub(now)))?)
    }
    pub fn review_details(&self, review: &Review) -> Result<ReviewDetails<'_>, Error> {
        Ok(self.dispatcher.review_details(review)?)
    }
    pub fn confirm(&mut self, review: &Review, confirmed: bool, now: u64, expires: u64)
        -> Result<Confirmation, Error> {
        self.maintain(now)?;
        self.ready_or_retire(now)?;
        Ok(self.dispatcher.confirm(review, confirmed, now, expires)?)
    }
    pub fn execute<C: FnMut() -> u64>(&mut self, confirmation: Confirmation,
        cancellation: &Cancellation, mut clock: C) -> Result<CompletedCall, Error> {
        let before=clock();
        self.maintain(before)?;
        self.ready_or_retire(before)?;
        let review = confirmation.review.clone();
        let details = self.dispatcher.review_details(&review)?;
        let binding = details.binding.clone();
        let key = details.descriptor.key.clone();
        let (incarnation, expires) = self.router.session_fence(&binding).ok_or(Error::Stale)?;
        let deadline = expires.min(review.deadline_ms).min(confirmation.approval.expires_ms());
        let execution = self.dispatcher.execute_with_result(&mut self.manager, &mut self.registry,
            &binding, confirmation, &mut self.router, cancellation, &mut clock);
        let observed = clock();
        let maintained = self.maintain(observed).is_ok();
        let execution = execution?;
        let delivery = if maintained && observed < deadline && !cancellation.is_cancelled()
            && self.router.session_fence(&binding) == Some((incarnation, expires))
            && execution.audit.outcome == Outcome::Completed {
            execution.result.map(|result| Delivery { gate_instance: self.dispatcher.gate.instance, scope: self.manager.scope.clone(),
                run: self.dispatcher.gate.run.clone(), turn: review.turn, key, binding,
                incarnation, manager_revision: self.manager.revision, registry_revision: self.registry.revision(),
                permission_revision: self.dispatcher.permission_revision(), deadline, observed,
                cancellation: cancellation.clone(), result })
        } else { None };
        Ok(CompletedCall { audit: execution.audit, delivery })
    }
    fn can_deliver(&mut self, d: &Delivery, fingerprint: [u8;32], now: u64) -> bool {
        self.maintain(now).is_ok() && self.ready_or_retire(now).is_ok()
            && d.gate_instance == self.dispatcher.gate.instance
            && d.scope == self.manager.scope && d.run == self.dispatcher.gate.run
            && d.turn == self.dispatcher.gate.current_turn()
            && self.phase() == Phase::Idle && d.manager_revision == self.manager.revision
            && d.registry_revision == self.registry.revision()
            && d.permission_revision == self.dispatcher.permission_revision()
            && now >= d.observed && now < d.deadline && !d.cancellation.is_cancelled()
            && self.router.session_fence(&d.binding).is_some_and(|(id, expiry)| id == d.incarnation && now < expiry)
            && self.dispatcher.journal.check_delivery(&d.scope, &d.run, fingerprint, now).is_ok()
    }
    /// Consume delivery after a separate host egress decision and a fresh
    /// fence. No approval callback receives values. No destination is implied.
    /// Returning the projection does not itself send it; the authenticated
    /// host must serialize final handoff with its external egress authority.
    pub fn release<C: FnMut() -> u64, A: FnOnce(&Egress<'_>) -> bool>(&mut self,
        completed: CompletedCall, destination: &str, mut clock: C, approve: A)
        -> Result<Option<ConsumerResult>, Error> {
        let Some(d) = completed.delivery else { return Ok(None); };
        if destination.trim().is_empty() || destination.len() > 128
            || destination.chars().any(char::is_control) { return Err(Error::Denied); }
        let before = clock();
        if !self.can_deliver(&d, completed.audit.fingerprint, before) { return Err(Error::Stale); }
        let review = Egress { scope: &d.scope, run: &d.run, turn: d.turn, key: &d.key,
            fingerprint: completed.audit.fingerprint, destination,
            field_names: d.result.fields().keys().map(String::as_str).collect() };
        if !approve(&review) { return Err(Error::Denied); }
        let after = clock();
        if after < before || !self.can_deliver(&d, completed.audit.fingerprint, after) { return Err(Error::Stale); }
        Ok(Some(d.result))
    }
    pub fn reconcile(&mut self, evidence: EvidenceId, confirmed: bool, effects_resolved: bool,
        now: u64) -> Result<Output, Error> {
        self.maintain(now)?;
        Ok(self.dispatcher.reconcile(evidence, confirmed, effects_resolved, now)?)
    }
}
