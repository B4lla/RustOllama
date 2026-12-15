//! Shared GPUI/Floem foreground consent client. The renderer must supply
//! the active real conversation independently and paint the entire prompt.
//! Never auto-approve, route through chat, reconnect or infer scope.
use ai_ipc::{connector_consent::{self as wire,ReviewScope},control::ControlError,linux::ConnectorConsentClient};
use std::{path::Path,time::{Duration,Instant,SystemTime,UNIX_EPOCH}};
fn wall()->Option<u64>{u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).ok()?.as_millis()).ok()}
pub use ai_ipc::connector_consent::ReviewScope as ActiveScope;
pub struct Prompt{
    challenge:wire::Challenge,received_ms:u64,expires:Instant,
}
impl Prompt{
    pub fn sequence(&self)->u64{self.challenge.sequence}
    pub fn description(&self)->&str{&self.challenge.description}
    pub fn action(&self)->wire::Action{wire::Action::try_from(self.challenge.action).unwrap_or(wire::Action::Unknown)}
    pub fn scope_lines(&self)->[&str;4]{[&self.challenge.owner,&self.challenge.workspace,
        &self.challenge.project,&self.challenge.conversation]}
    pub fn fingerprint(&self)->String{self.challenge.fingerprint.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
    pub fn remaining(&self)->Duration{
        let Some(now)=wall().filter(|n|*n>=self.received_ms)else{return Duration::ZERO;};
        let Ok(wall)=wire::remaining(&self.challenge,now)else{return Duration::ZERO;};
        self.expires.saturating_duration_since(Instant::now()).min(wall)
    }
    pub fn can_respond(&self)->bool{!self.remaining().is_zero()}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Decision{Approve,Deny}
/// Own one native client on an independent I/O worker. Navigation away,
/// dropped views or renderer shutdown must drop/cancel this session.
pub struct ConsentSession{
    scope:ReviewScope,client:Option<ConnectorConsentClient>,
}
impl ConsentSession{
    pub async fn connect(dir:&Path,scope:ReviewScope)->Result<Self,ControlError>{
        let client=ConnectorConsentClient::connect(dir).await?;
        Ok(Self{scope,client:Some(client)})
    }
    pub fn cancel(&mut self){self.client=None;}
    pub fn matches_scope(&self,active:&ReviewScope)->bool{&self.scope==active}
    pub async fn next_prompt(&mut self,active:&ReviewScope)->Result<Prompt,ControlError>{
        if !self.matches_scope(active){self.cancel();return Err(ControlError::Identity);}
        let result=async{
            let challenge=self.client.as_mut().ok_or(ControlError::Unavailable)?
                .next_scoped_review(&self.scope,wall).await?;
            let received_ms=wall().ok_or(ControlError::Timeout)?;
            let remaining=wire::remaining(&challenge,received_ms)?;
            Ok(Prompt{challenge,received_ms,expires:Instant::now()+remaining})
        }.await;
        if result.is_err(){self.cancel();}
        result
    }
    /// Consume the exact painted prompt on an explicit button action.
    /// No approval can survive context change, expiry or socket failure.
    pub async fn respond(&mut self,active:&ReviewScope,prompt:Prompt,decision:Decision)
        ->Result<(),ControlError>{
        if !self.matches_scope(active)||self.scope.check(&prompt.challenge).is_err(){
            self.cancel();return Err(ControlError::Identity);
        }
        if !prompt.can_respond(){self.cancel();return Err(ControlError::Timeout);}
        let result=self.client.as_mut().ok_or(ControlError::Unavailable)?
            .respond(&prompt.challenge,decision==Decision::Approve).await;
        if result.is_err()||decision==Decision::Deny{self.cancel();}
        result
    }
}
