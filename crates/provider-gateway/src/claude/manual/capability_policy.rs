//! Honest, bounded presentation for the manual Claude surface under A2.
//! No provider discovery, native event decoder, command injection or SDK call.
use super::Verified;
use ai_domain::{EvidenceId,Support};
use crate::{AccountKey,Scope};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Feature { InteractiveCli,Model,Effort,Mcp,Hooks,Plugins,Skills,Subagents,
    NativePermissions,Context,Compact,Usage,SubscriptionLimits,Resume,StructuredEvents,Cancel }
impl Feature {
    pub const ALL:[Self;16]=[Self::InteractiveCli,Self::Model,Self::Effort,Self::Mcp,Self::Hooks,
        Self::Plugins,Self::Skills,Self::Subagents,Self::NativePermissions,Self::Context,
        Self::Compact,Self::Usage,Self::SubscriptionLimits,Self::Resume,Self::StructuredEvents,Self::Cancel];
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Availability { Unknown,NativeHumanOnly,ProviderUnsupported,BlockedByPolicy }
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Route { OfficialInteractiveCli,AgentSdk,HeadlessCli,BillableApi }
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct NativeObservation {
    pub account:AccountKey,pub scope:Scope,pub release:String,pub feature:Feature,
    pub support:Support,pub evidence:EvidenceId,pub observed_at_ms:u64,pub valid_until_ms:u64,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Row {
    pub feature:Feature,pub availability:Availability,
    pub rustollama_automation:bool,pub measured_telemetry:bool,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error { Scope,Evidence,Duplicate,Expired,Limit,Sequence,Blocked }
/// Host-authenticated observations scoped to a specific release and account.
/// Evidence refers to native UI observation, not a credential or provider ID.
pub struct Catalog { verified:Verified,observations:Vec<NativeObservation>,last_now:u64 }
impl Catalog {
    pub fn new(verified:Verified,now:u64)->Result<Self,Error>{
        verified.check(now).map_err(|_|Error::Expired)?;
        if verified.account.key.provider.as_str()!="claude"{return Err(Error::Scope);}
        Ok(Self{verified,observations:Vec::new(),last_now:now})
    }
    fn check(&self,o:&NativeObservation,now:u64)->Result<(),Error>{
        if now<self.last_now{return Err(Error::Sequence);}
        if self.verified.check(now).is_err()||o.observed_at_ms>now||now>=o.valid_until_ms||
            o.observed_at_ms<self.verified.observed_at_ms||
            o.valid_until_ms>self.verified.valid_until_ms{return Err(Error::Expired);}
        if o.account!=self.verified.account.key||o.scope!=self.verified.account.scope||
            o.release!=self.verified.target.release(){return Err(Error::Scope);}
        if [&self.verified.official_binary,&self.verified.permitted_interactive_use,
            &self.verified.subscription_no_extra_charge,&self.verified.effective_config_review,
            &self.verified.workspace_review].contains(&&o.evidence)||
            self.observations.iter().any(|p|p.evidence==o.evidence){return Err(Error::Evidence);}
        Ok(())
    }
    pub fn record(&mut self,o:NativeObservation,now:u64)->Result<(),Error>{
        self.check(&o,now)?;
        if let Some(pos)=self.observations.iter().position(|p|p.feature==o.feature){
            if o.observed_at_ms<=self.observations[pos].observed_at_ms{return Err(Error::Duplicate);}
            self.observations[pos]=o;
        }else{
            if self.observations.len()>=Feature::ALL.len(){return Err(Error::Limit);}
            self.observations.push(o);
        }
        self.last_now=now;Ok(())
    }
    /// Drop all support observations on configuration, entitlement or identity
    /// drift. Never reuse support from a different account or CLI version.
    pub fn invalidate(&mut self,current:&Verified,now:u64)->Result<(),Error>{
        if now<self.last_now{
            self.observations.clear();return Err(Error::Sequence);
        }
        self.last_now=now;
        if current!=&self.verified||current.check(now).is_err(){
            self.observations.clear();return Err(Error::Scope);
        }Ok(())
    }
    pub fn row(&self,route:Route,feature:Feature,now:u64)->Row{
        let availability=if route!=Route::OfficialInteractiveCli||
            feature==Feature::StructuredEvents {Availability::BlockedByPolicy}
        else if now<self.last_now||self.verified.check(now).is_err(){Availability::Unknown}
        else{match self.observations.iter().find(|o|o.feature==feature&&o.observed_at_ms<=now&&now<o.valid_until_ms){
            Some(o) if o.support==Support::Supported=>Availability::NativeHumanOnly,
            Some(o) if o.support==Support::Unsupported=>Availability::ProviderUnsupported,
            _=>Availability::Unknown,
        }};
        Row{feature,availability,rustollama_automation:false,measured_telemetry:false}
    }
    pub fn rows(&self,route:Route,now:u64)->Vec<Row>{
        Feature::ALL.iter().map(|f|self.row(route,*f,now)).collect()
    }
    /// This does not start anything; use only for presenting the official
    /// native action. Actual process, human consent and budget gates remain.
    pub fn native_action(&self,route:Route,feature:Feature,now:u64)->Result<(),Error>{
        if self.row(route,feature,now).availability!=Availability::NativeHumanOnly{return Err(Error::Blocked);}
        Ok(())
    }
}
