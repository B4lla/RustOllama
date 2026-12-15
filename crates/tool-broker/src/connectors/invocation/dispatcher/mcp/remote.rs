//! Opt-in reuse of the #23 reviewed HTTPS/SSE path under the #13 dispatcher.
//! No second OAuth implementation or network client; read-only, no automatic
//! login, refresh, re-discovery or replay. Principal-local blocking host only.
use super::{Call, Error, Reply, ReplyKind, ReviewedCatalog, SdkSession, Session};
use crate::{Action, Approval, Policy, Request, connectors::{ConnectorManager, Transport},
    connector_oauth::{self as oauth, custody::Book}, connector_session::{self, Host},
    mcp_call::{self, Profile}, mcp_discovery::{self, Snapshot, Target}, mcp_legacy::Completed,
    toolset::{ToolExposureMode, ToolKey}, web_policy::RemotePolicy};
use ai_domain::EvidenceId;
use std::{cell::RefCell, collections::{BTreeMap, BTreeSet}, time::Duration};

/// Consumed discovery state; no access to the wire session identifier.
pub enum Discovery { Stateless(Snapshot), Streamable2025(Completed) }
impl Discovery {
    pub fn snapshot(&self) -> &Snapshot {
        match self { Self::Stateless(s) => s, Self::Streamable2025(s) => s.snapshot() }
    }
    pub fn reviewed_digest(&self,catalog:&ReviewedCatalog)->[u8;32]{
        catalog.review_digest(self.snapshot().digest())
    }
    pub fn version(&self) -> &str {
        match self { Self::Stateless(_) => mcp_discovery::VERSION,
            Self::Streamable2025(s) => s.version().as_str() }
    }
    /// Construct the reviewed F10 catalog from the exact discovered bytes.
    /// The host reviews the selected names/actions/output projection;
    /// server annotations do not confer execution authority.
    pub fn review(&self,session:Session,target:&Target,
        specs:Vec<super::ReviewedToolSpec>,now:u64)->Result<ReviewedCatalog,Error>{
        if session.binding!=target.binding||session.protocol_revision!=self.version()
            ||specs.is_empty()||matches!(self,Self::Stateless(s) if !s.is_stateless()){
            return Err(Error::Stale);
        }
        let candidates=self.snapshot().candidates(target,now).map_err(|_|Error::Stale)?;
        for spec in &specs{
            if spec.action!=Action::Read{return Err(Error::Invalid);}
            let c=candidates.iter().find(|c|c.name==spec.name).ok_or(Error::Stale)?;
            let description=c.description.filter(|s|!s.trim().is_empty()).unwrap_or(c.name);
            let schema=self.snapshot().schema(target,c.name,c.schema_hash,now,true).map_err(|_|Error::Stale)?;
            if description!=spec.description||schema!=spec.input_schema.as_bytes(){return Err(Error::Stale);}
        }
        ReviewedCatalog::new(session,&target.manifest,specs)
    }
    fn profile(&self) -> Profile<'_> {
        match self { Self::Stateless(s) => Profile::Stateless(s),
            Self::Streamable2025(s) => Profile::Streamable2025(s) }
    }
}

