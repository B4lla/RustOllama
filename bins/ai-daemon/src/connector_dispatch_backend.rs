//! F01-owned MCP journal consumer. Integration source for the newer F01
//! schema (0018/0031/0032); register only after the F01 branch is reconciled.
//! No new SQLite instance, implicit grants, IPC endpoint or secret access.
//! Run on a dedicated blocking host thread with the canonical Instance lease.
use ai_domain::RunId;
use ai_persistence::{Instance, CatalogKey, ConnectorAccountKey, ConnectorEnvironment,
    ConnectorCallSpec, PolicyDecision, ToolAction, connector_dispatch::Classification};
use ai_provider_gateway::credential_broker::host::Clock;
use ai_tool_broker::{Action, Scope, connectors::{Binding, Environment,
    invocation::{Outcome, Output, dispatcher::{Intent, JournalError, Permissions,
        f01::{Backend, F01Journal, Projection, Reservation}}}}};
use std::{cell::Cell, future::Future, time::{Duration, Instant}};
use tokio::{runtime::{Handle, Runtime}, sync::watch};

type Result<T> = std::result::Result<T, JournalError>;

/// Created only by the authenticated F18 host from the SAME registered
/// supervisor stop channel, not an independent flag or model-provided value.
/// Host must retain the registration/receipt until F01 closes and hands off.
pub struct RegisteredStop {
    fingerprint: [u8;32],
    expires_ms: u64,
    receiver: watch::Receiver<bool>,
}
impl RegisteredStop {
    pub fn from_host(fingerprint:[u8;32],expires_ms:u64,receiver:watch::Receiver<bool>)->Result<Self>{
        if fingerprint==[0;32]||expires_ms==0||*receiver.borrow()||receiver.has_changed().is_err(){
            return Err(JournalError);
        }
        Ok(Self{fingerprint,expires_ms,receiver})
    }
}
struct StopFence {
    registration: RegisteredStop,
    until: Instant,
    latched: Cell<bool>,
}
impl StopFence {
    fn new(r:&Reservation,registration:RegisteredStop,now:u64)->Result<Self>{
        let expires=registration.expires_ms.min(r.intent.approval_expires_ms).min(r.intent.review.deadline_ms);
        let remaining=expires.checked_sub(now).filter(|n|*n>0&&*n<=60_000).ok_or(JournalError)?;
        if registration.fingerprint!=r.intent.review.request.fingerprint||
            *registration.receiver.borrow()||registration.receiver.has_changed().is_err(){
            return Err(JournalError);
        }
        let until=Instant::now().checked_add(Duration::from_millis(remaining)).ok_or(JournalError)?;
        Ok(Self{registration,until,latched:Cell::new(false)})
    }
    fn check(&self,now:u64)->Result<()>{
        if self.latched.get()||now>=self.registration.expires_ms||Instant::now()>=self.until
            ||*self.registration.receiver.borrow()||self.registration.receiver.has_changed().is_err(){
            self.latched.set(true);return Err(JournalError);
        }
        Ok(())
    }
}

/// Producer is the actual daemon/F18 authenticated registry, not a generic
/// MCP proxy. In particular, F18's current fixed read operations cannot
/// mint a grant for arbitrary MCP tools. Unsupported calls must fail closed.
/// No method here receives token bytes, model-selected account IDs or raw output.
pub trait Authority: Clock {
    fn permissions(&self,scope:&Scope)->Result<Permissions>;
    fn project(&mut self,intent:&Intent,binding:&Binding,now:u64)->Result<Projection>;
    /// Consume actual authenticated approval; register exact stop authority
    /// without starting physical I/O. F01 reserve must precede any effect.
    fn admit(&mut self,reservation:&Reservation,now:u64)->Result<RegisteredStop>;
    /// Verify live scope, principal lease, account epoch, policy, F18 grant
    /// and credential generation. Do not use the stop flag as sole authority.
    fn current(&self,reservation:&Reservation,now:u64)->Result<()>;
    fn stop(&self,reservation:&Reservation);
    /// Verify independent physical evidence and F18 durable terminal
    /// acceptance for this exact fingerprint. No synthetic evidence IDs.
    fn terminal(&mut self,reservation:&Reservation,output:&Output,now:u64)->Result<()>;
    /// Explicit recovery of the original effect only, with independent
    /// classification. Cannot infer a success from an Ambiguous outcome.
    fn reconcile(&mut self,reservation:&Reservation,output:&Output,now:u64)->Result<Classification>;
    fn delivery(&self,reservation:&Reservation,output:&Output,now:u64)->Result<()>;
}
struct Flight { reservation:Reservation, stop:StopFence }
struct Completed { flight:Flight, audit:Output }

