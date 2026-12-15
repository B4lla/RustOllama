//! Principal-local in-memory custody for connector OAuth only.
//! Not an OS vault, IPC service, durable journal or provider credential broker.
use super::{Binding, Error, Hash, RefreshPlan, Token, revocation};
use crate::{
    Scope,
    connectors::{AccountKey, ConnectorManager, Transport},
    mcp_legacy::close,
};
use std::collections::BTreeMap;

const MAX_ACCOUNTS: usize = 256;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Connected,
    Expired,
    Refreshing,
    Closing,
    Revoking,
    Parked,
    Disconnected,
    Uncertain,
}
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
    Refreshing {
        authorization: Hash,
        generation: u32,
    },
    Closing {
        id: Hash,
        token: Token,
    },
    Revoking {
        batch: Hash,
    },
    #[cfg(feature = "connector-vault-lab")]
    Parked(super::vault::Reference),
    Disconnected,
    Uncertain,
}
struct Slot {
    binding: Binding,
    state: SlotState,
}
pub struct Book {
    scope: Scope,
    observed: u64,
    slots: BTreeMap<AccountKey, Slot>,
}

fn key(b: &Binding) -> AccountKey {
    AccountKey {
        connector: b.connector.clone(),
        account: b.account.clone(),
    }
}
impl Book {
    pub(crate) fn single_account(&self,b:&Binding)->bool {
        self.slots.len()==1&&self.slot(b).is_ok()
    }
    #[cfg(feature="mcp-broker-custody")]
    pub(super) fn from_broker_token(t:Token,now:u64)->Self {
        let b=t.binding.clone();
        let mut slots=BTreeMap::new();
        slots.insert(key(&b),Slot{binding:b.clone(),state:SlotState::Ready(t)});
        Self{scope:b.scope,observed:now,slots}
    }
    #[cfg(feature="mcp-broker-custody")]
    pub(super) fn wipe_broker_token(&mut self){
        use zeroize::Zeroize;
        for slot in self.slots.values_mut(){
            if let SlotState::Ready(t)=&mut slot.state{
                t.access.zeroize();
                if let Some(r)=&mut t.refresh{r.secret.zeroize();}
            }
        }
        self.slots.clear();
    }
    pub fn new(scope: Scope) -> Result<Self, Error> {
        if scope.conversation.is_none() {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            observed: 0,
            slots: BTreeMap::new(),
        })
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.observed {
            return Err(Error::Stale);
        }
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
        if !manager.installed().any(|m| {
            m.connector == b.connector
                && m.manifest_sha256 == b.manifest
                && m.transport == Transport::RemoteHttp
        }) {
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn slot(&self, b: &Binding) -> Result<&Slot, Error> {
        let s = self.slots.get(&key(b)).ok_or(Error::Stale)?;
        if &s.binding != b {
            return Err(Error::Stale);
        }
        Ok(s)
    }
    /// Reject occupied, stale or uncertain epochs before browser/network.
    /// Caller holds exclusive account authority across preflight/admit.
    pub fn preflight_login(
        &mut self,
        manager: &ConnectorManager,
        b: &Binding,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, b)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        match self.slots.get(&key(b)) {
            Some(s) if b.account_epoch <= s.binding.account_epoch => Err(Error::Stale),
            Some(s) if !matches!(&s.state, SlotState::Disconnected) => Err(Error::Denied),
            None if self.slots.len() >= MAX_ACCOUNTS => Err(Error::Capacity),
            _ => Ok(()),
        }
    }
    /// Fence a login whose token exchange may have taken effect, without
    /// retaining its code/token or allowing a same-epoch replay.
    pub fn lose_login(
        &mut self,
        manager: &mut ConnectorManager,
        b: &Binding,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        self.preflight_login(manager, b, now, host_authorized)?;
        manager.disconnect(&key(b)).map_err(|_| Error::Denied)?;
        self.slots.insert(
            key(b),
            Slot {
                binding: b.clone(),
                state: SlotState::Uncertain,
            },
        );
        Ok(())
    }
    /// Fresh login only; a retired account epoch cannot be resurrected.
    /// New epoch after uncertainty needs explicit host reconciliation.
    pub fn admit(
        &mut self,
        manager: &mut ConnectorManager,
        b: &Binding,
        token: Token,
        now: u64,
        host_authorized: bool,
        uncertainty_reconciled: bool,
    ) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, b)?;
        if !host_authorized || token.generation != 0 {
            return Err(Error::Denied);
        }
        token.bearer(b, &token.metadata.resource, now)?;
        let k = key(b);
        match self.slots.get(&k) {
            Some(s) if b.account_epoch <= s.binding.account_epoch => return Err(Error::Stale),
            Some(s) => match &s.state {
                SlotState::Disconnected => {}
                SlotState::Uncertain if uncertainty_reconciled => {}
                _ => return Err(Error::Denied),
            },
            None if self.slots.len() >= MAX_ACCOUNTS => return Err(Error::Capacity),
            None => {}
        }
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        self.slots.insert(
            k,
            Slot {
                binding: b.clone(),
                state: SlotState::Ready(token),
            },
        );
        Ok(())
    }
    #[cfg(feature="mcp-broker-custody")]
    pub fn broker_login_ready(&mut self,manager:&ConnectorManager,b:&Binding,now:u64)->Result<View,Error>{
        self.observe(now)?;self.installed(manager,b)?;
        let SlotState::Ready(t)=&self.slot(b)?.state else{return Err(Error::Stale);};
        if t.generation!=0||t.refresh.is_some(){return Err(Error::Denied);}
        t.bearer(b,&t.metadata.resource,now)?;
        self.view(b,now)
    }
    #[cfg(feature="mcp-broker-custody")]
    pub fn take_broker_login(&mut self,manager:&mut ConnectorManager,b:&Binding,
        now:u64,host_authorized:bool)->Result<Token,Error>{
        self.observe(now)?;self.installed(manager,b)?;
        if !host_authorized{return Err(Error::Denied);}
        let slot=self.slot(b)?;
        let SlotState::Ready(t)=&slot.state else{return Err(Error::Stale);};
        if t.generation!=0||t.refresh.is_some(){return Err(Error::Denied);}
        t.bearer(b,&t.metadata.resource,now)?;
        let k=key(b);
        manager.disconnect(&k).map_err(|_|Error::Denied)?;
        let slot=self.slots.get_mut(&k).ok_or(Error::Stale)?;
        let SlotState::Ready(token)=std::mem::replace(&mut slot.state,SlotState::Uncertain)
            else{return Err(Error::Stale);};
        // Even after a successful transfer the old Book remains retired.
        // Its same epoch must never be logged in again; F18 now owns it.
        Ok(token)
    }
    /// Failed post-exchange adoption: retire ONLY this account epoch and
    /// wipe its resident token. Do not disturb an unrelated account or a
    /// pending revocation/refresh. This does not revoke at the issuer.
    #[cfg(feature="mcp-broker-custody")]
    pub fn abandon_broker_login(&mut self,manager:&mut ConnectorManager,b:&Binding)->Result<(),Error>{
        use zeroize::Zeroize;
        self.manager(manager,b)?;
        let k=key(b);
        self.slot(b)?;
        let slot=self.slots.get_mut(&k).ok_or(Error::Stale)?;
        match &mut slot.state{
            SlotState::Ready(t)=>{
                t.access.zeroize();
                if let Some(refresh)=&mut t.refresh{refresh.secret.zeroize();}
                slot.state=SlotState::Uncertain;
            },
            SlotState::Uncertain=>{},
            _=>return Err(Error::Denied),
        }
        manager.disconnect(&k).map_err(|_|Error::Denied)?;
        Ok(())
    }
    /// Called only after the host verifies the exact F01 publication and F18 slot.
    #[cfg(feature="mcp-broker-custody")]
    pub fn finish_broker_login(&mut self,manager:&mut ConnectorManager,b:&Binding,
        record:&super::broker_record::Record,now:u64)->Result<(),Error>{
        self.observe(now)?;
        self.installed(manager,b)?;
        if record.binding()!=b||now>=record.expires_ms(){return Err(Error::Stale);}
        let k=key(b);
        if !matches!(&self.slot(b)?.state,SlotState::Uncertain){return Err(Error::Stale);}
        manager.disconnect(&k).map_err(|_|Error::Denied)?;
        self.slots.get_mut(&k).ok_or(Error::Stale)?.state=SlotState::Disconnected;
        Ok(())
    }
    pub fn view(&mut self, b: &Binding, now: u64) -> Result<View, Error> {
        self.observe(now)?;
        let slot = self.slot(b)?;
        let (state, generation, expires_ms, authorization) = match &slot.state {
            SlotState::Ready(t) => (
                if now >= t.expires {
                    State::Expired
                } else {
                    State::Connected
                },
                Some(t.generation),
                Some(t.expires),
                Some(t.authorization),
            ),
            SlotState::Refreshing { generation, .. } => {
                (State::Refreshing, Some(*generation), None, None)
            }
            SlotState::Closing { .. } => (State::Closing, None, None, None),
            SlotState::Revoking { .. } => (State::Revoking, None, None, None),
            #[cfg(feature = "connector-vault-lab")]
            SlotState::Parked(r) => (
                State::Parked,
                Some(r.generation()),
                Some(r.expires_ms()),
                Some(r.authorization()),
            ),
            SlotState::Disconnected => (State::Disconnected, None, None, None),
            SlotState::Uncertain => (State::Uncertain, None, None, None),
        };
        Ok(View {
            state,
            account_epoch: b.account_epoch,
            generation,
            expires_ms,
            authorization,
        })
    }
    /// Trusted adapter only. Borrowed credential cannot outlive this book.
    /// Host must serialize revocation with in-flight I/O, and enforce
    /// authoritative account/policy state at dispatch and completion.
    pub fn token(
        &mut self,
        manager: &ConnectorManager,
        live: &Binding,
        resource: &str,
        authorization: Hash,
        now: u64,
    ) -> Result<&Token, Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        let slot = self.slot(live)?;
        let SlotState::Ready(t) = &slot.state else {
            return Err(Error::Denied);
        };
        if t.authorization != authorization {
            return Err(Error::Stale);
        }
        t.bearer(live, resource, now)?;
        Ok(t)
    }
    /// Disable previous tools before any refresh. Old token is consumed;
    /// even an unsuccessful preparation cannot restore it.
    pub fn begin_refresh(
        &mut self,
        manager: &mut ConnectorManager,
        live: &Binding,
        now: u64,
        host_authorized: bool,
    ) -> Result<RefreshPlan, Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        if !matches!(&self.slot(live)?.state, SlotState::Ready(_)) {
            return Err(Error::Denied);
        }
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(Error::Stale)?;
        let SlotState::Ready(t) = std::mem::replace(&mut slot.state, SlotState::Uncertain) else {
            return Err(Error::Stale);
        };
        let plan = t.prepare_refresh(live, now, true)?;
        slot.state = SlotState::Refreshing {
            authorization: plan.request.fingerprint,
            generation: plan.generation,
        };
        Ok(plan)
    }
    /// Commit only the exact pending refresh response. A stale completion
    /// never mutates a newer slot. Tools remain absent until fresh discovery.
    pub fn finish_refresh(
        &mut self,
        manager: &mut ConnectorManager,
        live: &Binding,
        token: Token,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        let slot = self.slot(live)?;
        let SlotState::Refreshing {
            authorization,
            generation,
        } = &slot.state
        else {
            return Err(Error::Stale);
        };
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
        if !matches!(&slot.state, SlotState::Refreshing { authorization, .. } if *authorization == request)
        {
            return Err(Error::Stale);
        }
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = SlotState::Uncertain;
        Ok(())
    }
    /// Local logout is immediate; remote revocation is independent and
    /// optional. The returned batch contains secrets, never serialize it.
    /// If refresh was in flight, its outcome is uncertain; no old token.
    pub fn disconnect(
        &mut self,
        manager: &mut ConnectorManager,
        live: &Binding,
        now: u64,
        host_authorized: bool,
        remote_requested: bool,
    ) -> Result<Option<revocation::Batch>, Error> {
        self.observe(now)?;
        self.manager(manager, live)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        self.slot(live)?;
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(Error::Stale)?;
        // Repeated disconnect must not release an outstanding remote fence.
        if matches!(&slot.state, SlotState::Revoking { .. }) {
            return Err(Error::Stale);
        }
        #[cfg(feature = "connector-vault-lab")]
        if matches!(&slot.state, SlotState::Parked(_)) {
            return Err(Error::Denied);
        }
        match std::mem::replace(&mut slot.state, SlotState::Disconnected) {
            SlotState::Ready(t) if remote_requested => match revocation::Batch::new(t, now) {
                Ok(Some(batch)) => {
                    slot.state = SlotState::Revoking { batch: batch.id() };
                    Ok(Some(batch))
                }
                Ok(None) => Ok(None),
                Err(e) => {
                    slot.state = SlotState::Uncertain;
                    Err(e)
                }
            },
            SlotState::Refreshing { .. } | SlotState::Closing { .. } | SlotState::Uncertain => {
                slot.state = SlotState::Uncertain;
                Ok(None)
            }
            _ => Ok(None),
        }
    }
    /// Close a completed legacy session before optional OAuth revocation.
    /// Withdraw tools and ordinary token access first. Only the exact close
    /// operation may borrow the retained token. Host serializes all I/O.
    pub fn begin_session_close(
        &mut self,
        manager: &mut ConnectorManager,
        live: &Binding,
        attempt: &close::Attempt,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if !host_authorized || attempt.check(live, now).is_err() {
            return Err(Error::Denied);
        }
        let slot = self.slot(live)?;
        let SlotState::Ready(t) = &slot.state else {
            return Err(Error::Stale);
        };
        if t.authorization != attempt.target().authorization {
            return Err(Error::Stale);
        }
        t.bearer(live, attempt.endpoint(), now)?;
        let k = key(live);
        manager.disconnect(&k).map_err(|_| Error::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(Error::Stale)?;
        let SlotState::Ready(token) = std::mem::replace(&mut slot.state, SlotState::Uncertain)
        else {
            return Err(Error::Stale);
        };
        slot.state = SlotState::Closing {
            id: attempt.id(),
            token,
        };
        Ok(())
    }
    pub fn closing_token(
        &mut self,
        manager: &ConnectorManager,
        live: &Binding,
        attempt: &close::Attempt,
        now: u64,
    ) -> Result<&Token, Error> {
        self.observe(now)?;
        self.installed(manager, live)?;
        if attempt.check(live, now).is_err() {
            return Err(Error::Stale);
        }
        let SlotState::Closing { id, token } = &self.slot(live)?.state else {
            return Err(Error::Denied);
        };
        if *id != attempt.id() || token.authorization != attempt.target().authorization {
            return Err(Error::Stale);
        }
        token.bearer(live, attempt.endpoint(), now)?;
        Ok(token)
    }
    /// Close receipt always retires the ordinary credential. Optional OAuth
    /// revocation follows independently, even when the server refused DELETE.
    /// Return the close outcome separately; it never proves token revocation.
    pub fn finish_session_close(
        &mut self,
        live: &Binding,
        receipt: close::Receipt,
        now: u64,
        remote_requested: bool,
        host_authorized: bool,
    ) -> Result<(close::Outcome, Option<revocation::Batch>), Error> {
        self.observe(now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        if !matches!(&self.slot(live)?.state,SlotState::Closing{id,..} if *id==receipt.id()) {
            return Err(Error::Stale);
        }
        let slot = self.slots.get_mut(&key(live)).ok_or(Error::Stale)?;
        let SlotState::Closing { token, .. } =
            std::mem::replace(&mut slot.state, SlotState::Uncertain)
        else {
            return Err(Error::Stale);
        };
        let outcome = receipt.outcome();
        // A DELETE that may still be in flight must not be hidden by a
        // subsequent token acknowledgement. Require reconciliation instead.
        if outcome == close::Outcome::Unknown {
            // The token is retired. Do not start another remote mutation
            // while the prior session operation remains uncertain.
            return Ok((outcome, None));
        }
        let batch = if remote_requested {
            revocation::Batch::new(token, now)?
        } else {
            None
        };
        slot.state = if let Some(b) = &batch {
            SlotState::Revoking { batch: b.id() }
        } else {
            SlotState::Disconnected
        };
        Ok((outcome, batch))
    }
    pub fn lose_session_close(
        &mut self,
        live: &Binding,
        id: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        self.observe(now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        if !matches!(&self.slot(live)?.state,SlotState::Closing{id:pending,..} if *pending==id) {
            return Err(Error::Stale);
        }
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = SlotState::Uncertain;
        Ok(())
    }
    /// Revocation is fenced to an exact outstanding batch. Use this in the
    /// trusted transport current callback, along with live host authority.
    /// A disconnected account without a pending batch is not eligible.
    pub fn revocation_live(&mut self, b: &Binding, batch: Hash, now: u64) -> bool {
        self.observe(now).is_ok()
            && self.slot(b).is_ok_and(
                |s| matches!(&s.state, SlotState::Revoking { batch: id } if *id == batch),
            )
    }
    /// Only a terminal batch can settle the reconnect fence. Any missing
    /// acknowledgement leaves uncertainty; no automatic reconnect or replay.
    pub fn finish_revocation(
        &mut self,
        live: &Binding,
        batch: &revocation::Batch,
        now: u64,
    ) -> Result<State, Error> {
        self.observe(now)?;
        if batch.binding() != live || !batch.settled() {
            return Err(Error::Stale);
        }
        let slot = self.slot(live)?;
        if !matches!(&slot.state, SlotState::Revoking { batch: id } if *id == batch.id()) {
            return Err(Error::Stale);
        }
        let (next, state) = if batch.acknowledged() {
            (SlotState::Disconnected, State::Disconnected)
        } else {
            (SlotState::Uncertain, State::Uncertain)
        };
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = next;
        Ok(state)
    }
    /// Lost batch after dispatch: host explicitly closes the exact fence
    /// into uncertainty. Never treat loss as remote acknowledgement.
    pub fn lose_revocation(
        &mut self,
        live: &Binding,
        batch: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<(), Error> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        if !self.revocation_live(live, batch, now) {
            return Err(Error::Stale);
        }
        self.slots.get_mut(&key(live)).ok_or(Error::Stale)?.state = SlotState::Uncertain;
        Ok(())
    }
    /// Explicit host hook before update/rollback/removal or permission drift.
    /// Removes all affected local tokens, pending operations and exposures.
    /// Host must call even when a manifest is replaced by the same digest.
    /// Do not equate dropping a token with completed remote effects.
    /// The caller holds this book exclusively through lifecycle publication.
    pub fn connector_quiescent(&self,scope:&Scope,connector:&str)->bool{
        &self.scope==scope && self.slots.iter().all(|(key,slot)|
            key.connector!=connector || matches!(&slot.state,SlotState::Disconnected))
    }

    pub fn invalidate_connector(
        &mut self,
        manager: &mut ConnectorManager,
        connector: &str,
        now: u64,
        host_authorized: bool,
    ) -> Result<usize, Error> {
        self.observe(now)?;
        if !host_authorized || manager.scope() != &self.scope || !super::catalog::part(connector) {
            return Err(Error::Denied);
        }
        let ids = std::collections::BTreeSet::from([connector.to_owned()]);
        manager
            .invalidate_connectors(&ids)
            .map_err(|_| Error::Denied)?;
        let mut count = 0;
        for (k, slot) in &mut self.slots {
            if k.connector == connector
                && !matches!(&slot.state, SlotState::Disconnected | SlotState::Uncertain)
            {
                slot.state = SlotState::Uncertain;
                count += 1;
            }
        }
        Ok(count)
    }
}

#[cfg(feature = "connector-vault-lab")]
impl Book {
    pub fn preview_park(
        &mut self,
        manager: &ConnectorManager,
        b: &Binding,
        now: u64,
        host_authorized: bool,
    ) -> std::result::Result<super::vault::Plan, super::vault::Error> {
        use super::vault::Error as V;
        self.observe(now).map_err(|_| V::Stale)?;
        self.installed(manager, b).map_err(|_| V::Denied)?;
        let slot = self.slot(b).map_err(|_| V::Stale)?;
        let SlotState::Ready(t) = &slot.state else {
            return Err(V::Denied);
        };
        super::vault::Plan::park(t, b, now, host_authorized)
    }
    /// Withdraw discovery and move out the only resident token before
    /// writing OS custody. Unknown outcome leaves slot fenced. Journal
    /// must keep the prepared locator until positive reconciliation.
    pub fn park(
        &mut self,
        manager: &mut ConnectorManager,
        b: &Binding,
        vault: &mut super::vault::Vault,
        permit: super::vault::Permit,
        now: u64,
    ) -> std::result::Result<super::vault::Reference, super::vault::Error> {
        use super::vault::{Error as V, Operation};
        self.observe(now).map_err(|_| V::Stale)?;
        self.installed(manager, b).map_err(|_| V::Denied)?;
        permit.check(b, Operation::Park, now)?;
        if !matches!(
            &self.slot(b).map_err(|_| V::Stale)?.state,
            SlotState::Ready(_)
        ) {
            return Err(V::Denied);
        }
        let k = key(b);
        manager.disconnect(&k).map_err(|_| V::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(V::Stale)?;
        let SlotState::Ready(t) = std::mem::replace(&mut slot.state, SlotState::Uncertain) else {
            return Err(V::Stale);
        };
        let r = vault.put(permit, t, b, now)?;
        slot.state = SlotState::Parked(r);
        Ok(r)
    }
    /// Restore only after authenticated journal has fenced the locator.
    /// No implicit restore on startup, no tool exposure before discovery.
    pub fn resume_parked(
        &mut self,
        manager: &mut ConnectorManager,
        b: &Binding,
        m: &super::Metadata,
        vault: &mut super::vault::Vault,
        permit: super::vault::Permit,
        now: u64,
        host_authoritative_journal: bool,
    ) -> std::result::Result<(), super::vault::Error> {
        use super::vault::{Error as V, Operation};
        self.observe(now).map_err(|_| V::Stale)?;
        self.installed(manager, b).map_err(|_| V::Denied)?;
        if !host_authoritative_journal {
            return Err(V::Denied);
        }
        permit.check(b, Operation::Take, now)?;
        let k = key(b);
        match self.slots.get(&k) {
            Some(s)
                if &s.binding == b
                    && matches!(&s.state,SlotState::Parked(r) if *r==permit.reference()) => {}
            None if self.slots.len() < MAX_ACCOUNTS => {}
            _ => return Err(V::Stale),
        }
        manager.disconnect(&k).map_err(|_| V::Denied)?;
        self.slots.insert(
            k.clone(),
            Slot {
                binding: b.clone(),
                state: SlotState::Uncertain,
            },
        );
        let t = vault.take(permit, b, m, now)?;
        self.slots.get_mut(&k).ok_or(V::Stale)?.state = SlotState::Ready(t);
        Ok(())
    }
    /// Local purge of an exactly parked slot; remote revocation is separate.
    /// For an uncertain/orphaned locator, reconcile through durable host
    /// journal and Vault::erase instead; do not assume absent means revoked.
    pub fn erase_parked(
        &mut self,
        manager: &mut ConnectorManager,
        b: &Binding,
        vault: &mut super::vault::Vault,
        permit: super::vault::Permit,
        now: u64,
    ) -> std::result::Result<(), super::vault::Error> {
        use super::vault::{Error as V, Operation};
        self.observe(now).map_err(|_| V::Stale)?;
        self.manager(manager, b).map_err(|_| V::Denied)?;
        permit.check(b, Operation::Erase, now)?;
        if !matches!(&self.slot(b).map_err(|_|V::Stale)?.state,SlotState::Parked(r) if *r==permit.reference())
        {
            return Err(V::Stale);
        }
        let k = key(b);
        manager.disconnect(&k).map_err(|_| V::Denied)?;
        let slot = self.slots.get_mut(&k).ok_or(V::Stale)?;
        slot.state = SlotState::Uncertain;
        vault.erase(permit, b, now)?;
        slot.state = SlotState::Disconnected;
        Ok(())
    }
}
