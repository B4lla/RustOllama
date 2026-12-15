//! Concrete principal-local F18 consumer of the F10 brokered OAuth record.
//! Use only with a reviewed RemoteSession::new_brokered and the same Stage
//! and Route Slot. No raw bearer, generic network or model-facing API.
use super::{McpOperation,Custody,TerminalEvidence,route::{Flight,Slot as RouteSlot}};
use crate::{credential_vault::{OsStore,Secret,Slot,Purpose},
    credential_broker::{Access,Grant,Live,host::{Service,Clock,Error,McpRegistration,McpSettlement},
        supervised::StopObservation}};
use ai_domain::EvidenceId;
use ai_tool_broker::connector_oauth::{self,Token,broker_record::{Record,Stage}};

/// Host explicitly creates this slot using Service::create after approved
/// OAuth exchange. The returned Secret is opaque and consumed by the
/// existing F18 durable vault. No plaintext fallback or second OS store.
pub fn prepare_secret(token:Token,slot:&Slot,now:u64)->Result<(Record,Secret),Error>{
    if slot.purpose!=Purpose::Connector||slot.expires_ms<=now{return Err(Error::Recovery);}
    let (record,secret)=Record::seal(token,slot.locator,slot.generation,now,|bytes|
        Secret::from_bytes(bytes.to_vec()).map_err(|_|connector_oauth::Error::Capacity))
        .map_err(|_|Error::Recovery)?;
    let b=record.binding();
    if b.scope.owner!=slot.account.owner||b.connector!=slot.account.provider.as_str()
        ||b.account!=slot.account.account.as_str()||record.expires_ms()!=slot.expires_ms{
        return Err(Error::Recovery);
    }
    Ok((record,secret))
}
fn matches(op:&McpOperation,r:&Record)->bool{
    let b=r.binding();let p=&op.reservation.live;
    b.scope==p.scope&&b.connector==p.binding.key.connector&&b.account==p.binding.key.account
        &&b.manifest==p.binding.manifest_sha256&&b.policy_revision==p.binding.policy_revision
        &&b.account_epoch==p.account_epoch&&r.locator()==op.credential.id
        &&r.generation()==op.credential.generation
}
struct Consumer<'a,C>{stage:&'a Stage,clock:&'a C}
impl<C:Clock> Custody for Consumer<'_,C>{
    fn stage(&mut self,op:&McpOperation,secret:&[u8],stop:StopObservation)->Result<(),()>{
        let result=(||{
            let now=self.clock.now_ms().map_err(|_|())?;
            if stop.stopped()||!matches(op,self.stage.record()){return Err(());}
            self.stage.stage(secret,op.fingerprint(),now,
                stop.deadline_ms().min(op.deadline_ms())).map_err(|_|())?;
            if stop.stopped(){return Err(());}
            Ok(())
        })();
        if result.is_err(){self.stage.clear();}
        result
    }
}
/// Host must supply genuinely fresh authenticated observations, not
/// synthesize booleans from request metadata. Evidence/confirmation are
/// separate F18 user approval, after the F01 durable reservation.
pub trait Observations {
    fn live(&mut self,access:&Access,now:u64)->Result<Live,Error>;
}
/// Retains the exact F18 registration while F10 executes. Dropping before
/// terminal acceptance requests stop and clears unused staged bytes.
pub struct Registered {
    operation:McpOperation,
    access:Access,
    registration:McpRegistration,
    stage:Stage,
    route:RouteSlot,
    armed:bool,
}
impl Registered {
    pub fn grant(&self)->Grant{self.registration.grant()}
    pub fn access(&self)->&Access{&self.access}
    pub fn registration(&self)->&McpRegistration{&self.registration}
    pub fn operation(&self)->&McpOperation{&self.operation}
    pub fn stop(&self){self.registration.request_stop();self.stage.clear();self.route.close();}
    pub async fn current<B:OsStore>(&self,service:&mut Service<B>,clock:&impl Clock,
        observations:&mut impl Observations)->Result<(),Error>{
        let result=async {
            let before=clock.now_ms()?;
            let live=observations.live(&self.access,before)?;
            let now=clock.now_ms()?;
            if now<before||self.registration.observer().stopped(){return Err(Error::Recovery);}
            service.current_mcp(now,&self.registration,&self.operation,&live).await
        }.await;
        if result.is_err(){self.stop();}
        result
    }
    /// Exact F10 audit plus trusted physical evidence; never infer cleanup
    /// or zero cost from an MCP success envelope. The host still must
    /// persist F01 and consume the returned linear settlement.
    pub async fn finish<B:OsStore>(mut self,service:&mut Service<B>,clock:&impl Clock,
        observations:&mut impl Observations,terminal:TerminalEvidence)->Result<McpSettlement,Error>{
        let before=clock.now_ms()?;
        let live=observations.live(&self.access,before)?;
        let now=clock.now_ms()?;
        if now<before||self.registration.observer().stopped(){return Err(Error::Recovery);}
        let flight=self.route.take_terminal(self.operation.fingerprint()).map_err(|_|Error::Recovery)?;
        if flight.operation!=self.operation||flight.dispatch.grant()!=self.grant(){
            return Err(Error::Recovery);
        }
        let result=service.finish_mcp(now,flight.dispatch,&live,&flight.operation,flight.arm,terminal).await?;
        self.armed=false;Ok(result)
    }
}
impl Drop for Registered{fn drop(&mut self){self.stage.clear();if self.armed{self.stop();}}}

