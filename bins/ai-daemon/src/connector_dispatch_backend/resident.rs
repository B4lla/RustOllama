//! F01-owned MCP journal consumer. Integration source for the newer F01
//! schema (0018/0031/0032); register only after the F01 branch is reconciled.
//! No new SQLite instance, implicit grants, IPC endpoint or secret access.
//! Run on a dedicated blocking host thread with the canonical Instance lease.
use ai_domain::RunId;
use ai_persistence::{Instance, CatalogKey, ConnectorAccountKey, ConnectorEnvironment,
    ConnectorCallSpec, PolicyDecision, ToolAction, connector_dispatch::Classification};
use ai_provider_gateway::credential_broker::{CredentialRef,Grant,host::Clock,
    mcp_adapter::McpOperation,supervised::StopObservation};
use ai_tool_broker::{Action, Scope, connectors::{Binding, Environment,
    invocation::{Outcome, Output, dispatcher::{Intent, JournalError, Permissions,
        f01::{Backend, F01Journal, Projection, Reservation},mcp::Session},MAX_OUTPUT_BYTES}}};
use std::{cell::Cell, future::Future, time::{Duration, Instant}};
use tokio::runtime::{Handle, Runtime};

type Result<T> = std::result::Result<T, JournalError>;

/// Created only by the authenticated F18 host from the SAME registered
/// supervisor stop channel, not an independent flag or model-provided value.
/// Host must retain the registration/receipt until F01 closes and hands off.
pub struct RegisteredStop {
    fingerprint: [u8;32],
    operation: [u8;32],
    grant: Grant,
    expires_ms: u64,
    observer: StopObservation,
}
impl RegisteredStop {
    pub fn from_registration(op:&McpOperation,registration:&ai_provider_gateway::credential_broker::host::McpRegistration,now:u64)->Result<Self>{
        let observer=registration.observer();let grant=registration.grant();let expires_ms=observer.deadline_ms();
        if registration.operation()!=op.digest()||observer.stopped()||now>=expires_ms
            ||expires_ms>grant.expires_ms||expires_ms>op.deadline_ms(){return Err(JournalError);}
        Ok(Self{fingerprint:op.fingerprint(),operation:op.digest(),grant,expires_ms,observer})
    }

}
struct StopFence {
    registration: RegisteredStop,
    until: Instant,
    latched: Cell<bool>,
}
impl StopFence {
    fn new(r:&Reservation,op:&McpOperation,registration:RegisteredStop,now:u64)->Result<Self>{
        let expires=registration.expires_ms.min(r.intent.approval_expires_ms).min(r.intent.review.deadline_ms);
        let remaining=expires.checked_sub(now).filter(|n|*n>0&&*n<=60_000).ok_or(JournalError)?;
        if !op.matches_reservation(r)||registration.fingerprint!=op.fingerprint()
            ||registration.operation!=op.digest()||registration.observer.stopped()
            ||registration.expires_ms>registration.grant.expires_ms
            ||registration.expires_ms>op.deadline_ms(){
            return Err(JournalError);
        }
        let until=Instant::now().checked_add(Duration::from_millis(remaining)).ok_or(JournalError)?;
        Ok(Self{registration,until,latched:Cell::new(false)})
    }
    fn check(&self,now:u64)->Result<()>{
        if self.latched.get()||now>=self.registration.expires_ms||Instant::now()>=self.until
            ||self.registration.observer.stopped(){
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
    /// Resolve authenticated session and opaque credential slot, not a
    /// model-provided name/locator. No vault material leaves the host.
    fn mcp_identity(&mut self,reservation:&Reservation,now:u64)->Result<(Session,CredentialRef)>;
    /// Called only AFTER the F01 transaction commits. Issue/redeem the exact
    /// typed F18 grant and arm/register its stop source; no physical I/O yet.
    fn admit(&mut self,reservation:&Reservation,operation:&McpOperation,now:u64)->Result<RegisteredStop>;
    /// Verify live scope, principal lease, account epoch, policy, F18 grant
    /// and credential generation. Do not use the stop flag as sole authority.
    fn current(&self,reservation:&Reservation,operation:&McpOperation,grant:&Grant,now:u64)->Result<()>;
    fn stop(&self,reservation:&Reservation);
    /// Verify independent physical evidence and F18 durable terminal
    /// acceptance for this exact fingerprint. No synthetic evidence IDs.
    fn terminal(&mut self,reservation:&Reservation,operation:&McpOperation,grant:&Grant,output:&Output,now:u64)->Result<()>;
    /// Close the F18 hold only after F01 commits and the actual terminal
    /// is re-read. Implement with settlement::close, not a local success bit.
    fn settle(&mut self,instance:&Instance,uid:u32,reservation:&Reservation,
        operation:&McpOperation,grant:&Grant,output:&Output,now:u64)->Result<()>;
    /// Explicit recovery of the original effect only, with independent
    /// classification. Cannot infer a success from an Ambiguous outcome.
    fn reconcile(&mut self,reservation:&Reservation,output:&Output,now:u64)->Result<Classification>;
    fn delivery(&self,reservation:&Reservation,operation:&McpOperation,grant:&Grant,output:&Output,now:u64)->Result<()>;
}
struct Flight { reservation:Reservation, operation:McpOperation, stop:Option<StopFence> }
impl Flight {
    fn stop_fence(&self)->Result<&StopFence>{self.stop.as_ref().ok_or(JournalError)}
    fn grant(&self)->Result<Grant>{Ok(self.stop_fence()?.registration.grant)}
}
struct Completed { flight:Flight, audit:Output }
pub mod settlement;
#[cfg(feature="linux-mcp-oauth")]
pub mod oauth_authority;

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
pub(crate) fn environment(e:Environment)->ConnectorEnvironment{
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
        if scope.conversation.is_none()||scope.project.is_none()||Handle::try_current().is_ok()
            ||ai_ipc::linux::local_uid().ok()!=Some(uid){return Err(JournalError);}
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|JournalError)?;
        let this=Self{instance,runtime,uid,scope:scope.clone(),authority,last:Cell::new(0),
            clock_failed:Cell::new(false),active:None,completed:None};
        let status=this.db(instance.status())?;
        // F01 0032 alone is insufficient: F18 requires the anchored journals
        // at 0044 as well. Never enable the combined path on a partial schema.
        if status.schema_version!=ai_persistence::CURRENT_SCHEMA_VERSION||!status.wal_enabled{return Err(JournalError);}
        this.db(instance.verify_live_tool_scope(uid,&scope))?;
        if !this.clear(&scope)?{return Err(JournalError);}
        F01Journal::new(scope,this)
    }
    fn db<T:Send>(&self,future:impl Future<Output=ai_persistence::Result<T>>+Send)->Result<T>{
        // Remote SDK checkpoints can run within a different current-thread
        // runtime. Do not nest block_on there. This bounded, joined worker
        // performs only the database observation; no external I/O or replay.
        // A persistent serialized DB worker can replace it before activation.
        if Handle::try_current().is_ok(){
            std::thread::scope(|scope|{
                let runtime=&self.runtime;
                std::thread::Builder::new().name("mcp-f01-check".into())
                    .spawn_scoped(scope,move||runtime.block_on(future))
                    .map_err(|_|JournalError)?.join().map_err(|_|JournalError)?
                    .map_err(|_|JournalError)
            })
        }else{self.runtime.block_on(future).map_err(|_|JournalError)}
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
        let stop=f.stop_fence()?;
        stop.check(now)?;
        self.authority.current(&f.reservation,&f.operation,&stop.registration.grant,now)?;
        let after=self.clock(now)?;
        if after>=Self::deadline(&f.reservation){return Err(JournalError);}
        stop.check(after)?;Ok(after)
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
        self.db(self.instance.verify_live_tool_scope(self.uid,&i.scope))?;
        let identity=self.db(self.instance.connector_dispatch_identity(self.uid,&p.session,&catalog(p),&p.tool_id,i.target_sha256,now))?;
        if identity.spec!=spec(p)||identity.manifest_hash!=b.manifest_sha256
            ||identity.manifest_version!=i.key.version||identity.schema_hash!=i.review.schema_sha256
            ||identity.action!=action(i.review.request.action)||identity.expires_ms<=now
            ||identity.policy_hash!=p.policy_hash||identity.workspace_revision!=p.workspace_revision{
            return Err(JournalError);
        }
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
        let identity_at=self.clock(now)?;
        let (session,credential)=self.authority.mcp_identity(r,identity_at)?;
        let identity=self.db(self.instance.connector_dispatch_identity(self.uid,&r.live.session,
            &catalog(&r.live),&r.live.tool_id,r.intent.target_sha256,identity_at))?;
        if identity.credential_ref!=super::credential_ref(&credential){return Err(JournalError);}
        let at=self.clock(identity_at)?;
        let operation=McpOperation::new(r,&session,&credential,at,MAX_OUTPUT_BYTES as u64)
            .map_err(|_|JournalError)?;
        // Retain the exact declaration before the write, but do NOT mint a
        // grant or arm a supervisor until the F01 transaction succeeds.
        self.active=Some(Flight{reservation:r.clone(),operation:operation.clone(),stop:None});
        let result=(||{
            self.db(self.instance.reserve_authenticated_connector_dispatch(self.uid,r,args))?;
            let admitted=self.clock(at)?;
            self.db(self.instance.authoritative_connector_dispatch_active(self.uid,r,admitted))?;
            let fresh=self.clock(admitted)?;
            let registration=self.authority.admit(r,&operation,fresh)?;
            let checked=self.clock(fresh)?;
            let stop=StopFence::new(r,&operation,registration,checked)?;
            self.active.as_mut().ok_or(JournalError)?.stop=Some(stop);
            self.active(r,checked)
        })();
        if result.is_err(){
            self.authority.stop(r);
            // Reservation may have committed; never manufacture a second one.
            let _=self.db(self.instance.connector_dispatch_unknown(self.uid,r,self.last.get().max(r.dispatch_ms)));
        }
        result
    }
    fn active(&self,r:&Reservation,now:u64)->Result<()>{
        let f=self.flight(r)?;
        let result=(||{
            let before=self.check_flight(f,now)?;
            self.db(self.instance.authoritative_connector_dispatch_active(self.uid,r,before))?;
            self.check_flight(f,before)?;Ok(())
        })();
        if result.is_err(){self.authority.stop(r);}
        result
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
        let (operation,grant)={let f=self.flight(r)?;(f.operation.clone(),f.grant()?)};
        self.authority.terminal(r,&operation,&grant,o,at)?;
        // F18 is now terminal, not Dispatched. Keep the original stop
        // source alive through the F01 transaction; do not ask for a
        // second live-dispatch grant. Settlement verifies both journals.
        let checked=self.clock(at)?;
        self.flight(r)?.stop_fence()?.check(checked)?;
        self.db(self.instance.authoritative_connector_dispatch_terminal(self.uid,r,o,checked))?;
        let fresh=self.clock(checked)?;
        self.flight(r)?.stop_fence()?.check(fresh)?;
        self.authority.settle(self.instance,self.uid,r,&operation,&grant,o,fresh)?;
        // Both journals closed. The original stop sender may now be gone;
        // it must not be used as authority for the separate egress check.
        let flight=self.active.take().ok_or(JournalError)?;
        self.completed=if o.outcome==Outcome::Completed{
            Some(Completed{flight,audit:o.clone()})
        }else{None};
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
        let at=self.clock(now)?;
        let deadline=Self::deadline(&done.flight.reservation).min(done.flight.stop_fence()?.registration.expires_ms);
        if at>=deadline{return Err(JournalError);}
        self.db(self.instance.authoritative_connector_dispatch_delivery(self.uid,&done.flight.reservation,&done.audit,at))?;
        let after=self.clock(at)?;
        if after>=deadline{return Err(JournalError);}
        // Fresh authenticated F18 terminal and egress policy; never treat
        // successful dispatch as an implicit permission to disclose.
        self.authority.delivery(&done.flight.reservation,&done.flight.operation,&done.flight.grant()?,&done.audit,after)?;
        if self.clock(after)? >= deadline{return Err(JournalError);}
        Ok(())
    }
}
impl<A:Authority> Drop for DaemonBackend<'_,A>{
    fn drop(&mut self){
        if let Some(f)=&self.active{self.authority.stop(&f.reservation);}
        // Never clear a durable hold on Drop; recovery owns it.
    }
}

// StopObservation regression lives in F18 supervised.rs so tests use the
// actual private StopSource rather than manufacturing a daemon watch channel.
