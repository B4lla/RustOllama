//! Synthetic performance examples only. No timing, hardware probe, real ranking,
//! memory reservation, benchmark execution, runtime integration or telemetry.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum PerformanceView {#[default] Benchmarks,Memory,Diagnostics}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum SamplePhase {Load,Prefill,Decode,#[default] Total}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum SampleCache {#[default] Cold,Warm}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum SampleFilter {#[default] All,Comparable}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum SampleId {LocalCold,RemoteCold,LocalWarm,RemoteWarm,OtherContext,MissingDecode,OtherWorkload}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum MemoryScenario {Local,Distributed}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum MemoryContext {#[default] Short,Long}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum MemoryConcurrency {#[default] Single,Two}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum MemorySize {#[default] Small,Large}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum PerformanceCommand {
    View(PerformanceView),Cache(SampleCache),Phase(SamplePhase),Filter(SampleFilter),Inspect(SampleId),Back,
    Scenario(MemoryScenario),Context(MemoryContext),Concurrency(MemoryConcurrency),Size(MemorySize),Preview,Review,Reset,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl SamplePhase {fn label(self)->Text{match self{Self::Load=>Text::PerfLoad,Self::Prefill=>Text::PerfPrefill,Self::Decode=>Text::PerfDecode,Self::Total=>Text::PerfTotal}}}