/// Concrete review -> issue -> redeem -> arm -> vault-use -> install chain.
/// Caller holds the canonical principal service lock and F01 lease, and has
/// already committed the exact F01 reservation. No physical I/O starts here.
/// No retry after any error; a post-redeem failure leaves the hold intact.
#[allow(clippy::too_many_arguments)]
pub async fn register<B:OsStore>(service:&mut Service<B>,clock:&impl Clock,
    observations:&mut impl Observations,op:McpOperation,access:Access,
    stage:Stage,route:RouteSlot,evidence:EvidenceId,nonce:[u8;32],confirmed:bool)
    ->Result<Registered,Error>{
    let admission=async{
        let before=clock.now_ms()?;
        if !confirmed||!matches(&op,stage.record())||!op.valid_access(&access,before){
            return Err(Error::Recovery);
        }
        let live=observations.live(&access,before)?;
        let now=clock.now_ms()?;
        if now<before||now>=op.deadline_ms(){return Err(Error::Recovery);}
        let ttl=op.deadline_ms()-now;
        let review=service.review(now,access.clone(),&live,evidence,ttl).await?;
        let before=clock.now_ms()?;
        let live=observations.live(&access,before)?;
        let now=clock.now_ms()?;
        if now<before||now>=op.deadline_ms(){return Err(Error::Recovery);}
        service.issue(now,review,&live,nonce,confirmed,false).await
    }.await;
    let grant=match admission{
        Ok(grant)=>grant,
        Err(e)=>{stage.clear();route.close();return Err(e);}
    };
    let result=async{
        let before=clock.now_ms()?;
        let live=observations.live(&access,before)?;
        let now=clock.now_ms()?;
        if now<before{return Err(Error::Recovery);}
        let dispatch=service.redeem(now,grant,access.node,&live).await?;
        let before=clock.now_ms()?;
        let live=observations.live(&access,before)?;
        let now=clock.now_ms()?;
        if now<before{return Err(Error::Recovery);}
        let mut arm=service.arm_mcp(now,&dispatch,&live,&op).await?;
        let registration=arm.registration()?;
        let before=clock.now_ms()?;
        let live=observations.live(&access,before)?;
        let now=clock.now_ms()?;
        if now<before{return Err(Error::Recovery);}
        service.stage_mcp(now,&dispatch,&live,&op,&mut arm,&mut Consumer{stage:&stage,clock}).await?;
        let fresh=clock.now_ms()?;
        if fresh<now||registration.observer().stopped(){return Err(Error::Recovery);}
        route.install(Flight{operation:op.clone(),dispatch,arm},fresh).map_err(|_|Error::Recovery)?;
        Ok(registration)
    }.await;
    match result{
        Ok(registration)=>Ok(Registered{operation:op,access,registration,stage,route,armed:true}),
        Err(e)=>{
            stage.clear();route.close();
            if let Ok(now)=clock.now_ms(){let _=service.interrupt(now,&grant).await;}
            Err(e)
        }
    }
}