pub struct DaemonBackend<'a,A:Authority> {
    instance:&'a Instance,
    runtime:Runtime,
    uid:u32,
    scope:Scope,
    authority:A,
    last:Cell<u64>,
    clock_failed:Cell<bool>,
    active:Option<Flight>,
    completed:Option<Completed>,
}
fn action(a:Action)->ToolAction{
    match a{Action::Read=>ToolAction::Read,Action::Write=>ToolAction::Write,
        Action::Execute=>ToolAction::Execute,Action::Network=>ToolAction::Network,
        Action::Credential=>ToolAction::Credential,Action::Delete=>ToolAction::Delete,
        Action::GitMutation=>ToolAction::GitMutation,Action::Install=>ToolAction::Install}
}
fn environment(e:Environment)->ConnectorEnvironment{
    match e{Environment::Development=>ConnectorEnvironment::Development,
        Environment::Test=>ConnectorEnvironment::Test,Environment::Production=>ConnectorEnvironment::Production}
}
fn catalog(p:&Projection)->CatalogKey{
    CatalogKey{account:ConnectorAccountKey{installation:p.installation_id.clone(),
        account:p.account_id.clone(),epoch:p.account_epoch},revision:p.catalog_no}
}
fn spec(p:&Projection)->ConnectorCallSpec{
    ConnectorCallSpec{catalog:catalog(p),activation_version:p.activation_version,
        exposure_version:p.exposure_version,environment:environment(p.binding.environment)}
}
impl<'a,A:Authority> DaemonBackend<'a,A>{
    /// Borrow the SAME Instance returned by credential_runtime::Runtime::instance().
    /// Caller authenticates uid and keeps the principal lease for our lifetime.
    /// No parallel open/initialize; missing migrations or unresolved calls block.
    pub fn attach(instance:&'a Instance,uid:u32,scope:Scope,authority:A)->Result<F01Journal<Self>>{
        if scope.conversation.is_none()||Handle::try_current().is_ok(){return Err(JournalError);}
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|JournalError)?;
        let this=Self{instance,runtime,uid,scope:scope.clone(),authority,last:Cell::new(0),
            clock_failed:Cell::new(false),active:None,completed:None};
        let status=this.db(instance.status())?;
        if status.schema_version<32||!this.clear(&scope)?{return Err(JournalError);}
        F01Journal::new(scope,this)
    }
    fn db<T>(&self,future:impl Future<Output=ai_persistence::Result<T>>)->Result<T>{
        if Handle::try_current().is_ok(){return Err(JournalError);}
        self.runtime.block_on(future).map_err(|_|JournalError)
    }
    fn check_scope(&self,scope:&Scope)->Result<()>{
        if scope!=&self.scope{return Err(JournalError);}Ok(())
    }
    fn clock(&self,floor:u64)->Result<u64>{
        if self.clock_failed.get(){return Err(JournalError);}
        match self.authority.now_ms(){
            Ok(n) if n>=floor&&n>=self.last.get()=>{self.last.set(n);Ok(n)},
            _=>{self.clock_failed.set(true);Err(JournalError)}
        }
    }
    fn deadline(r:&Reservation)->u64{
        r.intent.approval_expires_ms.min(r.intent.review.deadline_ms)
    }
    fn check_flight(&self,f:&Flight,floor:u64)->Result<u64>{
        let now=self.clock(floor)?;
        if now>=Self::deadline(&f.reservation){return Err(JournalError);}
        f.stop.check(now)?;
        self.authority.current(&f.reservation,now)?;
        let after=self.clock(now)?;
        if after>=Self::deadline(&f.reservation){return Err(JournalError);}
        f.stop.check(after)?;Ok(after)
    }
    fn flight(&self,r:&Reservation)->Result<&Flight>{
        self.active.as_ref().filter(|f|&f.reservation==r).ok_or(JournalError)
    }
    fn verify_projection(&self,i:&Intent,b:&Binding,p:&Projection,now:u64)->Result<()>{
        if p.scope!=i.scope||p.run!=i.run||&p.binding!=b||
            p.permission_revision!=i.permission_revision||i.target_sha256!=b.target_sha256{
            return Err(JournalError);
        }
        let run=self.db(self.instance.run_session(self.uid,&i.run))?.ok_or(JournalError)?;
        // Until F01 records an authoritative workspace for unbound chats,
        // refuse to infer it from the caller or from connector installation.
        let project=run.project.ok_or(JournalError)?;
        if run.session!=p.session||Some(&run.conversation)!=i.scope.conversation.as_ref()
            ||project.workspace!=i.scope.workspace||Some(&project.project)!=i.scope.project.as_ref(){
            return Err(JournalError);
        }
        let actual=self.db(self.instance.current_connector_call_spec(self.uid,&p.session,&catalog(p),&p.tool_id,now))?;
        if actual!=spec(p){return Err(JournalError);}
        let policy=self.db(self.instance.evaluate_tool_policy(self.uid,&p.session,action(i.review.request.action),i.target_sha256,now))?;
        if policy.decision==PolicyDecision::Deny||policy.hash!=p.policy_hash||policy.workspace_revision!=p.workspace_revision{
            return Err(JournalError);
        }
        Ok(())
    }
}
impl<A:Authority> Backend for DaemonBackend<'_,A>{
    fn permissions(&self,scope:&Scope)->Result<Permissions>{
        self.check_scope(scope)?;
        // This is a restrictive per-tool projection only; authoritative
        // F01 evaluation is repeated at reservation and every checkpoint.
        self.authority.permissions(scope)
    }
    fn replace_permissions(&mut self,_expected:u64,_next:&Permissions)->Result<()>{
        // F01's native policy editor owns policy-layer CAS. Do not fabricate
        // a per-tool revision or mirror authority to a second store.
        Err(JournalError)
    }
    fn clear(&self,scope:&Scope)->Result<bool>{
        self.check_scope(scope)?;
        if self.clock_failed.get(){return Err(JournalError);}
        Ok(self.active.is_none()&&self.db(self.instance.connector_dispatch_clear(self.uid,scope))?)
    }
    fn resolve(&mut self,i:&Intent,b:&Binding,now:u64)->Result<Projection>{
        self.check_scope(&i.scope)?;
        let observed=self.clock(now)?;
        let p=self.authority.project(i,b,observed)?;
        let after=self.clock(observed)?;
        self.verify_projection(i,b,&p,after)?;
        self.clock(after)?;Ok(p)
    }
    fn reserve(&mut self,r:&Reservation,args:&str)->Result<()>{
        self.check_scope(&r.intent.scope)?;
        if !self.clear(&r.intent.scope)?{return Err(JournalError);}
        self.completed=None;
        let now=self.clock(r.dispatch_ms)?;
        self.verify_projection(&r.intent,&r.live.binding,&r.live,now)?;
        let admitted=self.clock(now)?;
        let registration=self.authority.admit(r,admitted)?;
        let stop=match StopFence::new(r,registration,admitted){
            Ok(stop)=>stop,Err(e)=>{self.authority.stop(r);return Err(e);}
        };
        // Retain stop authority even when SQLite commit status is uncertain.
        self.active=Some(Flight{reservation:r.clone(),stop});
        let result=(||{
            self.check_flight(self.flight(r)?,admitted)?;
            self.db(self.instance.reserve_authenticated_connector_dispatch(self.uid,r,args))?;
            self.active(r,r.dispatch_ms)
        })();
        if result.is_err(){self.authority.stop(r);}
        result
    }
    fn active(&self,r:&Reservation,now:u64)->Result<()>{
        let f=self.flight(r)?;
        let before=self.check_flight(f,now)?;
        self.db(self.instance.authoritative_connector_dispatch_active(self.uid,r,before))?;
        self.check_flight(f,before)?;Ok(())
    }
    fn unknown(&mut self,r:&Reservation,now:u64)->Result<()>{
        self.flight(r)?;
        self.authority.stop(r);
        // Best effort with the last already-observed timestamp. If no
        // reservation committed or a terminal already exists, retain hold
        // and require recovery; never fabricate a dispatch.
        let recorded=now.max(self.last.get());
        self.db(self.instance.connector_dispatch_unknown(self.uid,r,recorded))
    }
    fn terminal(&mut self,r:&Reservation,o:&Output,now:u64)->Result<()>{
        self.active(r,now)?;
        let at=self.check_flight(self.flight(r)?,now)?;
        self.authority.terminal(r,o,at)?;
        let checked=self.check_flight(self.flight(r)?,at)?;
        self.db(self.instance.authoritative_connector_dispatch_terminal(self.uid,r,o,checked))?;
        // DB terminal is irrevocable. Late stop suppresses egress rather
        // than rewriting a successful durable record as Unknown.
        let publish=o.outcome==Outcome::Completed&&self.check_flight(self.flight(r)?,checked).is_ok();
        let flight=self.active.take().ok_or(JournalError)?;
        self.completed=if publish{Some(Completed{flight,audit:o.clone()})}else{None};
        Ok(())
    }
    fn reconcile(&mut self,r:&Reservation,o:&Output,now:u64)->Result<()>{
        self.flight(r)?;
        if o.outcome!=Outcome::Ambiguous{return Err(JournalError);}
        self.authority.stop(r);
        let observed=self.authority.now_ms().map_err(|_|JournalError)?;
        if observed<now||observed<self.last.get(){return Err(JournalError);}
        let class=self.authority.reconcile(r,o,observed)?;
        let after=self.authority.now_ms().map_err(|_|JournalError)?;
        if after<observed{return Err(JournalError);}
        self.db(self.instance.connector_dispatch_reconcile(self.uid,r,o,class,after))?;
        self.active=None;self.completed=None;Ok(())
    }
    fn deliver(&self,scope:&Scope,run:&RunId,fingerprint:[u8;32],now:u64)->Result<()>{
        self.check_scope(scope)?;
        let done=self.completed.as_ref().filter(|d|&d.flight.reservation.intent.run==run
            &&d.audit.fingerprint==fingerprint&&&d.flight.reservation.intent.scope==scope).ok_or(JournalError)?;
        if self.active.is_some(){return Err(JournalError);}
        let at=self.check_flight(&done.flight,now)?;
        self.db(self.instance.authoritative_connector_dispatch_delivery(self.uid,&done.flight.reservation,&done.audit,at))?;
        let after=self.check_flight(&done.flight,at)?;
        self.authority.delivery(&done.flight.reservation,&done.audit,after)?;
        self.check_flight(&done.flight,after)?;Ok(())
    }
}
impl<A:Authority> Drop for DaemonBackend<'_,A>{
    fn drop(&mut self){
        if let Some(f)=&self.active{self.authority.stop(&f.reservation);}
        // Never clear a durable hold on Drop; recovery owns it.
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn registration_rejects_closed_or_requested_signal(){
        let (sender,receiver)=watch::channel(false);
        assert!(RegisteredStop::from_host([0;32],100,receiver.clone()).is_err());
        assert!(RegisteredStop::from_host([1;32],100,receiver.clone()).is_ok());
        sender.send_replace(true);
        assert!(RegisteredStop::from_host([1;32],100,receiver).is_err());
        let (sender,receiver)=watch::channel(false);
        drop(sender);
        assert!(RegisteredStop::from_host([1;32],100,receiver).is_err());
    }
    #[test]
    fn stop_latches_even_if_sender_resets(){
        let (sender,receiver)=watch::channel(false);
        let stop=StopFence{registration:RegisteredStop{fingerprint:[1;32],expires_ms:100,receiver},
            until:Instant::now()+Duration::from_secs(10),latched:Cell::new(false)};
        assert!(stop.check(1).is_ok());
        sender.send_replace(true);assert!(stop.check(2).is_err());
        sender.send_replace(false);assert!(stop.check(3).is_err());
    }
}
