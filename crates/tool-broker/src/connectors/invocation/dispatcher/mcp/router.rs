//! Conversation-local, exact-account router and prompt materializer.
//! No fallback, auto-reconnect, credential access, or physical SDK claim.
use super::{Error, McpTransport, ReviewedCatalog, SdkSession};
use crate::{Scope, connectors::{AccountKey, Binding, ConnectorManager},
    toolset::{Candidate, PromptSnapshot, ToolKey, ToolRegistry}};
use super::super::{Invocation, Report, Transport, TransportError};
use std::collections::{BTreeMap, BTreeSet};

const MAX_SESSIONS: usize = 32;
const MAX_INCARNATIONS: usize = 256;

/// Allows the host to register different concrete SDK adapters in one router.
impl SdkSession for Box<dyn SdkSession> {
    fn live(&self) -> Result<super::Session, Error> { (**self).live() }
    fn call_once(&mut self, call: super::Call<'_>) -> Result<super::Reply, Error> {
        (**self).call_once(call)
    }
    fn quarantine(&mut self, id: [u8;32]) { (**self).quarantine(id); }
    fn close(&mut self) { (**self).close(); }
}

struct Route {
    catalog: ReviewedCatalog,
    transport: McpTransport<Box<dyn SdkSession>>,
    expires: u64,
}

