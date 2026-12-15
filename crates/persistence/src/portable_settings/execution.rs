//! Translate resolved settings to the current local runtime contract.
//! No backend selection, process launch, hardware claim or paid API route.
//! All effective limits remain subject to the live host admission.
use super::{Profile,Field};
pub use ai_runtime::{Profile as RuntimeProfile,BackendRequest};
use ai_runtime::ConfigError;
use std::time::Duration;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Invalid,HostLimit,Runtime(ConfigError),UnsupportedSampling,UnsupportedCompaction}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct RunBudget{
    pub model_steps:u32,pub tool_calls:u32,pub total_tokens:u64,pub deadline_ms:u64,pub repeats:u32,
    pub parallel_children:u16,pub parallel_jobs:u16,
}
impl RunBudget{
    fn valid(self)->bool{
        (1..=1024).contains(&self.model_steps)&&(1..=1024).contains(&self.tool_calls)&&(1..=1_000_000_000).contains(&self.total_tokens)
        &&(1..=86_400_000).contains(&self.deadline_ms)&&(1..=32).contains(&self.repeats)
        &&(1..=2).contains(&self.parallel_children)&&(1..=16).contains(&self.parallel_jobs)
    }
    fn within(self,c:Self)->bool{
        self.model_steps<=c.model_steps&&self.tool_calls<=c.tool_calls&&self.total_tokens<=c.total_tokens
        &&self.deadline_ms<=c.deadline_ms&&self.repeats<=c.repeats&&self.parallel_children<=c.parallel_children&&self.parallel_jobs<=c.parallel_jobs
    }
}
#[derive(Debug,Clone,Copy)]
pub struct Ceilings{
    /// Context comes from verified model/runtime admission, not model name.
    pub context:u32,pub max_output:u32,pub threads:u32,pub gpu_layers:u32,
    pub startup_deadline:Duration,pub generation_deadline:Duration,pub budget:RunBudget,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Sampling{
    pub temperature_milli:Option<u16>,pub top_p_milli:Option<u16>,pub top_k:Option<u32>,pub seed:Option<u32>,
}
impl Sampling{
    pub fn requested(self)->bool{self.temperature_milli.is_some()||self.top_p_milli.is_some()||self.top_k.is_some()||self.seed.is_some()}
}
pub fn sampling(p:&Profile)->Sampling{Sampling{temperature_milli:p.temperature_milli,top_p_milli:p.top_p_milli,top_k:p.top_k,seed:p.seed}}
#[derive(Debug,Clone,Copy)]
pub struct Prepared{
    runtime:RuntimeProfile,budget:RunBudget,margin:u32,compaction:Option<super::Compaction>,
}
impl Prepared{
    pub fn runtime(&self)->RuntimeProfile{self.runtime}
    pub fn budget(&self)->RunBudget{self.budget}
    pub fn context_margin(&self)->u32{self.margin}
    pub fn compaction(&self)->Option<super::Compaction>{self.compaction}
    pub fn input_limit(&self)->u32{self.runtime.context-self.runtime.max_output-self.margin}
}
/// Resolve agent and scheduler budgets independently of local inference
/// configuration. Provider jobs must not inherit CPU/GPU or sampling
/// restrictions from a local-runtime preview. Never create an authority
/// grant or reserve resources here.
pub fn resolve_run_budget(p:&Profile,base_budget:RunBudget,ceiling:RunBudget)->Result<RunBudget,Error>{
    p.validate_values().map_err(|_|Error::Invalid)?;
    if !base_budget.valid()||!ceiling.valid(){return Err(Error::Invalid);}
    let budget=RunBudget{
        model_steps:p.agent_model_steps.unwrap_or(base_budget.model_steps),
        tool_calls:p.agent_tool_calls.unwrap_or(base_budget.tool_calls),
        total_tokens:p.agent_total_tokens.unwrap_or(base_budget.total_tokens),
        deadline_ms:p.agent_deadline_ms.unwrap_or(base_budget.deadline_ms),
        repeats:p.agent_repeats.unwrap_or(base_budget.repeats),
        parallel_children:p.parallel_children.unwrap_or(base_budget.parallel_children),
        parallel_jobs:p.parallel_jobs.unwrap_or(base_budget.parallel_jobs),
    };
    if !budget.valid(){return Err(Error::Invalid);}
    if !budget.within(ceiling){return Err(Error::HostLimit);}
    Ok(budget)
}
/// Preview which preferences need a downstream adapter. These fields must
/// not be silently ignored when constructing a request.
pub fn unsupported_for_current_runtime(p:&Profile)->Vec<Field>{
    let mut fields=Vec::new();
    if p.temperature_milli.is_some(){fields.push(Field::Temperature);}
    if p.top_p_milli.is_some(){fields.push(Field::TopP);}
    if p.top_k.is_some(){fields.push(Field::TopK);}
    if p.seed.is_some(){fields.push(Field::Seed);}
    fields
}
/// Caller provides an explicit, already admitted baseline. No implicit
/// defaults, fallback, resource reservation or authority. A request over
/// a ceiling fails rather than silently clamping. Current local runtime
/// profile has no sampling arguments, so explicit sampling blocks this path.
pub fn prepare_local(p:&Profile,base:RuntimeProfile,base_margin:u32,base_budget:RunBudget,c:Ceilings)->Result<Prepared,Error>{
    p.validate_values().map_err(|_|Error::Invalid)?;
    base.validate().map_err(Error::Runtime)?;
    if sampling(p).requested(){return Err(Error::UnsupportedSampling);}
    // The local runtime only supports up to 131072 context. An absolute
    // 400k trigger cannot occur in this local profile; do not pretend it can.
    if p.compaction==Some(super::Compaction::Absolute400k){return Err(Error::UnsupportedCompaction);}
    let runtime=RuntimeProfile{
        backend:base.backend,context:p.context_tokens.unwrap_or(base.context),
        max_output:p.max_output_tokens.unwrap_or(base.max_output),
        threads:p.threads.unwrap_or(base.threads),gpu_layers:p.gpu_layers.unwrap_or(base.gpu_layers),
        startup_deadline:p.startup_timeout_ms.map(Duration::from_millis).unwrap_or(base.startup_deadline),
        generation_deadline:p.generation_timeout_ms.map(Duration::from_millis).unwrap_or(base.generation_deadline),
    }.validate().map_err(Error::Runtime)?;
    let margin=p.context_margin_tokens.unwrap_or(base_margin);
    if runtime.max_output.checked_add(margin).is_none_or(|n|n>=runtime.context){return Err(Error::Invalid);}
    let budget=resolve_run_budget(p,base_budget,c.budget)?;
    if runtime.context>c.context||runtime.max_output>c.max_output||runtime.threads>c.threads||runtime.gpu_layers>c.gpu_layers
        ||runtime.startup_deadline>c.startup_deadline||runtime.generation_deadline>c.generation_deadline
        ||u64::from(runtime.max_output)>=budget.total_tokens{return Err(Error::HostLimit);}
    Ok(Prepared{runtime,budget,margin,compaction:p.compaction})
}

/// Resolve one authenticated scope and prepare the next local run using
/// explicit already-admitted limits. Holding the Instance lease does not
/// reserve hardware; the runtime host must re-resolve before dispatch.
/// Missing coordinated schema must not be interpreted as default settings.
#[derive(Debug)]
pub enum ResolveError{Settings(super::Error),SchemaUnavailable,Execution(Error)}
pub struct ScopedExecution{pub effective:super::EffectiveSettings,pub prepared:Prepared}
impl crate::Instance{
    pub async fn prepare_scoped_execution(&self,uid:u32,scope:&crate::PreferenceScope,base:RuntimeProfile,
        base_margin:u32,base_budget:RunBudget,ceilings:Ceilings)->Result<ScopedExecution,ResolveError>{
        let effective=self.effective_settings(uid,scope).await.map_err(ResolveError::Settings)?;
        if !effective.advanced_schema{return Err(ResolveError::SchemaUnavailable);}
        let prepared=prepare_local(&effective.profile,base,base_margin,base_budget,ceilings).map_err(ResolveError::Execution)?;
        Ok(ScopedExecution{effective,prepared})
    }
}
