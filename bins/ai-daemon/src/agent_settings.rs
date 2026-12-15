//! Scoped budget consumer for the existing F06/F15/F16 control plane.
//! No second scheduler, persisted queue, provider launch or IPC.
//! Hosts must authenticate the session, hold the exclusive daemon/worker
//! fence, and supply actual current authorization and admitted ceilings.
use ai_agent_core::{self as agent,delegation,scheduler,tools::ToolKind};
use ai_domain::RunId;
use ai_persistence::{Instance,PreferenceScope,remote_tool_preferences::SessionScope,
    portable_settings::{self,execution::{self,RunBudget}}};
use ai_tool_broker::Scope;
use std::collections::BTreeSet;

#[derive(Debug)]
pub enum Error{
    Denied,Stale,SchemaUnavailable,Settings(portable_settings::Error),
    Budget(execution::Error),Scheduler(scheduler::Error),Harness(agent::Error),Delegation(delegation::Error),
}
type Result<T>=std::result::Result<T,Error>;
/// Supplied only by a trusted resident owner: None means fence lost.
/// Time is UTC for F16; do not use model-provided timestamps. The host
/// must separately enforce real monotonic execution deadlines.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Presentation{Attached,Detached{resident_authorized:bool}}
pub trait Host{
    fn current(&mut self,uid:u32,scope:&Scope,session:&SessionScope)->Option<u64>;
    /// Observe the real authenticated UI connection and independently
    /// authorized resident owner. Missing evidence is never "attached".
    fn presentation(&mut self,uid:u32,scope:&Scope,session:&SessionScope)->Option<Presentation>;
}
pub struct Context<'a>{
    db:&'a Instance,uid:u32,scope:&'a Scope,session:&'a SessionScope,
    base:RunBudget,ceiling:RunBudget,last:u64,blocked:bool,
}
impl<'a> Context<'a>{
    pub async fn new(db:&'a Instance,uid:u32,scope:&'a Scope,session:&'a SessionScope,
        base:RunBudget,ceiling:RunBudget,host:&mut impl Host)->Result<Self>{
        if scope.workspace!=session.workspace||scope.project!=session.project
            ||scope.conversation.as_ref()!=Some(&session.conversation){return Err(Error::Denied);}
        let mut context=Self{db,uid,scope,session,base,ceiling,last:0,blocked:false};
        context.resolve(host).await?;
        Ok(context)
    }
    fn sample(&mut self,host:&mut impl Host)->Result<u64>{
        if self.blocked{return Err(Error::Stale);}
        match host.current(self.uid,self.scope,self.session).filter(|n|*n>0&&*n>=self.last){
            Some(now)=>{self.last=now;Ok(now)}
            None=>{self.blocked=true;Err(Error::Stale)}
        }
    }
    async fn resolve(&mut self,host:&mut impl Host)->Result<(RunBudget,u64,scheduler::DispatchMode)>{
        self.sample(host)?;
        self.db.verify_marketplace_session(self.uid,self.scope.owner.as_str(),self.session)
            .await.map_err(|_|Error::Denied)?;
        let effective=self.db.effective_settings(self.uid,&PreferenceScope::Session(self.session.session.clone()))
            .await.map_err(Error::Settings)?;
        if !effective.advanced_schema{return Err(Error::SchemaUnavailable);}
        let budget=execution::resolve_run_budget(&effective.profile,self.base,self.ceiling).map_err(Error::Budget)?;
        self.db.verify_marketplace_session(self.uid,self.scope.owner.as_str(),self.session)
            .await.map_err(|_|Error::Denied)?;
        let now=self.sample(host)?;
        let presentation=host.presentation(self.uid,self.scope,self.session);
        let mode=dispatch_mode(presentation,effective.profile.continue_jobs_on_close);
        let now=self.sample(host)?.max(now);
        Ok((budget,now,mode))
    }
    /// Reapply before listing or claiming. Shrinking concurrency preserves
    /// claimed/running/unknown leases, never cancels or releases them.
    async fn refresh(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host)->Result<RunBudget>{
        queue.parallel_limit(self.scope).map_err(Error::Scheduler)?;
        let resolved=self.resolve(host).await;
        let result=resolved.and_then(|(budget,now,mode)|{
            queue.advance(now).map_err(Error::Scheduler)?;
            queue.set_parallel_limit(self.scope,usize::from(budget.parallel_jobs),
                usize::from(self.ceiling.parallel_jobs),true).map_err(Error::Scheduler)?;
            queue.set_dispatch_mode(self.scope,mode,true).map_err(Error::Scheduler)?;
            Ok(budget)
        });
        if result.is_err(){
            // The context already owns this exact queue. Losing settings,
            // clock or session authority may only narrow its dispatch.
            queue.set_dispatch_mode(self.scope,scheduler::DispatchMode::Draining,true).map_err(Error::Scheduler)?;
        }
        result
    }
    /// Resident owner calls on actual UI attach/detach and settings change.
    /// Inspect exact stop requests even when resolution fails; failure must
    /// not be interpreted as physical worker release.
    pub async fn refresh_lifecycle(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host)->Result<scheduler::Lifecycle>{
        self.refresh(queue,host).await?;
        queue.lifecycle(self.scope).map_err(Error::Scheduler)
    }
    /// A single event-driven supervisor observation uses the same resolved
    /// settings for candidates, cancellation leases and the next UTC wake.
    /// Hosts must also wake on UI attach/detach, settings and release events.
    pub async fn tick(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host)->Result<DispatchTick>{
        let budget=self.refresh(queue,host).await?;
        Ok(DispatchTick{
            ready:self.ready_within(queue,budget)?,
            lifecycle:queue.lifecycle(self.scope).map_err(Error::Scheduler)?,
            next_wakeup_ms:queue.next_wakeup(self.scope).map_err(Error::Scheduler)?,
        })
    }
    pub async fn ready(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host)->Result<Vec<(String,u64)>>{
        let budget=self.refresh(queue,host).await?;
        self.ready_within(queue,budget)
    }
    fn ready_within(&self,queue:&scheduler::Scheduler,budget:RunBudget)->Result<Vec<(String,u64)>>{
        let mut result=Vec::new();
        for (job,due) in queue.ready(self.scope).map_err(Error::Scheduler)?{
            let admitted=queue.admitted_job(self.scope,&job).map_err(Error::Scheduler)?;
            if job_within(admitted,budget){result.push((job,due));}
        }
        Ok(result)
    }
    pub async fn claim(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host,
        job:&str,due:u64,worker:&str,lease_ms:u64,auth:&scheduler::Authorization)->Result<scheduler::Lease>{
        let budget=self.refresh(queue,host).await?;
        self.check_job(queue,job,budget)?;
        queue.claim(self.scope,job,due,worker,lease_ms,auth).map_err(Error::Scheduler)
    }
    /// Re-resolve before dispatch. A previously claimed lease that is now
    /// over budget is NOT released or retried; caller must prove no effect
    /// before using existing reject_before_dispatch/reconciliation.
    pub async fn start(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host,
        lease:&scheduler::Lease,auth:&scheduler::Authorization)->Result<()>{
        let budget=self.refresh(queue,host).await?;
        self.check_job(queue,&lease.job,budget)?;
        queue.start(self.scope,lease,auth).map_err(Error::Scheduler)
    }
    pub async fn renew(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host,
        lease:&scheduler::Lease,lease_ms:u64,auth:&scheduler::Authorization)->Result<()>{
        let budget=self.refresh(queue,host).await?;
        self.check_job(queue,&lease.job,budget)?;
        queue.renew(self.scope,lease,lease_ms,auth).map_err(Error::Scheduler)
    }
    fn check_job(&self,queue:&scheduler::Scheduler,job:&str,budget:RunBudget)->Result<()>{
        if !job_within(queue.admitted_job(self.scope,job).map_err(Error::Scheduler)?,budget){
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Prepare a single parent and optionally its bounded delegation pool.
    /// Child tokens are carved out of the parent budget, not duplicated.
    /// Host must make child placement and all tool permission decisions.
    pub async fn prepare_run(&mut self,host:&mut impl Host,run:RunId,revision:agent::Revision,
        enabled:BTreeSet<ToolKind>,test_profiles:BTreeSet<String>,require_tests:bool,
        children:Option<Children>)->Result<RunControl>{
        let(budget,_,mode)=self.resolve(host).await?;
        if mode!=scheduler::DispatchMode::Attached{return Err(Error::Denied);}
        self.build_run(budget,run,revision,enabled,test_profiles,require_tests,children)
    }
    /// Build the exact admitted job's harness, then transition its existing
    /// claim to Running. If configuration/child reservation fails, it remains
    /// Claimed. Never dispatch a provider or replay a Running lease here.
    pub async fn start_run(&mut self,queue:&mut scheduler::Scheduler,host:&mut impl Host,
        lease:&scheduler::Lease,auth:&scheduler::Authorization,run:RunId,revision:agent::Revision,
        enabled:BTreeSet<ToolKind>,test_profiles:BTreeSet<String>,require_tests:bool,
        children:Option<Children>)->Result<RunControl>{
        let budget=self.refresh(queue,host).await?;
        let job=queue.admitted_job(self.scope,&lease.job).map_err(Error::Scheduler)?;
        let budget=scheduled_budget(budget,job,self.last,auth.valid_until_ms)?;
        let control=self.build_run(budget,run,revision,enabled,test_profiles,require_tests,children)?;
        // start checks the exact lease, current target, policy, account
        // authorization and scheduler state again before transition.
        queue.start(self.scope,lease,auth).map_err(Error::Scheduler)?;
        Ok(control)
    }
    fn build_run(&self,budget:RunBudget,run:RunId,revision:agent::Revision,
        enabled:BTreeSet<ToolKind>,test_profiles:BTreeSet<String>,require_tests:bool,
        children:Option<Children>)->Result<RunControl>{
        let parent_tokens=parent_tokens(budget.total_tokens,children.as_ref().map_or(0,|c|c.limits.tokens))?;
        let delegated=match children{
            None=>None,
            Some(c)=>{
                if c.limits.parallel>usize::from(budget.parallel_children)||c.limits.deadline_ms>budget.deadline_ms
                    ||!c.tools.is_subset(&enabled){return Err(Error::Denied);}
                Some(delegation::Delegation::new(self.scope.clone(),run.clone(),c.limits,c.tools,c.access,c.agents)
                    .map_err(Error::Delegation)?)
            },
        };
        let harness=agent::Harness::new(run,self.scope.clone(),revision,agent::Limits{
            model_steps:budget.model_steps,tool_calls:budget.tool_calls,total_tokens:parent_tokens,
            deadline_ms:budget.deadline_ms,repeats:budget.repeats,
        },enabled,test_profiles,require_tests).map_err(Error::Harness)?;
        Ok(RunControl{harness,delegated,budget,parent_tokens})
    }
}
/// Observation only: every actual claim/start still requires fresh
/// authorization and settings. The resident host enforces real timers.
pub struct DispatchTick{
    pub ready:Vec<(String,u64)>,pub lifecycle:scheduler::Lifecycle,pub next_wakeup_ms:Option<u64>,
}
pub struct Children{
    pub limits:delegation::Limits,pub tools:BTreeSet<ToolKind>,
    pub access:delegation::Access,pub agents:Vec<delegation::Agent>,
}
pub struct RunControl{
    pub harness:agent::Harness,pub delegated:Option<delegation::Delegation>,
    pub budget:RunBudget,pub parent_tokens:u64,
}
fn dispatch_mode(presentation:Option<Presentation>,preference:Option<bool>)->scheduler::DispatchMode{
    match presentation{
        Some(Presentation::Attached)=>scheduler::DispatchMode::Attached,
        Some(Presentation::Detached{resident_authorized:true}) if preference==Some(true)=>scheduler::DispatchMode::Detached,
        _=>scheduler::DispatchMode::Draining,
    }
}
fn parent_tokens(total:u64,children:u64)->Result<u64>{
    total.checked_sub(children).filter(|n|*n>0).ok_or(Error::Denied)
}
fn job_within(job:&scheduler::Job,budget:RunBudget)->bool{
    job.max_tokens<=budget.total_tokens&&job.max_runtime_ms<=budget.deadline_ms
}
fn scheduled_budget(mut budget:RunBudget,job:&scheduler::Job,now:u64,auth_until:u64)->Result<RunBudget>{
    if !job_within(job,budget){return Err(Error::Denied);}
    let remaining=job.expires_ms.min(auth_until).checked_sub(now).filter(|n|*n>0).ok_or(Error::Denied)?;
    budget.total_tokens=job.max_tokens;
    budget.deadline_ms=job.max_runtime_ms.min(remaining);
    if budget.total_tokens==0||budget.deadline_ms==0{return Err(Error::Denied);}
    Ok(budget)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn background_dispatch_requires_both_explicit_setting_and_resident_authority(){
        use scheduler::DispatchMode::*;
        assert_eq!(dispatch_mode(Some(Presentation::Attached),None),Attached);
        assert_eq!(dispatch_mode(Some(Presentation::Detached{resident_authorized:true}),Some(true)),Detached);
        assert_eq!(dispatch_mode(Some(Presentation::Detached{resident_authorized:true}),None),Draining);
        assert_eq!(dispatch_mode(Some(Presentation::Detached{resident_authorized:true}),Some(false)),Draining);
        assert_eq!(dispatch_mode(Some(Presentation::Detached{resident_authorized:false}),Some(true)),Draining);
        assert_eq!(dispatch_mode(None,Some(true)),Draining);
    }
    #[test]
    fn scheduled_run_keeps_job_budget_and_authorization_deadline(){
        let budget=RunBudget{model_steps:4,tool_calls:4,total_tokens:1000,deadline_ms:500,
            repeats:2,parallel_children:2,parallel_jobs:4};
        let job=scheduler::Job{id:"job".into(),revision:[1;32],policy:[2;32],prompt:[3;32],
            target:scheduler::Target::Local{model:"model".into()},context:scheduler::Context::Live,
            timezone:"UTC".into(),recurring:false,occurrences:vec![scheduler::Occurrence{due_ms:10,latest_start_ms:20}],
            missed:scheduler::Missed::Skip,expires_ms:200,max_tokens:200,max_runtime_ms:100,cost:None,
            max_attempts:1,retry_delay_ms:1,notify_local:false};
        let resolved=scheduled_budget(budget,&job,10,50).ok();
        assert_eq!(resolved.map(|b|(b.total_tokens,b.deadline_ms)),Some((200,40)));
        assert!(scheduled_budget(budget,&job,50,50).is_err());
        let mut smaller=budget;smaller.total_tokens=199;
        assert!(scheduled_budget(smaller,&job,10,50).is_err());
    }
    #[test]
    fn child_allocations_never_duplicate_parent_budget(){
        assert_eq!(parent_tokens(100,0).ok(),Some(100));
        assert_eq!(parent_tokens(100,40).ok(),Some(60));
        assert!(parent_tokens(100,100).is_err());
        assert!(parent_tokens(100,101).is_err());
    }
}