impl SampleCache {fn label(self)->Text{match self{Self::Cold=>Text::PerfCold,Self::Warm=>Text::PerfWarm}}}
impl MemoryScenario {fn label(self)->Text{match self{Self::Local=>Text::PerfLocal,Self::Distributed=>Text::PerfRemote}}}
impl MemoryContext {fn label(self)->Text{match self{Self::Short=>Text::PerfShort,Self::Long=>Text::PerfLong}}}
impl MemoryConcurrency {fn label(self)->Text{match self{Self::Single=>Text::PerfSingle,Self::Two=>Text::PerfConcurrent}}fn count(self)->u64{match self{Self::Single=>1,Self::Two=>2}}}
impl MemorySize {fn label(self)->Text{match self{Self::Small=>Text::PerfLow,Self::Large=>Text::PerfHigh}}}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Sample {cache:SampleCache,workload:u8,context:u32,prompt:u32,output:u32,load:Option<u64>,prefill:Option<u64>,decode:Option<u64>}
impl Sample {
    fn value(self,p:SamplePhase)->Option<u64>{match p{SamplePhase::Load=>self.load,SamplePhase::Prefill=>self.prefill,SamplePhase::Decode=>self.decode,SamplePhase::Total=>self.load?.checked_add(self.prefill?)?.checked_add(self.decode?)}}
    fn exclusion(self,base:Self)->Option<Exclusion>{
        if self.cache!=base.cache||self.workload!=base.workload||self.context!=base.context||self.prompt!=base.prompt||self.output!=base.output{return Some(Exclusion::DifferentKey);}
        if self.value(SamplePhase::Total).is_none()||base.value(SamplePhase::Total).is_none(){return Some(Exclusion::Incomplete);}
        None
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Exclusion {DifferentKey,Incomplete}
impl Exclusion {fn message(self,l:Locale)->&'static str{match self{Self::DifferentKey=>local(l,"Different comparison key","Clave de comparación distinta"),Self::Incomplete=>local(l,"Incomplete phase data","Faltan datos de fases")}}}
impl SampleId {
    const ALL:[Self;7]=[Self::LocalCold,Self::RemoteCold,Self::LocalWarm,Self::RemoteWarm,Self::OtherContext,Self::MissingDecode,Self::OtherWorkload];
    fn baseline(cache:SampleCache)->Self{match cache{SampleCache::Cold=>Self::LocalCold,SampleCache::Warm=>Self::LocalWarm}}
    fn name(self,l:Locale)->&'static str{match self{
        Self::LocalCold=>local(l,"Local cold baseline","Base local fría"),Self::RemoteCold=>local(l,"Remote cold example","Ejemplo remoto frío"),
        Self::LocalWarm=>local(l,"Local warm baseline","Base local caliente"),Self::RemoteWarm=>local(l,"Remote warm example","Ejemplo remoto caliente"),
        Self::OtherContext=>local(l,"Different context example","Ejemplo de contexto distinto"),Self::MissingDecode=>local(l,"Incomplete example","Ejemplo incompleto"),
        Self::OtherWorkload=>local(l,"Different workload example","Ejemplo de carga distinta")}}
    fn sample(self)->Sample{
        let cold=Sample{cache:SampleCache::Cold,workload:1,context:4096,prompt:512,output:128,load:Some(1800),prefill:Some(600),decode:Some(2400)};
        match self{
            Self::LocalCold=>cold,
            Self::RemoteCold=>Sample{load:Some(2800),prefill:Some(480),decode:Some(3200),..cold},
            Self::LocalWarm=>Sample{cache:SampleCache::Warm,load:Some(0),..cold},
            Self::RemoteWarm=>Sample{cache:SampleCache::Warm,load:Some(0),prefill:Some(480),decode:Some(3200),..cold},
            Self::OtherContext=>Sample{context:8192,..cold},
            Self::MissingDecode=>Sample{decode:None,..cold},
            Self::OtherWorkload=>Sample{workload:2,..cold},
        }
    }
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct MemoryDraft {scenario:MemoryScenario,context:MemoryContext,concurrency:MemoryConcurrency,size:MemorySize}
impl MemoryDraft {fn new(scenario:MemoryScenario)->Self{Self{scenario,context:MemoryContext::Short,concurrency:MemoryConcurrency::Single,size:MemorySize::Small}}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum PoolId {LocalHost,LocalVram,RemoteHost}
impl PoolId {fn label(self,l:Locale)->&'static str{match self{Self::LocalHost=>local(l,"Local host RAM (shared CPU/iGPU/NPU)","RAM host local (CPU/iGPU/NPU compartida)"),Self::LocalVram=>local(l,"Local dedicated VRAM","VRAM dedicada local"),Self::RemoteHost=>local(l,"Remote host RAM (not local RAM)","RAM host remota (no RAM local)")}}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Pool {id:PoolId,budget:u64,reserve:u64,weights:u64,kv:u64,scratch:u64,other:u64}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct PoolResult {pool:Pool,available:u64,required:u64}
impl Pool {
    fn calculate(self)->Option<PoolResult>{Some(PoolResult{pool:self,available:self.budget.checked_sub(self.reserve)?,required:self.weights.checked_add(self.kv)?.checked_add(self.scratch)?.checked_add(self.other)?})}
}
impl PoolResult {fn fits(self)->bool{self.required<=self.available}fn deficit(self)->u64{self.required.saturating_sub(self.available)}fn headroom(self)->u64{self.available.saturating_sub(self.required)}}
fn calculate(d:MemoryDraft)->Option<Vec<PoolResult>>{
    let n=d.concurrency.count();let context=match d.context{MemoryContext::Short=>1u64,MemoryContext::Long=>2};
    let size=match d.size{MemorySize::Small=>1u64,MemorySize::Large=>2};
    // Fixed invented MiB; no inference from model parameters, physical RAM, GPU or cache.
    // Charge each request independently, including weights, conservatively.
    let pool=|id,budget,reserve,weights:u64,kv:u64,scratch:u64,other:u64|->Option<Pool>{
        Some(Pool{id,budget,reserve,weights:weights.checked_mul(size)?.checked_mul(n)?,kv:kv.checked_mul(context)?.checked_mul(n)?,scratch:scratch.checked_mul(n)?,other:other.checked_mul(n)?})
    };
    let mut pools=vec![pool(PoolId::LocalHost,16384,4096,1024,256,512,256)?];
    match d.scenario{
        MemoryScenario::Local=>pools.push(pool(PoolId::LocalVram,8192,1024,4096,768,512,256)?),
        MemoryScenario::Distributed=>{
            pools.push(pool(PoolId::LocalVram,8192,1024,2048,512,512,256)?);
            pools.push(pool(PoolId::RemoteHost,12288,3072,4096,768,512,256)?);
        }
    }
    pools.into_iter().map(Pool::calculate).collect()
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Preview {draft:MemoryDraft,pools:Vec<PoolResult>,reviewed:bool}
#[derive(Default)]
pub(crate) struct PerformanceState {
    pub revision:u64,view:PerformanceView,cache:SampleCache,phase:SamplePhase,filter:SampleFilter,detail:Option<SampleId>,
    draft:Option<MemoryDraft>,preview:Option<Preview>,
}
type Control=(&'static str,Text,PerformanceCommand,bool);
type Line=(String,Option<PerformanceCommand>);
impl PerformanceState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_preview();}
    pub fn dismiss_preview(&mut self){self.preview=None;}
    #[cfg(test)]
    pub fn has_draft(&self)->bool{self.draft.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.preview.as_ref().is_some_and(|p|p.reviewed)}
    fn visible(&self,id:SampleId)->bool{let s=id.sample();s.cache==self.cache&&(self.filter==SampleFilter::All||s.exclusion(SampleId::baseline(self.cache).sample()).is_none())}
    fn valid_preview(&self)->bool{self.preview.as_ref().is_some_and(|p|Some(p.draft)==self.draft)}
    pub fn allowed(&self,c:PerformanceCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            PerformanceCommand::View(v)=>v!=self.view||self.detail.is_some(),
            PerformanceCommand::Cache(c)=>self.view==PerformanceView::Benchmarks&&self.detail.is_none()&&self.cache!=c,
            PerformanceCommand::Phase(p)=>self.view==PerformanceView::Benchmarks&&self.detail.is_none()&&self.phase!=p,
            PerformanceCommand::Filter(f)=>self.view==PerformanceView::Benchmarks&&self.detail.is_none()&&self.filter!=f,
            PerformanceCommand::Inspect(id)=>self.view==PerformanceView::Benchmarks&&self.detail.is_none()&&self.visible(id),
            PerformanceCommand::Back=>self.detail.is_some(),
            PerformanceCommand::Scenario(s)=>self.view==PerformanceView::Memory&&self.draft.map(|d|d.scenario)!=Some(s),
            PerformanceCommand::Context(c)=>self.view==PerformanceView::Memory&&self.draft.is_some_and(|d|d.context!=c),
            PerformanceCommand::Concurrency(n)=>self.view==PerformanceView::Memory&&self.draft.is_some_and(|d|d.concurrency!=n),
            PerformanceCommand::Size(s)=>self.view==PerformanceView::Memory&&self.draft.is_some_and(|d|d.size!=s),
            PerformanceCommand::Preview=>self.view==PerformanceView::Memory&&self.draft.is_some()&&!self.valid_preview(),
            PerformanceCommand::Review=>self.view==PerformanceView::Memory&&self.valid_preview()&&self.preview.as_ref().is_some_and(|p|!p.reviewed),
            PerformanceCommand::Reset=>self.view==PerformanceView::Memory&&self.draft.is_some(),
        }
    }
    pub fn apply(&mut self,c:PerformanceCommand)->bool{
        if !self.allowed(c){return false;}
        match c{
            PerformanceCommand::View(v)=>{self.view=v;self.detail=None;self.dismiss_preview();}
            PerformanceCommand::Cache(c)=>self.cache=c,
            PerformanceCommand::Phase(p)=>self.phase=p,
            PerformanceCommand::Filter(f)=>self.filter=f,
            PerformanceCommand::Inspect(id)=>self.detail=Some(id),
            PerformanceCommand::Back=>self.detail=None,
            PerformanceCommand::Scenario(s)=>{self.draft=Some(MemoryDraft::new(s));self.dismiss_preview();}
            PerformanceCommand::Context(c)=>{if let Some(d)=self.draft.as_mut(){d.context=c;}self.dismiss_preview();}
            PerformanceCommand::Concurrency(n)=>{if let Some(d)=self.draft.as_mut(){d.concurrency=n;}self.dismiss_preview();}
            PerformanceCommand::Size(s)=>{if let Some(d)=self.draft.as_mut(){d.size=s;}self.dismiss_preview();}
            PerformanceCommand::Preview=>{let Some(draft)=self.draft else{return false;};let Some(pools)=calculate(draft) else{return false;};self.preview=Some(Preview{draft,pools,reviewed:false});}
            PerformanceCommand::Review=>{let Some(p)=self.preview.as_mut() else{return false;};p.reviewed=true;}
            PerformanceCommand::Reset=>{self.draft=None;self.dismiss_preview();}
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("perf-bench",Text::PerfBench,PerformanceCommand::View(PerformanceView::Benchmarks),self.view==PerformanceView::Benchmarks),
            ("perf-memory",Text::PerfMemory,PerformanceCommand::View(PerformanceView::Memory),self.view==PerformanceView::Memory),
            ("perf-diagnostics",Text::PerfDiagnostics,PerformanceCommand::View(PerformanceView::Diagnostics),self.view==PerformanceView::Diagnostics)];
        if self.detail.is_some(){out.push(("perf-back",Text::SettingsBack,PerformanceCommand::Back,false));return out;}
        match self.view{
            PerformanceView::Benchmarks=>{
                for (id,c) in [("perf-cold",SampleCache::Cold),("perf-warm",SampleCache::Warm)]{out.push((id,c.label(),PerformanceCommand::Cache(c),self.cache==c));}
                for (id,p) in [("perf-load",SamplePhase::Load),("perf-prefill",SamplePhase::Prefill),("perf-decode",SamplePhase::Decode),("perf-total",SamplePhase::Total)]{out.push((id,p.label(),PerformanceCommand::Phase(p),self.phase==p));}
                for (id,label,f) in [("perf-all",Text::PerfAll,SampleFilter::All),("perf-comparable",Text::PerfComparable,SampleFilter::Comparable)]{out.push((id,label,PerformanceCommand::Filter(f),self.filter==f));}
            }
            PerformanceView::Memory=>{
                for (id,s) in [("perf-local",MemoryScenario::Local),("perf-remote",MemoryScenario::Distributed)]{out.push((id,s.label(),PerformanceCommand::Scenario(s),self.draft.is_some_and(|d|d.scenario==s)));}
                if let Some(d)=self.draft{
                    for (id,c) in [("perf-short",MemoryContext::Short),("perf-long",MemoryContext::Long)]{out.push((id,c.label(),PerformanceCommand::Context(c),d.context==c));}
                    for (id,n) in [("perf-single",MemoryConcurrency::Single),("perf-concurrent",MemoryConcurrency::Two)]{out.push((id,n.label(),PerformanceCommand::Concurrency(n),d.concurrency==n));}
                    for (id,s) in [("perf-low",MemorySize::Small),("perf-high",MemorySize::Large)]{out.push((id,s.label(),PerformanceCommand::Size(s),d.size==s));}
                    out.extend([("perf-preview",Text::PerfPreview,PerformanceCommand::Preview,self.valid_preview()),("perf-review",Text::PerfReview,PerformanceCommand::Review,self.preview.as_ref().is_some_and(|p|p.reviewed)),("perf-reset",Text::PerfReset,PerformanceCommand::Reset,false)]);
                }
            }
            PerformanceView::Diagnostics=>{}
        }
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let unknown=local(l,"Unknown","Desconocido");
        let value=|v:Option<u64>|v.map(|n|format!("{n} ms")).unwrap_or_else(||unknown.into());
        let mut rows=vec![(local(l,"Synthetic examples only. No measurements or reservations.","Ejemplos sintéticos. Sin mediciones ni reservas reales.").into(),None)];
        match self.view{
            PerformanceView::Benchmarks=>{
                let base=SampleId::baseline(self.cache).sample();
                if let Some(id)=self.detail{
                    let s=id.sample();rows.push((id.name(l).into(),None));
                    rows.push((format!("{} · {} {} · {} {} / {} {}",l.text(s.cache.label()),local(l,"Context","Contexto"),s.context,local(l,"Prompt","Entrada"),s.prompt,local(l,"Output","Salida"),s.output),None));
                    rows.push((format!("{}: {}",local(l,"Synthetic workload key","Clave sintética de carga"),s.workload),None));
                    for p in [SamplePhase::Load,SamplePhase::Prefill,SamplePhase::Decode,SamplePhase::Total]{rows.push((format!("{}: {}",l.text(p.label()),value(s.value(p))),None));}
                    if let Some(e)=s.exclusion(base){rows.push((e.message(l).into(),None));}
                    else if let (Some(a),Some(b))=(s.value(self.phase),base.value(self.phase)){
                        rows.push((format!("{}: {:+} ms",local(l,"Example difference vs baseline","Diferencia de ejemplo frente a base"),i128::from(a)-i128::from(b)),None));
                    }
                }else{
                    rows.push((format!("{} · {} · {}",l.text(self.cache.label()),l.text(self.phase.label()),local(l,"Fixed comparison key: workload 1 / 4096 / 512 in / 128 out","Clave fija de comparación: carga 1 / 4096 / 512 entrada / 128 salida")),None));
                    for id in SampleId::ALL.into_iter().filter(|id|self.visible(*id)){
                        let s=id.sample();let note=s.exclusion(base).map(|e|e.message(l)).unwrap_or_else(||local(l,"Comparable fixture","Ejemplo comparable"));
                        rows.push((format!("{} · {} · {note}",id.name(l),value(s.value(self.phase))),Some(PerformanceCommand::Inspect(id))));
                    }
                }
                rows.push((local(l,"No ranking across different keys or incomplete phases; no physical speedup is implied.","Sin ranking entre claves distintas o fases incompletas; no implica mejora física.").into(),None));
            }
            PerformanceView::Memory=>if let Some(d)=self.draft{
                rows.push((format!("{} · {} · {} · {}",l.text(d.scenario.label()),l.text(d.context.label()),l.text(d.concurrency.label()),l.text(d.size.label())),None));
                rows.push((local(l,"Fixed example MiB; each request charged independently. No sharing, eviction or actual admission.","MiB de ejemplo fijos; cada solicitud se contabiliza de forma independiente. Sin sharing, eviction ni admisión real.").into(),None));
                if let Some(p)=self.preview.as_ref().filter(|_|self.valid_preview()){
                    for r in &p.pools{
                        rows.push((r.pool.id.label(l).into(),None));
                        rows.push((format!("{}: {} / {} / {} MiB",local(l,"Budget / reserve / usable","Presupuesto / reserva / utilizable"),r.pool.budget,r.pool.reserve,r.available),None));
                        rows.push((format!("{}: {} / {} / {} / {} MiB",local(l,"Weights / KV / scratch / other","Pesos / KV / temporales / otros"),r.pool.weights,r.pool.kv,r.pool.scratch,r.pool.other),None));
                        rows.push((format!("{}: {} MiB · {}: {} MiB",local(l,"Demand","Demanda"),r.required,if r.fits(){local(l,"Headroom","Margen")}else{local(l,"Deficit","Déficit")},if r.fits(){r.headroom()}else{r.deficit()}),None));
                    }
                    rows.push((if p.pools.iter().all(|r|r.fits()){local(l,"All example pools fit; not real compatibility.","Todos los pools de ejemplo caben; no es compatibilidad real.")}else{local(l,"Example budget exceeded in at least one pool; cannot offset with another pool.","Presupuesto de ejemplo superado en al menos un pool; no se compensa con otro pool.")}.into(),None));
                    if p.reviewed{rows.push((local(l,"Example reviewed locally; no reservation or launch authorized.","Ejemplo revisado localmente; sin reserva ni autorización de ejecución.").into(),None));}
                }
            }else{rows.push((local(l,"Choose a memory scenario.","Selecciona un escenario de memoria.").into(),None));},
            PerformanceView::Diagnostics=>{
                let a=SampleId::LocalCold.sample();let b=SampleId::RemoteCold.sample();
                if a.exclusion(b).is_none(){
                    for phase in [SamplePhase::Load,SamplePhase::Prefill,SamplePhase::Decode]{
                        if let (Some(x),Some(y))=(a.value(phase),b.value(phase)){rows.push((format!("{} · {}: {:+} ms",local(l,"Remote minus local example","Ejemplo remoto menos local"),l.text(phase.label()),i128::from(y)-i128::from(x)),None));}
                    }
                }
                rows.push((local(l,"Phase differences are observations of invented inputs, not causal attribution to a node or link.","Las diferencias de fases proceden de entradas inventadas; no atribuyen causalidad a un nodo o enlace.").into(),None));
                for field in [local(l,"Actual TTFT / decode throughput / batch throughput","TTFT / rendimiento decode / rendimiento batch reales"),local(l,"Actual bandwidth / jitter / utilization","Ancho de banda / jitter / utilización reales"),local(l,"Actual memory peaks / OOM / power","Picos de memoria / OOM / consumo reales"),local(l,"Quality / cleanup / repeated measurements / evidence age","Calidad / limpieza / repeticiones / antigüedad de evidencia")]{rows.push((format!("{field}: {unknown}"),None));}
                rows.push((local(l,"No real bottleneck identified. Require matched workload, controlled experiments and authenticated observations.","No se identifica un cuello de botella real. Se requieren carga equivalente, experimentos controlados y observaciones autenticadas.").into(),None));
            }
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn memory(scenario:MemoryScenario)->PerformanceState{let mut s=PerformanceState::default();assert!(s.apply(PerformanceCommand::View(PerformanceView::Memory)));assert!(s.apply(PerformanceCommand::Scenario(scenario)));s}
    #[test]
    fn comparison_key_and_incomplete_data_are_rejected(){
        let base=SampleId::LocalCold.sample();
        assert_eq!(SampleId::RemoteCold.sample().exclusion(base),None);
        for id in [SampleId::OtherContext,SampleId::OtherWorkload,SampleId::LocalWarm]{assert_eq!(id.sample().exclusion(base),Some(Exclusion::DifferentKey));}
        assert_eq!(SampleId::MissingDecode.sample().exclusion(base),Some(Exclusion::Incomplete));
    }
    #[test]
    fn phase_total_preserves_zero_and_unknown(){
        assert_eq!(SampleId::LocalCold.sample().value(SamplePhase::Total),Some(4800));
        assert_eq!(SampleId::LocalWarm.sample().value(SamplePhase::Load),Some(0));
        assert_eq!(SampleId::MissingDecode.sample().value(SamplePhase::Total),None);
        let s=Sample{load:Some(u64::MAX),..SampleId::LocalCold.sample()};assert_eq!(s.value(SamplePhase::Total),None);
    }
    #[test]
    fn filters_and_cache_do_not_allow_hidden_details(){
        let mut s=PerformanceState::default();assert!(s.apply(PerformanceCommand::Filter(SampleFilter::Comparable)));
        assert!(!s.apply(PerformanceCommand::Inspect(SampleId::MissingDecode)));assert!(!s.apply(PerformanceCommand::Inspect(SampleId::LocalWarm)));
        assert!(s.apply(PerformanceCommand::Cache(SampleCache::Warm)));assert!(s.apply(PerformanceCommand::Inspect(SampleId::LocalWarm)));assert!(!s.apply(PerformanceCommand::Cache(SampleCache::Cold)));
    }
    #[test]
    fn local_budget_exact_and_conservative(){
        let d=MemoryDraft::new(MemoryScenario::Local);let p=calculate(d).unwrap_or_default();
        assert_eq!(p.len(),2);assert_eq!(p[1].available,7168);assert_eq!(p[1].required,5632);assert_eq!(p[1].headroom(),1536);assert!(p.iter().all(|r|r.fits()));
    }
    #[test]
    fn remote_and_local_pools_are_not_interchangeable(){
        let d=MemoryDraft{size:MemorySize::Large,concurrency:MemoryConcurrency::Two,..MemoryDraft::new(MemoryScenario::Distributed)};
        let p=calculate(d).unwrap_or_default();assert_eq!(p.len(),3);
        assert_eq!(p.iter().filter(|r|r.pool.id==PoolId::LocalHost).count(),1);
        assert_eq!(p.iter().filter(|r|r.pool.id==PoolId::RemoteHost).count(),1);
        assert!(p.iter().any(|r|!r.fits()));assert!(p.iter().any(|r|r.fits()));assert!(p[2].deficit()>0);
    }
    #[test]
    fn overflow_and_impossible_reserve_fail_closed(){
        let pool=Pool{id:PoolId::LocalHost,budget:10,reserve:11,weights:0,kv:0,scratch:0,other:0};assert!(pool.calculate().is_none());
        let pool=Pool{budget:10,reserve:0,weights:u64::MAX,kv:1,..pool};assert!(pool.calculate().is_none());
    }
    #[test]
    fn changing_draft_revokes_review_even_if_over_budget(){
        let mut s=memory(MemoryScenario::Local);assert!(!s.apply(PerformanceCommand::Review));assert!(s.apply(PerformanceCommand::Preview));assert!(s.apply(PerformanceCommand::Review));assert!(s.apply(PerformanceCommand::Size(MemorySize::Large)));assert!(!s.reviewed());assert!(s.apply(PerformanceCommand::Preview));assert!(s.preview.as_ref().is_some_and(|p|p.pools.iter().any(|r|!r.fits())));assert!(s.apply(PerformanceCommand::Review));assert!(s.reviewed());
        assert!(s.apply(PerformanceCommand::View(PerformanceView::Diagnostics)));assert!(!s.reviewed());assert!(!s.apply(PerformanceCommand::Preview));
    }
    #[test]
    fn exhausted_revision_fails_closed(){
        let mut s=memory(MemoryScenario::Distributed);s.revision=u64::MAX;assert!(!s.apply(PerformanceCommand::Preview));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