/// Authenticated host, not a model callback. All network approvals remain
/// independent of A3. current() checks actual F01/F18 scope, lease,
/// credential generation, permission and stop signal.
pub trait Authority: Host {
    fn admits(&mut self, session: &Session, target: &Target, snapshot: [u8;32]) -> bool;
    fn terminal_evidence(&mut self, session: &Session, fingerprint: [u8;32],
        is_error: bool, deadline: u64) -> Option<EvidenceId>;
    /// Queue local quarantine/reconciliation only; not permission to issue
    /// DELETE or revoke OAuth remotely. No secret is supplied.
    fn retired(&mut self, session: &Session, fingerprint: [u8;32]);
}
struct Fence<'a,'b,A> {
    authority: &'a mut A,
    call: &'a mut Call<'b>,
    last: u64,
    deadline: u64,
    blocked: bool,
}
impl<A: Authority> Fence<'_, '_, A> {
    fn current(&mut self) -> Option<u64> {
        if self.blocked || !self.call.checkpoint() { self.blocked = true; return None; }
        let now = self.authority.current().filter(|n| *n >= self.last && *n < self.deadline);
        if let Some(now) = now { self.last = now; Some(now) }
        else { self.blocked = true; None }
    }
}
struct FencedHost<'a,'b,'c,A>(&'a RefCell<Fence<'b,'c,A>>);
impl<A: Authority> Host for FencedHost<'_, '_, '_, A> {
    fn current(&mut self) -> Option<u64> { self.0.borrow_mut().current() }
    fn approve(&mut self, request: &Request, description: &str, deadline: u64)
        -> Result<Approval,connector_session::Error> {
        let mut f = self.0.borrow_mut();
        if f.current().is_none() || deadline > f.deadline {
            return Err(connector_session::Error::Denied);
        }
        let approval = f.authority.approve(request, description, deadline)?;
        f.current().ok_or(connector_session::Error::Expired)?;
        Ok(approval)
    }
    fn open_authorization(&mut self, _: &str) -> Result<(),connector_session::Error> {
        Err(connector_session::Error::Denied)
    }
}
async fn wait_stop<A: Authority>(fence: &RefCell<Fence<'_, '_, A>>) {
    loop {
        if fence.borrow_mut().current().is_none() { return; }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}
fn normalized(output: mcp_call::Output, modern: bool, cap: usize) -> Result<(bool, Vec<u8>), Error> {
    let mut object = match output.value {
        serde_json::Value::Object(o) => o, _ => return Err(Error::Invalid),
    };
    if modern && object.remove("resultType").as_ref().and_then(serde_json::Value::as_str) != Some("complete") {
        return Err(Error::Invalid);
    }
    if object.remove("isError").is_some_and(|v| v.as_bool() != Some(output.tool_error))
        || object.keys().any(|k| !matches!(k.as_str(), "content" | "structuredContent"))
        || !object.get("content").is_some_and(serde_json::Value::is_array) {
        return Err(Error::Invalid);
    }
    let bytes = serde_json::to_vec(&object).map_err(|_| Error::Invalid)?;
    if bytes.len() > cap { return Err(Error::Limit); }
    Ok((output.tool_error, bytes))
}

/// Private transport-only mirror of the exact reviewed catalog. The outer
/// Service remains the only F10/F17 authorization gate; no fallback entrypoint.
/// The host transfers one account Book; no credential leaves the adapter.
pub struct RemoteSession<A: Authority> {
    session: Session,
    target: Target,
    binding: oauth::Binding,
    manager: ConnectorManager,
    book: Option<Book>,
    #[cfg(feature="mcp-broker-custody")]
    stage: Option<oauth::broker_record::Stage>,
    discovery: Discovery,
    policy: Policy,
    remote: RemotePolicy,
    authority: A,
    runtime: Option<tokio::runtime::Runtime>,
    keys: BTreeMap<String, ToolKey>,
    used: BTreeSet<[u8;32]>,
    expires: u64,
    last: u64,
    closed: bool,
}
impl<A: Authority> RemoteSession<A> {
    #[allow(clippy::too_many_arguments)]
    pub fn new(catalog: &ReviewedCatalog, target: Target, binding: oauth::Binding,
        book: Book, discovery: Discovery, policy: Policy, remote: RemotePolicy,
        authority: A) -> Result<Self, Error> {
        Self::build(catalog,target,binding,Some(book),
            #[cfg(feature="mcp-broker-custody")] None,discovery,policy,remote,authority)
    }
    /// F18 mode: discovery is already reviewed, but no access token is
    /// resident until a particular durable grant stages its credential.
    #[cfg(feature="mcp-broker-custody")]
    #[allow(clippy::too_many_arguments)]
    pub fn new_brokered(catalog:&ReviewedCatalog,target:Target,binding:oauth::Binding,
        stage:oauth::broker_record::Stage,discovery:Discovery,policy:Policy,remote:RemotePolicy,
        authority:A)->Result<Self,Error>{
        Self::build(catalog,target,binding,None,Some(stage),discovery,policy,remote,authority)
    }
    #[allow(clippy::too_many_arguments)]
    fn build(catalog:&ReviewedCatalog,target:Target,binding:oauth::Binding,mut book:Option<Book>,
        #[cfg(feature="mcp-broker-custody")] stage:Option<oauth::broker_record::Stage>,
        discovery:Discovery,policy:Policy,remote:RemotePolicy,mut authority:A)->Result<Self,Error>{
        if tokio::runtime::Handle::try_current().is_ok() { return Err(Error::Invalid); }
        let session = catalog.session().clone();
        if catalog.transport_kind() != Transport::RemoteHttp
            || target.manifest.transport != Transport::RemoteHttp
            || target.binding != session.binding
            || target.scope != binding.scope || binding.connector != session.binding.key.connector
            || binding.account != session.binding.key.account || binding.manifest != session.binding.manifest_sha256
            || binding.policy_revision != session.binding.policy_revision || binding.account_epoch != target.account_epoch
            || session.protocol_revision != discovery.version()
            || matches!(&discovery, Discovery::Stateless(s) if !s.is_stateless())
            || catalog.descriptors().iter().any(|d| d.action != Action::Read) {
            return Err(Error::Stale);
        }
        let now = authority.current().ok_or(Error::Stale)?;
        let digest = discovery.snapshot().digest();
        if !authority.admits(&session, &target, digest) { return Err(Error::Stale); }
        let after = authority.current().filter(|n| *n >= now).ok_or(Error::Stale)?;
        let mut manager = ConnectorManager::new(target.scope.clone(), session.incarnation)
            .map_err(|_| Error::Invalid)?;
        manager.install_reviewed(target.manifest.clone()).map_err(|_| Error::Stale)?;
        let credential_expiry=if let Some(book)=book.as_mut(){
            if !book.single_account(&binding){return Err(Error::Invalid);}
            book.token(&manager,&binding,&target.endpoint,target.authorization,after)
                .map_err(|_|Error::Stale)?.expires()
        }else{
            #[cfg(feature="mcp-broker-custody")]
            {
                let r=stage.as_ref().ok_or(Error::Invalid)?.record();
                if r.binding()!=&binding||r.resource()!=target.endpoint||r.authorization()!=target.authorization{
                    return Err(Error::Stale);
                }
                r.expires_ms()
            }
            #[cfg(not(feature="mcp-broker-custody"))]
            {return Err(Error::Invalid);}
        };
        let expires = discovery.snapshot().expires_ms().min(credential_expiry);
        if after >= expires { return Err(Error::Stale); }
        let reviewed: Vec<_> = catalog.descriptors().iter().map(|d| mcp_discovery::ReviewedTool {
            name:d.key.name.clone(),schema_hash:d.schema_sha256,action:Action::Read,
        }).collect();
        discovery.snapshot().publish_until(&mut manager, &target, &reviewed, digest, after,
            credential_expiry, true).map_err(|_| Error::Stale)?;
        let mut keys = BTreeMap::new();
        for d in catalog.descriptors() {
            let bytes = discovery.snapshot().schema(&target, &d.key.name, d.schema_sha256, after, true)
                .map_err(|_| Error::Stale)?;
            if catalog.input_schema(&d.key).map(str::as_bytes) != Some(bytes) { return Err(Error::Stale); }
            manager.select(&session.binding,&d.key,ToolExposureMode::OnDemand,after)
                .map_err(|_| Error::Stale)?;
            let e = manager.exposure(&session.binding,&d.key,after).map_err(|_| Error::Stale)?;
            if e.descriptor() != d { return Err(Error::Stale); }
            keys.insert(d.key.name.clone(), d.key.clone());
        }
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Error::Invalid)?;
        Ok(Self { session, target, binding, manager, book,
            #[cfg(feature="mcp-broker-custody")] stage, discovery, policy, remote,
            authority, runtime:Some(runtime), keys, used:BTreeSet::new(), expires, last:after, closed:false })
    }
    pub fn expires_ms(&self) -> u64 { self.expires }
    fn stop(&mut self, fingerprint: [u8;32]) {
        if self.closed { return; }
        self.closed = true;
        // Dropping the owned Book retires local token material, not proof
        // of remote OAuth revocation or that the server stopped.
        drop(self.book.take());
        #[cfg(feature="mcp-broker-custody")]
        if let Some(stage)=&self.stage{stage.clear();}
        let _ = self.manager.revoke_all();
        self.authority.retired(&self.session, fingerprint);
    }
    fn invoke_read(&mut self, call: &mut Call<'_>) -> Result<Reply, Error> {
        if self.closed || tokio::runtime::Handle::try_current().is_ok()
            || call.session != &self.session || call.request_id == [0;32]
            || self.used.len() >= super::MAX_CALLS || self.used.contains(&call.request_id)
            || !call.checkpoint() { return Err(Error::Stale); }
        let now = self.authority.current().filter(|n| *n >= self.last).ok_or(Error::Stale)?;
        let deadline = self.expires.min(call.deadline_ms);
        if deadline.checked_sub(now).is_none_or(|d| d == 0 || d > 60_000) { return Err(Error::Stale); }
        let key = self.keys.get(call.name).ok_or(Error::Invalid)?;
        let exposure = self.manager.exposure(&self.session.binding,key,now).map_err(|_|Error::Stale)?;
        let plan = mcp_call::Plan::prepare_json(&mut self.manager,&self.target,self.discovery.profile(),
            exposure,call.arguments,now,deadline,|descriptor,_,_| &descriptor.key == key)
            .map_err(|_|Error::Stale)?;
        let fingerprint = call.request_id;
        self.used.insert(fingerprint);
        let cap = call.max_output_bytes;
        #[cfg(feature="mcp-broker-custody")]
        let mut staged=match &self.stage{
            Some(s)=>Some(s.take(fingerprint,now,deadline).map_err(|_|Error::Stale)?),
            None=>None,
        };
        #[cfg(feature="mcp-broker-custody")]
        let book=if let Some(s)=staged.as_mut(){&mut s.0}else{self.book.as_mut().ok_or(Error::Closed)?};
        #[cfg(not(feature="mcp-broker-custody"))]
        let book=self.book.as_mut().ok_or(Error::Closed)?;
        let fence = RefCell::new(Fence {authority:&mut self.authority,call,last:now,deadline,blocked:false});
        let manager = &mut self.manager;
        let binding = &self.binding;
        let target = &self.target;
        let remote = &self.remote;
        let policy = &self.policy;
        let output = {
            let mut host = FencedHost(&fence);
            self.runtime.as_ref().ok_or(Error::Closed)?.block_on(async {
                tokio::time::timeout(Duration::from_millis(deadline-now),
                    connector_session::invoke_read(manager,book,binding,target,plan,
                        remote,policy,&mut host,||wait_stop(&fence))).await
            }).map_err(|_|Error::Stale)?.map_err(|_|Error::Stale)?
        };
        let (is_error, output) = normalized(output,self.session.protocol_revision==mcp_discovery::VERSION,cap)?;
        let mut f = fence.into_inner();
        f.current().ok_or(Error::Stale)?;
        let evidence = f.authority.terminal_evidence(&self.session,fingerprint,is_error,deadline)
            .ok_or(Error::Stale)?;
        self.last = f.current().ok_or(Error::Stale)?;
        Ok(Reply{incarnation:self.session.incarnation,request_id:fingerprint,
            kind:ReplyKind::Result{is_error,output},evidence,effects_resolved:true})
    }
}
impl<A: Authority> SdkSession for RemoteSession<A> {
    fn live(&self) -> Result<Session, Error> {
        if self.closed { Err(Error::Closed) } else { Ok(self.session.clone()) }
    }
    fn call_once(&mut self, mut call: Call<'_>) -> Result<Reply, Error> {
        let id = call.request_id;
        let result = self.invoke_read(&mut call);
        if result.is_err() { self.stop(id); }
        result
    }
    fn quarantine(&mut self, id: [u8;32]) { self.stop(id); }
}
impl<A: Authority> Drop for RemoteSession<A> {
    fn drop(&mut self) {
        self.stop([0;32]);
        // A host may abandon its mount from an async task even though
        // calls themselves run on the principal's blocking thread.
        if let Some(runtime)=self.runtime.take(){
            if tokio::runtime::Handle::try_current().is_ok(){runtime.shutdown_background();}
            else{drop(runtime);}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn rejects_followups_and_inconsistent_error() {
        let make = |value| mcp_call::Output { value, tool_error:false };
        assert!(normalized(make(json!({"resultType":"complete","content":[]})),true,128).is_ok());
        assert!(normalized(make(json!({"content":[]})),true,128).is_err());
        assert!(normalized(make(json!({"content":[],"task":{}})),false,128).is_err());
        assert!(normalized(make(json!({"content":[],"isError":true})),false,128).is_err());
        assert!(normalized(make(json!({"content":[]})),false,1).is_err());
    }
}
