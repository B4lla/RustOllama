//! Read-only review of explicitly supplied metadata plans. The underlying
//! context ledger and delegation supervisor are the existing product contracts;
//! their instances are temporary, never passed to a runtime or used as grants.
use crate::{Locale, catalog_capture::{self,Failure}};
use ai_domain::{ConversationId,EvidenceId,Observation,OwnerId,ProjectId,RunId,WorkspaceId};
use ai_context_engine as context;
use ai_agent_core::{delegation as agents,tools::ToolKind};
use serde::Deserialize;
use std::{collections::BTreeSet,sync::atomic::AtomicBool};
pub(crate) const MAX_BYTES:usize=65536;
const MAX_CONTEXT:usize=128;
const MAX_TASKS:usize=32;
const MAX_AGENTS:usize=16;
const PAGE:usize=8;
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ScopeWire{owner:String,workspace:String,project:Option<String>,conversation:String}
impl ScopeWire{
    fn typed(self)->Result<context::Scope,Failure>{
        Ok(context::Scope{owner:OwnerId::parse(&self.owner).map_err(|_|Failure::Invalid)?,
            workspace:WorkspaceId::parse(&self.workspace).map_err(|_|Failure::Invalid)?,
            project:self.project.as_deref().map(ProjectId::parse).transpose().map_err(|_|Failure::Invalid)?,
            conversation:ConversationId::parse(&self.conversation).map_err(|_|Failure::Invalid)?})
    }
}
fn digest(s:&str)->Result<[u8;32],Failure>{
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){return Err(Failure::Invalid);}
    let mut bytes=[0;32];for(i,b)in bytes.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_|Failure::Invalid)?;}
    if bytes==[0;32]{return Err(Failure::Invalid);}Ok(bytes)
}
#[derive(Clone,Copy,Deserialize)]
#[serde(rename_all="snake_case")]
enum Category{System,Policy,Objective,User,ProjectInstructions,Skill,ToolSchema,History,File,Attachment,ToolCall,ToolResult,Memory,Overhead,Decision,Pending,Evidence,Approval,Revision}
impl Category{
    fn typed(self)->context::Category{
        use context::Category as C;
        match self{Self::System=>C::System,Self::Policy=>C::Policy,Self::Objective=>C::Objective,Self::User=>C::User,
            Self::ProjectInstructions=>C::ProjectInstructions,Self::Skill=>C::Skill,Self::ToolSchema=>C::ToolSchema,Self::History=>C::History,
            Self::File=>C::File,Self::Attachment=>C::Attachment,Self::ToolCall=>C::ToolCall,Self::ToolResult=>C::ToolResult,
            Self::Memory=>C::Memory,Self::Overhead=>C::Overhead,Self::Decision=>C::Decision,Self::Pending=>C::Pending,Self::Evidence=>C::Evidence,Self::Approval=>C::Approval,Self::Revision=>C::Revision}
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ItemWire{id:String,category:Category,sha256:String,evidence:String,bytes:u64,pinned:bool,critical:bool,estimated_tokens:Option<u64>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContextWire{scope:ScopeWire,model_sha256:String,tokenizer_sha256:String,template_sha256:String,
    window:u64,output_reserve:u64,margin:u64,items:Vec<ItemWire>}
pub(crate) struct ContextReview{view:context::View,items:usize,bytes:u64,pinned:usize,critical:usize}
pub(crate) fn context_review(raw:&[u8],cancel:&AtomicBool)->Result<ContextReview,Failure>{
    if raw.len()>MAX_BYTES{return Err(Failure::Limit);}
    catalog_capture::check(cancel)?;
    let wire:ContextWire=serde_json::from_slice(raw).map_err(|_|Failure::Invalid)?;
    if wire.items.len()>MAX_CONTEXT{return Err(Failure::Limit);}
    let binding=context::Binding{model:digest(&wire.model_sha256)?,tokenizer:digest(&wire.tokenizer_sha256)?,template_and_tools:digest(&wire.template_sha256)?};
    let budget=context::Budget{window:wire.window,output_reserve:wire.output_reserve,margin:wire.margin};
    let mut items=Vec::new();let mut bytes=0u64;let mut pinned=0;let mut critical=0;
    for w in wire.items{
        catalog_capture::check(cancel)?;
        let origin=EvidenceId::parse(&w.evidence).map_err(|_|Failure::Invalid)?;
        bytes=bytes.checked_add(w.bytes).ok_or(Failure::Limit)?;
        pinned+=usize::from(w.pinned);critical+=usize::from(w.critical);
        // All declarations are untrusted estimates and local-only; no
        // manufactured measured receipt or export permission.
        let tokens=w.estimated_tokens.map_or(Observation::Unknown,|value|Observation::Estimated{value,method:origin.clone()});
        items.push(context::Item{id:w.id,category:w.category.typed(),content:digest(&w.sha256)?,origin,bytes:w.bytes,
            pinned:w.pinned,critical:w.critical,confidentiality:context::Confidentiality::LocalOnly,sources:Vec::new(),tokens});
    }
    let count=items.len();
    let ledger=context::Ledger::new(wire.scope.typed()?,binding,budget,items).map_err(|_|Failure::Invalid)?;
    let view=ledger.view().map_err(|_|Failure::Invalid)?;
    catalog_capture::check(cancel)?;
    Ok(ContextReview{view,items:count,bytes,pinned,critical})
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl ContextReview{
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let v=&self.view;
        let mut rows=vec![
            format!("{}: {} · {}: {} · {}: {}",tr(l,"Declared context window","Ventana de contexto declarada"),v.budget.window,
                tr(l,"Output reserve","Reserva de salida"),v.budget.output_reserve,tr(l,"Margin","Margen"),v.budget.margin),
            format!("{}: {}",tr(l,"Input budget","Presupuesto de entrada"),v.budget.input_limit().map_or_else(|_|"—".into(),|n|n.to_string())),
            format!("{}: {} · {}: {} · {}: {} · {}: {}",tr(l,"Items","Elementos"),self.items,tr(l,"Declared bytes","Bytes declarados"),self.bytes,
                tr(l,"Pinned","Fijados"),self.pinned,tr(l,"Critical","Críticos"),self.critical),
            tr(l,"Actual serialized prompt tokens and remaining headroom: unknown (no tokenizer receipt).",
                "Tokens reales del prompt serializado y espacio restante: desconocidos (sin recibo de tokenizer).").into(),
            tr(l,"Declared attribution per category, not additive prompt usage:","Atribución declarada por categoría, no uso aditivo del prompt:").into(),
        ];
        for (cat,a) in &v.attribution_estimated{
            rows.push(format!("{cat:?} · {}: {} · {}: {}",tr(l,"Estimated sum","Suma estimada"),a.sum,tr(l,"Unknown items","Elementos desconocidos"),a.unknown_items));
        }
        rows.push(tr(l,"Temporary ledger only; no model, prompt assembly, measured counts, compaction, history changes or transfer.",
            "Solo ledger temporal; sin modelo, construcción de prompt, mediciones, compactación, cambios de historial ni transferencia.").into());
        rows
    }
}
#[derive(Clone,Copy,Deserialize)]
#[serde(rename_all="snake_case")]
enum RoleWire{Explorer,Researcher,TestRunner,Reviewer,ImplementationWorker,Custom}
impl RoleWire{fn typed(self)->agents::Role{match self{Self::Explorer=>agents::Role::Explorer,Self::Researcher=>agents::Role::Researcher,
    Self::TestRunner=>agents::Role::TestRunner,Self::Reviewer=>agents::Role::Reviewer,Self::ImplementationWorker=>agents::Role::ImplementationWorker,Self::Custom=>agents::Role::Custom}}}
#[derive(Clone,Copy,Deserialize,PartialEq,Eq)]
#[serde(rename_all="snake_case")]
enum Tool{Read,Search}
fn tools(input:&[Tool])->Result<BTreeSet<ToolKind>,Failure>{
    if input.len()>2{return Err(Failure::Invalid);}
    let set:BTreeSet<_>=input.iter().map(|t|match t{Tool::Read=>ToolKind::Read,Tool::Search=>ToolKind::Search}).collect();
    if set.len()!=input.len(){return Err(Failure::Invalid);}Ok(set)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentWire{id:String,role:RoleWire,model:String,tools:Vec<Tool>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskWire{id:String,agent:String,goal:String,acceptance:String,snapshot_sha256:String,dependencies:Vec<String>,tools:Vec<Tool>,tokens:u64,deadline_ms:u64}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LimitsWire{tasks:usize,parallel:usize,tokens:u64,deadline_ms:u64,result_bytes:usize}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AgentPlanWire{scope:ScopeWire,parent:String,limits:LimitsWire,tools:Vec<Tool>,agents:Vec<AgentWire>,tasks:Vec<TaskWire>}
struct TaskRow{id:String,dependencies:usize,tokens:u64,deadline:u64}
pub(crate) struct AgentReview{rows:Vec<TaskRow>,agents:usize,reserved:u64,limit:u64,parallel:usize,deadline:u64}
pub(crate) fn agent_review(raw:&[u8],cancel:&AtomicBool)->Result<AgentReview,Failure>{
    if raw.len()>MAX_BYTES{return Err(Failure::Limit);}
    catalog_capture::check(cancel)?;
    let w:AgentPlanWire=serde_json::from_slice(raw).map_err(|_|Failure::Invalid)?;
    if w.tasks.len()>MAX_TASKS||w.agents.len()>MAX_AGENTS||w.limits.tasks>MAX_TASKS{return Err(Failure::Limit);}
    let s=w.scope.typed()?;
    let scope=ai_tool_broker::Scope{owner:s.owner,workspace:s.workspace,project:s.project,conversation:Some(s.conversation)};
    let parent=RunId::parse(&w.parent).map_err(|_|Failure::Invalid)?;
    let limits=agents::Limits{tasks:w.limits.tasks,parallel:w.limits.parallel,tokens:w.limits.tokens,
        deadline_ms:w.limits.deadline_ms,result_bytes:w.limits.result_bytes};
    let count=w.agents.len();let mut registry=Vec::new();
    for a in w.agents{
        catalog_capture::check(cancel)?;
        // Only opaque local model labels and read-only proposals. No provider
        // credential references, write isolation assertions or actual grants.
        if !catalog_capture::valid_id(&a.model){return Err(Failure::Invalid);}
        registry.push(agents::Agent{id:a.id,role:a.role.typed(),model:agents::Model::Local{model:a.model},tools:tools(&a.tools)?,access:agents::Access::ReadOnly});
    }
    let mut supervisor=agents::Delegation::new(scope.clone(),parent.clone(),limits,tools(&w.tools)?,agents::Access::ReadOnly,registry).map_err(|_|Failure::Invalid)?;
    let mut rows=Vec::new();
    for t in w.tasks{
        catalog_capture::check(cancel)?;
        if t.dependencies.len()>MAX_TASKS||t.goal.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t'))||
            t.acceptance.chars().any(|c|c.is_control()&&!matches!(c,'\n'|'\t')){return Err(Failure::Invalid);}
        let row=TaskRow{id:t.id.clone(),dependencies:t.dependencies.len(),tokens:t.tokens,deadline:t.deadline_ms};
        supervisor.submit(&scope,&parent,agents::Task{id:t.id,agent:t.agent,goal:t.goal,acceptance:t.acceptance,
            snapshot:digest(&t.snapshot_sha256)?,dependencies:t.dependencies,tools:tools(&t.tools)?,access:agents::Access::ReadOnly,
            tokens:t.tokens,deadline_ms:t.deadline_ms}).map_err(|_|Failure::Invalid)?;
        if supervisor.state(&scope,&parent,&row.id).map_err(|_|Failure::Invalid)?!=agents::State::Queued{return Err(Failure::Invalid);}
        rows.push(row);
    }
    // Never call start, placement, completion, result acceptance or cancel.
    // The isolated supervisor dies here; nothing is queued in the daemon.
    let reserved=supervisor.reserved_tokens();
    catalog_capture::check(cancel)?;
    Ok(AgentReview{rows,agents:count,reserved,limit:w.limits.tokens,parallel:w.limits.parallel,deadline:w.limits.deadline_ms})
}
impl AgentReview{
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let mut rows=vec![
            format!("{}: {} · {}: {}",tr(l,"Declared agents","Agentes declarados"),self.agents,tr(l,"Validated plan tasks","Tareas del plan validadas"),self.rows.len()),
            format!("{}: {}/{} · {}: {} · {}: {} ms",tr(l,"Temporary token reservation","Reserva temporal de tokens"),self.reserved,self.limit,
                tr(l,"Parallel limit","Límite paralelo"),self.parallel,tr(l,"Declared relative deadline","Plazo relativo declarado"),self.deadline),
            tr(l,"Dependency order and budget checked by Delegation::submit; no task dispatched.","Orden de dependencias y presupuesto comprobados por Delegation::submit; ninguna tarea enviada.").into()
        ];
        for r in self.rows.iter().take(PAGE){
            rows.push(format!("{} · {}: {} · {}: {} · {}: {} ms",r.id,tr(l,"Dependencies","Dependencias"),r.dependencies,
                tr(l,"Reserved tokens","Tokens reservados"),r.tokens,tr(l,"Relative deadline","Plazo relativo"),r.deadline));
        }
        if self.rows.len()>PAGE{rows.push(format!("{}: {}",tr(l,"Additional validated tasks not displayed","Tareas validadas adicionales no mostradas"),self.rows.len()-PAGE));}
        rows.push(tr(l,"Read-only plan validation. No real queue, worker, account, model availability, grant or result.",
            "Validación de plan de solo lectura. Sin cola real, worker, cuenta, disponibilidad de modelo, permiso ni resultado.").into());
        rows
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn scope()->serde_json::Value{serde_json::json!({"owner":"o","workspace":"w","project":"p","conversation":"c"})}
    fn context_wire()->serde_json::Value{
        let d="a".repeat(64);
        serde_json::json!({"scope":scope(),"model_sha256":d,"tokenizer_sha256":d,"template_sha256":d,
            "window":1000,"output_reserve":100,"margin":50,"items":[
                {"id":"h","category":"history","sha256":d,"evidence":"e","bytes":12,"pinned":true,"critical":false,"estimated_tokens":3},
                {"id":"f","category":"file","sha256":d,"evidence":"e","bytes":20,"pinned":false,"critical":true,"estimated_tokens":null}]})
    }
    fn agent_wire()->serde_json::Value{
        serde_json::json!({"scope":scope(),"parent":"run","limits":{"tasks":4,"parallel":2,"tokens":100,"deadline_ms":1000,"result_bytes":100},
            "tools":["read","search"],"agents":[{"id":"a","role":"reviewer","model":"local-model","tools":["read"]}],
            "tasks":[{"id":"first","agent":"a","goal":"review","acceptance":"report","snapshot_sha256":"a".repeat(64),"dependencies":[],"tools":["read"],"tokens":20,"deadline_ms":800},
                {"id":"second","agent":"a","goal":"review","acceptance":"report","snapshot_sha256":"b".repeat(64),"dependencies":["first"],"tools":["read"],"tokens":30,"deadline_ms":900}]})
    }
    fn c(v:&serde_json::Value)->Result<ContextReview,Failure>{context_review(v.to_string().as_bytes(),&AtomicBool::new(false))}
    fn a(v:&serde_json::Value)->Result<AgentReview,Failure>{agent_review(v.to_string().as_bytes(),&AtomicBool::new(false))}
    #[test]fn context_uses_ledger_and_never_fabricates_prompt_counts()->Result<(),Failure>{
        let r=c(&context_wire())?;assert_eq!(r.items,2);assert_eq!(r.bytes,32);assert_eq!(r.pinned,1);assert_eq!(r.critical,1);
        assert!(matches!(r.view.prompt,Observation::Unknown));assert_eq!(r.view.headroom,context::Headroom::Unknown);
        assert_eq!(r.view.attribution_estimated.get(&context::Category::History).map(|a|a.sum),Some(3));Ok(())
    }
    #[test]fn context_rejects_bad_budget_duplicate_and_unknown_fields(){
        let mut v=context_wire();v["output_reserve"]=1000.into();assert!(c(&v).is_err());
        let mut v=context_wire();v["items"][1]["id"]="h".into();assert!(c(&v).is_err());
        let mut v=context_wire();v["items"][0]["measured_tokens"]=123.into();assert!(c(&v).is_err());
    }
    #[test]fn plan_checks_dependencies_and_reserves_lifetime_budget()->Result<(),Failure>{
        let r=a(&agent_wire())?;assert_eq!(r.rows.len(),2);assert_eq!(r.reserved,50);
        assert!(r.lines(Locale::En).join(" ").contains("no task dispatched"));Ok(())
    }
    #[test]fn plan_rejects_forward_dependencies_over_budget_and_extra_tools(){
        let mut v=agent_wire();v["tasks"][0]["dependencies"]=serde_json::json!(["second"]);assert!(a(&v).is_err());
        let mut v=agent_wire();v["tasks"][1]["tokens"]=81.into();assert!(a(&v).is_err());
        let mut v=agent_wire();v["tasks"][1]["tools"]=serde_json::json!(["search"]);assert!(a(&v).is_err());
        let mut v=agent_wire();v["tasks"][1]["tools"]=serde_json::json!(["write"]);assert!(a(&v).is_err());
    }
    #[test]fn cancellation_and_digest_fail_closed(){
        assert!(matches!(context_review(b"{}",&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(matches!(agent_review(b"{}",&AtomicBool::new(true)),Err(Failure::Cancelled)));
        assert!(digest(&"0".repeat(64)).is_err());assert!(digest(&"A".repeat(64)).is_err());
    }
}
