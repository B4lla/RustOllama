//! Access-only tools/list plan for F18. This path cannot invoke tools/call,
//! renew a token or export the private Book. The caller must own the
//! original durable credential-use intent and stop registration.
use super::{Host,Result,Error,clock,discover,matches_target};
use crate::{Action,Policy,Request,connector_oauth::broker_record::{Record,Stage},
    connectors::ConnectorManager,mcp_discovery::{Target,Snapshot,TransportObservation},web_policy::RemotePolicy};
use sha2::{Digest,Sha256};
use std::future::Future;
type Hash=[u8;32];
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Plan{
    target:Target,record:Hash,nonce:Hash,issued:u64,deadline:u64,digest:Hash,
}
impl Plan{
    pub fn new(record:&Record,target:&Target,nonce:Hash,now:u64,deadline:u64)->Result<Self>{
        if nonce==[0;32]||!target.valid()||target.scope.project.is_none()
            ||!matches!(target.binding.key.connector.as_str(),"vercel"|"neon"|"stripe")
            ||!matches_target(record.binding(),target)||record.resource()!=target.endpoint
            ||record.authorization()!=target.authorization||deadline>record.expires_ms()
            ||deadline.checked_sub(now).is_none_or(|d|d==0||d>60_000){
            return Err(Error::Denied);
        }
        record.metadata_bytes(now).map_err(Error::OAuth)?;
        let mut h=Sha256::new();h.update(b"rustollama.f10.brokered.tools-list.v1");
        target.feed(&mut h);h.update(record.fingerprint());h.update(nonce);
        h.update(now.to_be_bytes());h.update(deadline.to_be_bytes());
        Ok(Self{target:target.clone(),record:record.fingerprint(),nonce,issued:now,deadline,digest:h.finalize().into()})
    }
    pub fn target(&self)->&Target{&self.target}
    pub fn digest(&self)->Hash{self.digest}
    pub fn deadline_ms(&self)->u64{self.deadline}
    pub fn request(&self)->Request{
        Request{scope:self.target.scope.clone(),action:Action::Credential,fingerprint:self.digest}
    }
    pub fn matches(&self,record:&Record,now:u64)->bool{
        now>=self.issued&&now<self.deadline&&self.record==record.fingerprint()
            &&record.metadata_bytes(now).is_ok()
    }
}
/// Separate one-use secret staging slot. No public raw token/Book access;
/// a discovery plan cannot consume a tools/call Stage.
pub struct DiscoveryStage{plan:Plan,stage:Stage}
impl DiscoveryStage{
    pub fn new(plan:Plan,record:Record,now:u64)->Result<Self>{
        if !plan.matches(&record,now){return Err(Error::Stale);}
        Ok(Self{plan,stage:Stage::new(record,now).map_err(Error::OAuth)?})
    }
    pub fn plan(&self)->&Plan{&self.plan}
    pub fn record(&self)->&Record{self.stage.record()}
    /// Trusted F18 local custody only, after the durable use-intent.
    pub fn stage(&self,raw:&[u8],now:u64,deadline:u64)->Result<()>{
        if !self.plan.matches(self.stage.record(),now)||deadline>self.plan.deadline{
            self.stage.clear();return Err(Error::Stale);
        }
        self.stage.stage(raw,self.plan.digest,now,deadline).map_err(Error::OAuth)
    }
    pub fn clear(&self){self.stage.clear();}
    /// Consume the stage and run only the existing reviewed paginated
    /// tools/list path. Each page retains its own DNS/POST/operation review.
    /// No snapshot leaves on error or stop. Drop wipes the private Book.
    pub async fn run<H,C,F>(self,manager:&mut ConnectorManager,remote:&RemotePolicy,
        policy:&Policy,deadline:u64,host:&mut H,mut stopped:impl FnMut()->bool,cancel:F)
        ->Result<Discovered>
    where H:Host,C:Future<Output=()>,F:FnMut()->C{
        let at=clock(host,deadline)?;
        if stopped()||deadline>self.plan.deadline||!self.plan.matches(self.stage.record(),at)
            ||manager.scope()!=&self.plan.target.scope{return Err(Error::Denied);}
        let mut book=self.stage.take(self.plan.digest,at,deadline).map_err(Error::OAuth)?;
        let mut fenced=Fence{host,stopped:&mut stopped,last:at,deadline,
            until:std::time::Instant::now()+std::time::Duration::from_millis(deadline-at),closed:false};
        let snapshot=discover(manager,&mut book.0,self.stage.record().binding(),&self.plan.target,
            remote,policy,deadline,&mut fenced,true,cancel).await?;
        let now=clock(&mut fenced,deadline)?;
        if !snapshot.is_stateless()||snapshot.expires_ms()>deadline{return Err(Error::Stale);}
        let count=snapshot.candidates(&self.plan.target,now).map_err(Error::Mcp)?.len();
        let transport=snapshot.transport_observation().ok_or(Error::Denied)?;
        let receipt=Receipt{plan:self.plan.digest,snapshot:snapshot.digest(),count,expires:snapshot.expires_ms(),transport};
        Ok(Discovered{snapshot,receipt})
    }
}
impl Drop for DiscoveryStage{fn drop(&mut self){self.stage.clear();}}
struct Fence<'a,H,S>{host:&'a mut H,stopped:&'a mut S,last:u64,deadline:u64,until:std::time::Instant,closed:bool}
impl<H:Host,S:FnMut()->bool> Host for Fence<'_,H,S>{
    fn current(&mut self)->Option<u64>{
        if self.closed||(self.stopped)()||std::time::Instant::now()>=self.until{self.closed=true;return None;}
        match self.host.current().filter(|n|*n>=self.last&&*n<self.deadline){
            Some(n)=>{self.last=n;Some(n)},None=>{self.closed=true;None}
        }
    }
    fn approve(&mut self,r:&Request,description:&str,deadline:u64)->Result<crate::Approval>{
        self.current().ok_or(Error::Expired)?;
        let deadline=deadline.min(self.deadline);
        let a=self.host.approve(r,description,deadline)?;
        self.current().ok_or(Error::Expired)?;
        if a.expires_ms()>deadline{return Err(Error::Denied);}Ok(a)
    }
    fn open_authorization(&mut self,_:&str)->Result<()>{Err(Error::Denied)}
}
/// Opaque evidence of the actual parsed discovery. Does not attest cost
/// or remote side effects. F18 and F01 must independently settle.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Receipt{plan:Hash,snapshot:Hash,count:usize,expires:u64,transport:TransportObservation}
impl Receipt{
    pub fn plan(&self)->Hash{self.plan}
    pub fn snapshot(&self)->Hash{self.snapshot}
    pub fn count(&self)->usize{self.count}
    pub fn transport(&self)->TransportObservation{self.transport}
    /// Bind F18's durable result to both the parsed catalog and the
    /// checked physical HTTPS page sequence, with no raw response bytes.
    pub fn audit_digest(&self)->Hash{
        let mut h=Sha256::new();h.update(b"rustollama.mcp.discovery.audit.v1");
        h.update(self.plan);h.update(self.snapshot);h.update(self.transport.digest());
        h.update((self.transport.pages() as u64).to_be_bytes());
        h.update(self.transport.received_bytes().to_be_bytes());
        h.update((self.count as u64).to_be_bytes());h.update(self.expires.to_be_bytes());
        h.finalize().into()
    }
    pub fn expires_ms(&self)->u64{self.expires}
}
pub struct Discovered{snapshot:Snapshot,receipt:Receipt}
impl Discovered{
    pub fn receipt(&self)->&Receipt{&self.receipt}
    pub fn snapshot(&self)->&Snapshot{&self.snapshot}
    pub fn into_snapshot(self)->Snapshot{self.snapshot}
}
