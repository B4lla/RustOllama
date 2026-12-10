//! Principal-local in-memory custody for connector OAuth only.
//! Not an OS vault, IPC service, durable journal or provider credential broker.
use super::{Binding, Error, Hash, RefreshPlan, Token, revocation};
use crate::{Scope, connectors::{AccountKey, ConnectorManager, Transport}};
use std::collections::BTreeMap;

const MAX_ACCOUNTS: usize = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State { Connected, Expired, Refreshing, Revoking, Disconnected, Uncertain }
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct View {
    pub state: State,
    pub account_epoch: u64,
    pub generation: Option<u32>,
    pub expires_ms: Option<u64>,
    pub authorization: Option<Hash>,
}
enum SlotState {
    Ready(Token),
    Refreshing { authorization: Hash, generation: u32 },
    Revoking { batch: Hash },
    Disconnected,
    Uncertain,
}
struct Slot { binding: Binding, state: SlotState }
pub struct Book { scope: Scope, observed: u64, slots: BTreeMap<AccountKey, Slot> }

fn key(b: &Binding) -> AccountKey {
    AccountKey { connector: b.connector.clone(), account: b.account.clone() }
}
impl Book {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        if scope.conversation.is_none() { return Err(Error::Invalid); }
        Ok(Self { scope, observed: 0, slots: BTreeMap::new() })
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.observed { return Err(Error::Stale); }
        self.observed = now;
        Ok(())
    }
    fn manager(&self, manager: &ConnectorManager, b: &Binding) -> Result<(), Error> {
        if self.scope != b.scope || manager.scope() != &self.scope || !b.valid() {
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn installed(&self, manager: &ConnectorManager, b: &Binding) -> Result<(), Error> {
        self.manager(manager, b)?;
        if !manager.installed().any(|m| m.connector == b.connector
            && m.manifest_sha256 == b.manifest && m.transport == Transport::RemoteHttp) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn slot(&self, b: &Binding) -> Result<&Slot, Error> {
        let s = self.slots.get(&key(b)).ok_or(Error::Stale)?;
        if &s.binding != b { return Err(Error::Stale); }
        Ok(s)
    }
    /// Fresh login only; a retired account epoch cannot be resurrected.
    /// New epoch after uncertainty needs explicit host reconciliation.
    pub fn admit(&mut self, manager: &mut ConnectorManager, b: &Binding, token: Token,
        now: u64, host_authorized: bool, uncertainty_reconciled: bool) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, b)?;
        if !host_authorized || token.generation != 0 { return Err(Error::Denied); }
        token.bearer(b, &token.metadata.resource, now)?;
        let k = key(b);
        match self.slots.get(&k) {
            Some(s) if b.account_epoch <= s.binding.account_epoch => return Err(Error::Stale),
            Some(s) => match &s.state {
                SlotState::Disconnected => {},
                SlotState::Uncertain if uncertainty_reconciled => {},
                _ => return Err(Error::Denied),
            },
            None if self.slots.len() >= MAX_ACCOUNTS => return Err(Error::Capacity),
            None => {},
        }
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        self.slots.insert(k, Slot { binding: b.clone(), state: SlotState::Ready(token) });
        Ok(())
    }
    pub fn view(&mut self, b: &Binding, now: u64) -> Result<View, Error> {
        self.observe(now)?;
        let slot = self.slot(b)?;
        let (state, generation, expires_ms, authorization) = match &slot.state {
            SlotState::Ready(t) => (
                if now >= t.expires { State::Expired } else { State::Connected },
                Some(t.generation), Some(t.expires), Some(t.authorization)),
            SlotState::Refreshing { generation, .. } => (State::Refreshing, Some(*generation), None, None),
            SlotState::Revoking { .. } => (State::Revoking, None, None, None),
            SlotState::Disconnected => (State::Disconnected, None, None, None),
            SlotState::Uncertain => (State::Uncertain, None, None, None),
        };
        Ok(View { state, account_epoch: b.account_epoch, generation, expires_ms, authorization })
    }
    /// Trusted adapter only. Borrowed credential cannot outlive this book.
    /// Host must serialize revocation with in-flight I/O, and enforce
    /// authoritative account/policy state at dispatch and completion.
    pub fn token(&mut self, manager: &ConnectorManager, live: &Binding, resource: &str,
        authorization: Hash, now: u64) -> Result<&Token, Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        let slot = self.slot(live)?;
        let SlotState::Ready(t) = &slot.state else { return Err(Error::Denied); };
        if t.authorization != authorization { return Err(Error::Stale); }
        t.bearer(live, resource, now)?;
        Ok(t)
    }
    /// Disable previous tools before any refresh. Old token is consumed;
    /// even an unsuccessful preparation cannot restore it.
    pub fn begin_refresh(&mut self, manager: &mut ConnectorManager, live: &Binding,
        now: u64, host_authorized: bool) -> Result<RefreshPlan, Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if !host_authorized { return Err(Error::Denied); }
        if !matches!(&self.slot(live)?.state, SlotState::Ready(_)) { return Err(Error::Denied); }
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(Error::Stale)?;
        let SlotState::Ready(t) = std::mem::replace(&mut slot.state, SlotState::Uncertain)
            else { return Err(Error::Stale); };
        let plan = t.prepare_refresh(live, now, true)?;
        slot.state = SlotState::Refreshing { authorization: plan.request.fingerprint, generation: plan.generation };
        Ok(plan)
    }
    /// Commit only the exact pending refresh response. A stale completion
    /// never mutates a newer slot. Tools remain absent until fresh discovery.
    pub fn finish_refresh(&mut self, manager: &mut ConnectorManager, live: &Binding,
        token: Token, now: u64, host_authorized: bool) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if !host_authorized { return Err(Error::Denied); }
        let slot = self.slot(live)?;
        let SlotState::Refreshing { authorization, generation } = &slot.state
            else { return Err(Error::Stale); };
        if token.authorization != *authorization || token.generation != *generation {
            return Err(Error::Stale);
        }
        token.bearer(live, &token.metadata.resource, now)?;
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        self.slots.get_mut(&k).ok_or(Error::Stale)?.state = SlotState::Ready(token);
        Ok(())
    }
    /// No retry/fallback after cancelled or ambiguous exchange.
    pub fn fail_refresh(&mut self, live: &Binding, request: Hash, now: u64) -> Result<(), Error> {
        self.observe(now)?;
        let slot = self.slot(live)?;
        if !matches!(&slot.state, SlotState::Refreshing { authorization, .. } if *authorization == request) {
            return Err(Error::Stale);
        }
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = SlotState::Uncertain;
        Ok(())
    }
    /// Local logout is immediate; remote revocation is independent and
    /// optional. The returned batch contains secrets, never serialize it.
    /// If refresh was in flight, its outcome is uncertain; no old token.
    pub fn disconnect(&mut self, manager: &mut ConnectorManager, live: &Binding,
        now: u64, host_authorized: bool, remote_requested: bool) -> Result<Option<revocation::Batch>, Error> {
        self.observe(now)?;
        self.manager(manager, live)?;
        if !host_authorized { return Err(Error::Denied); }
        self.slot(live)?;
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(Error::Stale)?;
        // Repeated disconnect must not release an outstanding remote fence.
        if matches!(&slot.state, SlotState::Revoking { .. }) { return Err(Error::Stale); }
        match std::mem::replace(&mut slot.state, SlotState::Disconnected) {
            SlotState::Ready(t) if remote_requested => {
                match revocation::Batch::new(t, now) {
                    Ok(Some(batch)) => {
                        slot.state = SlotState::Revoking { batch: batch.id() };
                        Ok(Some(batch))
                    },
                    Ok(None) => Ok(None),
                    Err(e) => { slot.state = SlotState::Uncertain; Err(e) }
                }
            },
            SlotState::Refreshing { .. } | SlotState::Uncertain => {
                slot.state = SlotState::Uncertain;
                Ok(None)
            },
            _ => Ok(None),
        }
    }
    /// Revocation is fenced to an exact outstanding batch. Use this in the
    /// trusted transport current callback, along with live host authority.
    /// A disconnected account without a pending batch is not eligible.
    pub fn revocation_live(&mut self, b: &Binding, batch: Hash, now: u64) -> bool {
        self.observe(now).is_ok() && self.slot(b).is_ok_and(|s|
            matches!(&s.state, SlotState::Revoking { batch: id } if *id == batch))
    }
    /// Only a terminal batch can settle the reconnect fence. Any missing
    /// acknowledgement leaves uncertainty; no automatic reconnect or replay.
    pub fn finish_revocation(&mut self, live: &Binding, batch: &revocation::Batch,
        now: u64) -> Result<State, Error> {
        self.observe(now)?;
        if batch.binding() != live || !batch.settled() { return Err(Error::Stale); }
        let slot = self.slot(live)?;
        if !matches!(&slot.state, SlotState::Revoking { batch: id } if *id == batch.id()) {
            return Err(Error::Stale);
        }
        let (next, state) = if batch.acknowledged() {
            (SlotState::Disconnected, State::Disconnected)
        } else { (SlotState::Uncertain, State::Uncertain) };
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = next;
        Ok(state)
    }
    /// Lost batch after dispatch: host explicitly closes the exact fence
    /// into uncertainty. Never treat loss as remote acknowledgement.
    pub fn lose_revocation(&mut self, live: &Binding, batch: Hash, now: u64,
        host_authorized: bool) -> Result<(), Error> {
        if !host_authorized { return Err(Error::Denied); }
        if !self.revocation_live(live, batch, now) { return Err(Error::Stale); }
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = SlotState::Uncertain;
        Ok(())
    }
    /// Explicit host hook before update/rollback/removal or permission drift.
    /// Removes all affected local tokens, pending operations and exposures.
    /// Host must call even when a manifest is replaced by the same digest.
    pub fn invalidate_connector(&mut self, manager: &mut ConnectorManager, connector: &str,
        now: u64, host_authorized: bool) -> Result<usize, Error> {
        self.observe(now)?;
        if !host_authorized || manager.scope() != &self.scope || !super::catalog::part(connector) {
            return Err(Error::Denied);
        }
        let ids = std::collections::BTreeSet::from([connector.to_owned()]);
        manager.invalidate_connectors(&ids).map_err(|_| Error::Denied)?;
        let mut count = 0;
        for (k, slot) in &mut self.slots {
            if k.connector == connector && !matches!(&slot.state, SlotState::Disconnected | SlotState::Uncertain) {
                slot.state = SlotState::Uncertain;
                count += 1;
            }
        }
        Ok(count)
    }
}