pub struct Router {
    scope: Scope,
    routes: BTreeMap<AccountKey, Route>,
    incarnations: BTreeSet<[u8;32]>,
    last: Option<(AccountKey, [u8;32])>,
    observed: u64,
}
impl Router {
    pub fn new(scope: Scope) -> Result<Self, Error> {
        if scope.conversation.is_none() { return Err(Error::Invalid); }
        Ok(Self { scope, routes: BTreeMap::new(), incarnations: BTreeSet::new(),
            last: None, observed: 0 })
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.observed { self.revoke_all(); return Err(Error::Stale); }
        self.observed = now;
        let expired: Vec<_> = self.routes.iter().filter(|(_, r)| now >= r.expires)
            .map(|(key, _)| key.clone()).collect();
        for key in expired { self.disconnect(&key); }
        Ok(())
    }
    /// Register only after authenticated negotiation and local catalog review.
    /// Old account session is revoked before refresh, even on failure. The
    /// manager's observation must also be replaced by the authenticated host.
    pub fn register(&mut self, catalog: ReviewedCatalog, mut sdk: Box<dyn SdkSession>,
        now: u64, expires: u64) -> Result<(), Error> {
        let session = catalog.session().clone();
        let key = session.binding.key.clone();
        self.disconnect(&key);
        if self.observe(now).is_err() || now >= expires
            || self.routes.len() >= MAX_SESSIONS || self.incarnations.len() >= MAX_INCARNATIONS
            || self.incarnations.contains(&session.incarnation)
            || sdk.live().ok().as_ref() != Some(&session) {
            sdk.close();
            return Err(Error::Stale);
        }
        // Consume an incarnation even if subsequent adapter construction fails.
        self.incarnations.insert(session.incarnation);
        let transport = catalog.transport(sdk)?;
        self.routes.insert(key, Route { catalog, transport, expires });
        Ok(())
    }
    pub fn disconnect(&mut self, key: &AccountKey) {
        if let Some(mut route) = self.routes.remove(key) { route.transport.invalidate(); }
        if self.last.as_ref().is_some_and(|(k, _)| k == key) { self.last = None; }
    }
    pub fn revoke_connector(&mut self, connector: &str) {
        let keys: Vec<_> = self.routes.keys().filter(|k| k.connector == connector).cloned().collect();
        for key in keys { self.disconnect(&key); }
    }
    pub fn revoke_all(&mut self) {
        let keys: Vec<_> = self.routes.keys().cloned().collect();
        for key in keys { self.disconnect(&key); }
    }
    pub fn expire(&mut self, now: u64) -> Result<(), Error> { self.observe(now) }
    pub fn is_live(&self, binding: &Binding) -> bool {
        self.routes.get(&binding.key).is_some_and(|r|
            &r.catalog.session().binding == binding && !r.transport.is_closed()
            && r.transport.sdk.live().ok().as_ref() == Some(r.catalog.session())
            && self.observed < r.expires)
    }
    pub(super) fn session_fence(&self, binding: &Binding) -> Option<([u8;32], u64)> {
        if !self.is_live(binding) { return None; }
        let route = self.routes.get(&binding.key)?;
        Some((route.catalog.session().incarnation, route.expires))
    }
    fn materialize(&self, manager: &mut ConnectorManager, candidate: Candidate, now: u64)
        -> Result<(crate::toolset::Handle, String), Error> {
        let key = &candidate.descriptor.key;
        let account = AccountKey { connector: key.connector.clone(), account: key.account.clone() };
        let route = self.routes.get(&account).ok_or(Error::Closed)?;
        let binding = &route.catalog.session().binding;
        if !self.is_live(binding) || now >= route.expires
            || !route.catalog.descriptors().contains(&candidate.descriptor) {
            return Err(Error::Stale);
        }
        let exposure = manager.exposure(binding, key, now).map_err(|_| Error::Stale)?;
        // A catalog with same name but changed action, description or schema
        // is not interchangeable with the manager's reviewed exposure.
        if exposure.descriptor != candidate.descriptor { return Err(Error::Stale); }
        manager.preflight(&exposure, binding, now).map_err(|_| Error::Stale)?;
        let schema = route.catalog.input_schema(key).ok_or(Error::Invalid)?;
        Ok((candidate.handle, schema.to_owned()))
    }
    /// F10/F17 materialization: all AlwaysExposed + exact requested OnDemand
    /// keys, bound to live reviewed sessions. No fallback on missing schemas.
    /// Host must first sync the registry from authoritative current grants.
    pub fn snapshot(&mut self, manager: &mut ConnectorManager, registry: &mut ToolRegistry,
        turn: u64, on_demand: &[ToolKey], max_bytes: usize, now: u64)
        -> Result<PromptSnapshot, Error> {
        self.observe(now)?;
        if manager.scope != self.scope || registry.scope() != &self.scope {
            return Err(Error::Stale);
        }
        if on_demand.len() > super::MAX_TOOLS { return Err(Error::Limit); }
        let mut candidates = BTreeMap::new();
        for c in registry.prompt_entries(now).map_err(|_| Error::Stale)? {
            candidates.insert(c.descriptor.key.clone(), c);
        }
        let mut requested = BTreeSet::new();
        for key in on_demand {
            if !requested.insert(key) { return Err(Error::Invalid); }
            let c = registry.selected(key, now).map_err(|_| Error::Stale)?;
            candidates.insert(key.clone(), c);
        }
        let mut supplied = Vec::new();
        for c in candidates.into_values() { supplied.push(self.materialize(manager, c, now)?); }
        registry.snapshot(turn, supplied, max_bytes, now).map_err(|_| Error::Invalid)
    }
}
impl Drop for Router {
    fn drop(&mut self) { self.revoke_all(); }
}
impl Transport for Router {
    fn invoke(&mut self, mut invocation: Invocation<'_>) -> Result<Report, TransportError> {
        self.last = None;
        if invocation.scope() != &self.scope || !invocation.checkpoint()
            || !self.is_live(invocation.binding()) {
            return Err(TransportError);
        }
        let key = invocation.binding().key.clone();
        let id = invocation.fingerprint();
        let route = self.routes.get_mut(&key).ok_or(TransportError)?;
        // Reject approvals extending beyond the session's verified lifetime.
        // The dispatcher enforces its own monotonic deadline at each checkpoint.
        if invocation.deadline_ms() > route.expires {
            return Err(TransportError);
        }
        self.last = Some((key, id));
        route.transport.invoke(invocation)
    }
    fn quarantine(&mut self, fingerprint: [u8;32]) {
        if let Some((key, id)) = self.last.take() {
            if id == fingerprint { self.disconnect(&key); }
            else { self.revoke_all(); }
        }
    }
}
