//! Read-only native human observations; never a CLI/SDK invocation or
//! provider permission. Unknown is not zero. No raw UI text is retained.
use ai_domain::{EvidenceId,SessionId};
use ai_provider_gateway::claude::manual::{AttemptId,authorization::{AccountObservation,Pin},
    capability_policy::{self as cap,Feature,NativeObservation}};
use serde::Serialize;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Unavailable,Identity,Expired,Invalid,Capability(cap::Error)}
pub struct Request<'a>{
    pub session:&'a SessionId,
    pub pin:&'a Pin,
    pub attempt:Option<&'a AttemptId>,
}
/// Only a trusted local observer implementing official native account/UI
/// review may supply these fields. No raw terminal strings or JSON decoder.
pub trait Observer{
    fn current(&mut self,request:&Request<'_>)->Result<Batch,Error>;
}
#[derive(Clone,Copy,PartialEq,Eq)]
pub enum WindowKind{Session,Weekly,ModelSpecific,Other}
pub struct Window{
    pub kind:WindowKind,
    /// Reported percentage in basis points; may exceed 100%.
    pub used_basis_points:Option<u32>,
    pub reset_unix_ms:Option<u64>,
}
pub struct Context{
    pub attempt:AttemptId,
    pub used_tokens:Option<u64>,
    pub max_tokens:Option<u64>,
}
pub struct Batch{
    pub session:SessionId,
    pub login:AccountObservation,
    pub evidence:EvidenceId,
    pub observed_ms:u64,
    pub expires_ms:u64,
    pub capabilities:Vec<NativeObservation>,
    pub windows:Vec<Window>,
    pub context:Option<Context>,
}
#[derive(Debug,Serialize)]
pub struct CapabilityView{
    pub feature:&'static str,pub availability:&'static str,
    pub automation:bool,pub measured_telemetry:bool,
}
#[derive(Debug,Serialize)]
pub struct WindowView{
    pub kind:&'static str,pub used_basis_points:Option<u32>,pub reset_unix_ms:Option<u64>,
}
#[derive(Debug,Serialize)]
pub struct ContextView{
    pub used_tokens:Option<u64>,pub max_tokens:Option<u64>,
}
#[derive(Debug,Serialize)]
pub struct View{
    pub account:String,pub session:String,pub release:String,
    pub observed_ms:u64,pub expires_ms:u64,
    pub provenance:&'static str,
    pub capabilities:Vec<CapabilityView>,
    pub windows:Vec<WindowView>,pub context:Option<ContextView>,
    pub run_input_tokens:Option<u64>,pub run_output_tokens:Option<u64>,
    pub billed_tokens:Option<u64>,
}
fn feature(f:Feature)->&'static str{
    use Feature::*;
    match f{InteractiveCli=>"interactive_cli",Model=>"model",Effort=>"effort",Mcp=>"mcp",
        Hooks=>"hooks",Plugins=>"plugins",Skills=>"skills",Subagents=>"subagents",
        NativePermissions=>"native_permissions",Context=>"context",Compact=>"compact",
        Usage=>"usage",SubscriptionLimits=>"subscription_limits",Resume=>"resume",
        StructuredEvents=>"structured_events",Cancel=>"cancel"}
}
fn window(w:WindowKind)->&'static str{
    match w{WindowKind::Session=>"session",WindowKind::Weekly=>"weekly",
        WindowKind::ModelSpecific=>"model_specific",WindowKind::Other=>"other"}
}
fn available(a:cap::Availability)->&'static str{
    match a{cap::Availability::Unknown=>"unknown",cap::Availability::NativeHumanOnly=>"native_human_only",
        cap::Availability::ProviderUnsupported=>"unsupported",cap::Availability::BlockedByPolicy=>"blocked"}
}
fn valid_time(observed:u64,expires:u64,now:u64,limit:u64)->bool{
    observed<=now&&now<expires&&expires<=limit&&expires-observed<=120_000
}
pub(crate) fn project(request:&Request<'_>,batch:Batch,now:u64)->Result<View,Error>{
    request.pin.matches(&batch.login,now).map_err(|_|Error::Identity)?;
    if &batch.session!=request.session||!request.pin.distinct_evidence(&batch.evidence){
        return Err(Error::Identity);
    }
    let verified=request.pin.verified();
    if batch.observed_ms<batch.login.observed_at_ms||
        !valid_time(batch.observed_ms,batch.expires_ms,now,request.pin.expires_ms().min(verified.valid_until_ms)){
        return Err(Error::Expired);
    }
    if batch.capabilities.len()>Feature::ALL.len()||batch.windows.len()>8{
        return Err(Error::Invalid);
    }
    let mut caps=cap::Catalog::new(verified.clone(),now).map_err(Error::Capability)?;
    let mut seen=Vec::new();
    for observation in batch.capabilities{
        if seen.contains(&observation.feature)||observation.evidence==batch.evidence
            ||!request.pin.distinct_evidence(&observation.evidence)
            ||observation.observed_at_ms<batch.login.observed_at_ms
            ||observation.valid_until_ms>batch.expires_ms{
            return Err(Error::Invalid);
        }
        seen.push(observation.feature);
        caps.record(observation,now).map_err(Error::Capability)?;
    }
    let capabilities=caps.rows(cap::Route::OfficialInteractiveCli,now).into_iter().map(|r|CapabilityView{
        feature:feature(r.feature),availability:available(r.availability),automation:r.rustollama_automation,
        measured_telemetry:r.measured_telemetry,
    }).collect();
    let mut windows=Vec::new();let mut kinds=Vec::new();
    for w in batch.windows{
        if kinds.contains(&w.kind)||w.used_basis_points.is_some_and(|p|p>1_000_000)
            ||w.reset_unix_ms==Some(0)||(w.used_basis_points.is_none()&&w.reset_unix_ms.is_none()){
            return Err(Error::Invalid);
        }
        kinds.push(w.kind);
        windows.push(WindowView{kind:window(w.kind),used_basis_points:w.used_basis_points,reset_unix_ms:w.reset_unix_ms});
    }
    let context=match batch.context{
        None=>None,
        Some(c)=>{
            if request.attempt!=Some(&c.attempt)||c.max_tokens==Some(0)
                ||c.used_tokens.zip(c.max_tokens).is_some_and(|(used,max)|used>max)
                ||(c.used_tokens.is_none()&&c.max_tokens.is_none()){
                return Err(Error::Invalid);
            }
            Some(ContextView{used_tokens:c.used_tokens,max_tokens:c.max_tokens})
        }
    };
    Ok(View{account:verified.account.key.account.as_str().into(),session:request.session.as_str().into(),
        release:verified.target.release().into(),observed_ms:batch.observed_ms,expires_ms:batch.expires_ms,
        provenance:"reviewed_native_observation",capabilities,windows,context,
        run_input_tokens:None,run_output_tokens:None,billed_tokens:None})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn observations_are_bounded_and_expire(){
        assert!(valid_time(10,20,10,20));
        assert!(!valid_time(10,20,20,20));
        assert!(!valid_time(11,20,10,20));
        assert!(!valid_time(10,21,15,20));
        assert!(!valid_time(0,120_001,10,120_001));
    }
}
