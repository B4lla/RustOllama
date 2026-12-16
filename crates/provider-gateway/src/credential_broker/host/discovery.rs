//! Dedicated F18 rediscovery consumer sharing the typed MCP hold, stop
//! registry and settlement. No generic secret getter, raw transport, retry
//! or automatic classification of remote effects as clean.
use super::*;
use super::super::{mcp_adapter::{discovery::Operation as DiscoveryOperation,oauth::Observations},ResultMetadata};
use ai_tool_broker::{Policy,connector_session::{Host,Error as ProtocolError,brokered_discovery::{DiscoveryStage,Discovered,Receipt}},
    connectors::ConnectorManager,mcp_discovery::Snapshot,web_policy::RemotePolicy};
use std::future::Future;
/// Host supplies genuinely fresh authenticated execution observations,
/// not a boolean from the discovery response.
struct FencedHost<'a,H>{host:&'a mut H,access:&'a Access,last:u64,deadline:u64}
impl<H:Host+Observations+Clock> Host for FencedHost<'_,H>{
    fn current(&mut self)->Option<u64>{
        let observed=self.host.current()?;
        let now=self.host.now_ms().ok()?;
        if observed>now||now-observed>1000||now<self.last||now>=self.deadline{return None;}
        let live=self.host.live(self.access,now).ok()?;
        let at=self.host.now_ms().ok()?;
        if at<now||at>=self.deadline||super::super::check(self.access,&live,at).is_err(){return None;}
        self.last=at;Some(at)
    }
    fn approve(&mut self,r:&ai_tool_broker::Request,description:&str,deadline:u64)
        ->std::result::Result<ai_tool_broker::Approval,ProtocolError>{
        self.current().ok_or(ProtocolError::Expired)?;
        let deadline=deadline.min(self.deadline);
        let a=self.host.approve(r,description,deadline)?;
        self.current().ok_or(ProtocolError::Expired)?;
        if a.expires_ms()>deadline{return Err(ProtocolError::Denied);}Ok(a)
    }
    fn open_authorization(&mut self,_:&str)->std::result::Result<(),ProtocolError>{Err(ProtocolError::Denied)}
}
pub struct DiscoveryFlight{op:DiscoveryOperation,dispatch:Dispatch,arm:McpArm,discovered:Discovered}
impl DiscoveryFlight{
    pub fn operation(&self)->&DiscoveryOperation{&self.op}
    pub fn receipt(&self)->&Receipt{self.discovered.receipt()}
    pub fn snapshot(&self)->&Snapshot{self.discovered.snapshot()}
    pub fn grant(&self)->Grant{self.dispatch.grant()}
    pub fn request_stop(&self){self.arm.stop.request();}
    pub fn deadline_ms(&self)->u64{self.arm.deadline_ms()}
    pub fn current(&self,now:u64)->bool{
        self.arm.started&&self.arm.staged&&self.arm.operation==self.op.digest()
            &&self.op.matches_dispatch(&self.dispatch,now)
            &&now<self.deadline_ms()&&!self.arm.control.stop_requested()
    }
}
/// Independent physical observation by the trusted local supervisor. The
/// receipt is compared with the actual retained result, not a wire payload.
pub struct DiscoveryTerminal{
    pub grant:Grant,pub operation:Hash,pub receipt:Receipt,pub evidence:EvidenceId,
    pub effects_resolved:bool,pub zero_additional_cost:bool,pub redaction_verified:bool,
}
pub struct DiscoverySettlement{
    op:DiscoveryOperation,grant:Grant,handle:Hash,stop:StopOnDrop,observer:supervised::StopObservation,
    deadline:u64,discovered:Discovered,
}
impl DiscoverySettlement{
    pub fn operation(&self)->&DiscoveryOperation{&self.op}
    pub fn receipt(&self)->&Receipt{self.discovered.receipt()}
    pub fn snapshot(&self)->&Snapshot{self.discovered.snapshot()}
    pub fn request_stop(&self){self.stop.request();}
    pub fn deadline_ms(&self)->u64{self.deadline}
    pub fn current(&self,now:u64)->bool{now<self.deadline&&!self.observer.stopped()}
}
impl<B:OsStore> Service<B>{
    /// Caller already owns the exact reviewed F01 account/head and redeemed
    /// Discovery grant. Keep original stop and vault-use hold until the
    /// canonical publication is physically verified. No call Stage accepted.
    pub async fn discover_mcp<H,C,F>(&mut self,d:Dispatch,op:DiscoveryOperation,stage:DiscoveryStage,
        manager:&mut ConnectorManager,remote:&RemotePolicy,policy:&Policy,host:&mut H,cancel:F)
        ->Result<DiscoveryFlight,Error>
    where H:Host+Observations+Clock,C:Future<Output=()>,F:FnMut()->C{
        let at=host.now_ms()?;
        if stage.plan()!=op.plan()||!op.matches_record(stage.record(),at)
            ||!op.matches_dispatch(&d,at){return Err(Error::Recovery);}
        let grant=d.grant();
        let result=async{
            let Operation::Connector(c)=op.operation() else{return Err(Error::Recovery);};
            let live=host.live(d.access(),at)?;
            let now=host.now_ms()?;
            if now<at{return Err(Error::Clock);}
            let mut arm=self.arm_typed_mcp(now,&d,&live,&c).await?;
            self.verify().await?;
            self.check_registered_stop(now,&grant)?;
            let before=host.now_ms()?;
            let live=host.live(d.access(),before)?;
            let current=host.now_ms()?;
            if current<before||current<now{return Err(Error::Clock);}
            self.broker.stage_typed_mcp(&mut self.vault,current,&d,&live,&c,&arm.ticket,&arm.control,
                |secret,stop|{
                    if stop.stopped(){return Err(());}
                    let t=SystemClock.now_ms().map_err(|_|())?;
                    if t<current||!op.matches_record(stage.record(),t){return Err(());}
                    stage.stage(secret,t,stop.deadline_ms()).map_err(|_|())?;
                    if stop.stopped(){Err(())}else{Ok(())}
                }).await?;
            arm.staged=true;
            let deadline=arm.deadline_ms();
            let observer=arm.control.stop_observation();
            if observer.stopped(){return Err(Error::Recovery);}
            arm.started=true;
            let mut fenced=FencedHost{host,access:d.access(),last:current,deadline};
            let found=arm.control.observe(stage.run(manager,remote,policy,deadline,&mut fenced,
                ||observer.stopped(),cancel)).await.map_err(|_|Error::Recovery)?
                .map_err(|_|Error::Recovery)?;
            if fenced.current().is_none()||observer.stopped()||found.receipt().plan()!=op.plan().digest(){
                return Err(Error::Recovery);
            }
            Ok(DiscoveryFlight{op,dispatch:d,arm,discovered:found})
        }.await;
        if result.is_err(){
            if let Ok(now)=host.now_ms(){let _=self.interrupt(now,&grant).await;}
            self.broker.signal_stops();
        }
        result
    }
    /// Persist F18 terminal only when the parsed snapshot's exact receipt
    /// and independent effect/cost/redaction observations agree.
    pub async fn finish_discovery(&mut self,flight:DiscoveryFlight,host:&mut (impl Observations+Clock),
        terminal:DiscoveryTerminal)->Result<DiscoverySettlement,Error>{
        let DiscoveryFlight{op,dispatch:d,arm,discovered}=flight;
        let grant=d.grant();
        let before=host.now_ms()?;
        let live=host.live(d.access(),before)?;
        let now=host.now_ms()?;
        self.verify().await?;
        self.check_registered_stop(now,&grant)?;
        let receipt=discovered.receipt();
        if now<before||!arm.started||!arm.staged||arm.operation!=op.digest()
            ||arm.control.stop_requested()||!op.matches_dispatch(&d,now)
            ||!self.vault.current_for_completion(&d.access().credential,&grant,now)
            ||terminal.grant!=grant||terminal.operation!=op.digest()||&terminal.receipt!=receipt
            ||receipt.plan()!=op.plan().digest()||receipt.snapshot()==[0;32]||now>=receipt.expires_ms()
            ||receipt.transport().digest()==[0;32]||receipt.transport().pages()==0
            ||receipt.transport().received_bytes()==0
            ||discovered.snapshot().transport_observation()!=Some(receipt.transport())
            ||!terminal.effects_resolved||!terminal.zero_additional_cost||!terminal.redaction_verified{
            let _=self.broker.interrupt(now,&grant);return Err(Error::Recovery);
        }
        // Audit binds the exact parsed snapshot and checked HTTPS page
        // chain, never raw network bytes or schema content. No token usage asserted.
        let metadata=ResultMetadata{grant,outcome:Outcome::Completed,evidence:terminal.evidence,
            result_sha256:receipt.audit_digest(),result_bytes:32,tokens:None,
            zero_additional_cost:true,redaction_verified:true,effects_resolved:true};
        let Operation::Connector(c)=op.operation() else{return Err(Error::Recovery);};
        let McpArm{stop,ticket,control,..}=arm;
        let handle=ticket.handle;let deadline=ticket.deadline_ms();
        let observer=control.stop_observation();
        self.broker.finish_typed_mcp(now,d,&live,&c,ticket,Ok(metadata)).await?;
        if observer.stopped(){self.fail_closed();return Err(Error::Recovery);}
        Ok(DiscoverySettlement{op,grant,handle,stop,observer,deadline,discovered})
    }
    /// Publication and readback use the same F01 leased Instance.
    /// Callback must verify the exact snapshot and expected catalog CAS,
    /// not accept a generic success bit. Failure retains the F18 hold.
    pub async fn close_discovery_after_f01<F:Future<Output=Result<(),Error>>>(
        &mut self,clock:&impl Clock,mut settled:DiscoverySettlement,
        verify_f01:impl FnOnce(DiscoveryOperation,Receipt)->F)->Result<Snapshot,Error>{
        let op=settled.op.clone();let receipt=settled.discovered.receipt().clone();
        self.close_typed_mcp(clock,&mut settled.stop,settled.grant,settled.handle,settled.deadline,
            &settled.observer,||verify_f01(op,receipt)).await?;
        Ok(settled.discovered.into_snapshot())
    }
}
