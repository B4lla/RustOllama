//! Offline schedule and queue projection. Fixed example data; no scheduler, clock,
//! filesystem, external action, durable job, execution or permission.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum JobsView {#[default] Queue, History, Schedule}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum JobFilter {#[default] All, Waiting, Running, Attention, Finished}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum JobExample {Queued,Running,Approval,Paused,Succeeded,Failed,Cancelled,Expired}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum JobTemplate {Maintenance,Review,Tests}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum Recurrence {#[default] Once,Daily,Weekly}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum Slot {#[default] Early,Late}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum MissedPolicy {#[default] Skip,CatchUp}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ContextMode {#[default] Snapshot,Live}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum JobCommand {
    View(JobsView),Filter(JobFilter),Inspect(JobExample),Back,
    Template(JobTemplate),Recurrence(Recurrence),Slot(Slot),Missed(MissedPolicy),Context(ContextMode),
    TogglePause,Preview,Review,Reset,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl JobExample {
    const ALL:[Self;8]=[Self::Queued,Self::Running,Self::Approval,Self::Paused,Self::Succeeded,Self::Failed,Self::Cancelled,Self::Expired];
    fn terminal(self)->bool{matches!(self,Self::Succeeded|Self::Failed|Self::Cancelled|Self::Expired)}
    fn matches(self,f:JobFilter)->bool{match f{JobFilter::All=>true,JobFilter::Waiting=>matches!(self,Self::Queued|Self::Paused),JobFilter::Running=>self==Self::Running,JobFilter::Attention=>matches!(self,Self::Approval|Self::Failed|Self::Expired),JobFilter::Finished=>self.terminal()}}
    fn id(self)->&'static str{match self{Self::Queued=>"fixture-01",Self::Running=>"fixture-02",Self::Approval=>"fixture-03",Self::Paused=>"fixture-04",Self::Succeeded=>"fixture-05",Self::Failed=>"fixture-06",Self::Cancelled=>"fixture-07",Self::Expired=>"fixture-08"}}
    fn state(self,l:Locale)->&'static str{match self{
        Self::Queued=>local(l,"Queued","En cola"),Self::Running=>local(l,"Running","En curso"),Self::Approval=>local(l,"Waiting for approval","Pendiente de aprobación"),Self::Paused=>local(l,"Paused","En pausa"),Self::Succeeded=>local(l,"Succeeded","Completado"),Self::Failed=>local(l,"Failed","Fallido"),Self::Cancelled=>local(l,"Cancelled","Cancelado"),Self::Expired=>local(l,"Expired","Vencido")}}
    fn template(self)->JobTemplate{match self{Self::Queued|Self::Succeeded|Self::Expired=>JobTemplate::Maintenance,Self::Approval|Self::Paused|Self::Cancelled=>JobTemplate::Review,_=>JobTemplate::Tests}}
}
impl JobTemplate {fn label(self)->Text{match self{Self::Maintenance=>Text::JobsMaintenance,Self::Review=>Text::JobsReviewTask,Self::Tests=>Text::JobsTestTask}}}
impl Recurrence {fn label(self)->Text{match self{Self::Once=>Text::JobsOnce,Self::Daily=>Text::JobsDaily,Self::Weekly=>Text::JobsWeekly}}}
impl Slot {
    fn label(self)->Text{match self{Self::Early=>Text::JobsEarly,Self::Late=>Text::JobsLate}}
    fn hour(self)->u32{match self{Self::Early=>9,Self::Late=>18}}
}
impl MissedPolicy{fn label(self)->Text{match self{Self::Skip=>Text::JobsSkip,Self::CatchUp=>Text::JobsCatchUp}}}
impl ContextMode{fn label(self)->Text{match self{Self::Snapshot=>Text::JobsSnapshot,Self::Live=>Text::JobsLive}}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Draft {template:JobTemplate,recurrence:Recurrence,slot:Slot,missed:MissedPolicy,context:ContextMode,paused:bool}
impl Draft {
    fn new(template:JobTemplate)->Self{Self{template,recurrence:Recurrence::Once,slot:Slot::Early,missed:MissedPolicy::Skip,context:ContextMode::Snapshot,paused:false}}
    // Relative offsets from a hypothetical midnight UTC. Never use wall time or
    // imply that dates are registered. Paused drafts have no preview occurrences.
    fn occurrences(self)->Vec<u32>{
        if self.paused{return Vec::new();}
        let hour=self.slot.hour();
        match self.recurrence{Recurrence::Once=>vec![hour],Recurrence::Daily=>(0..3).map(|d|d*24+hour).collect(),Recurrence::Weekly=>(0..3).map(|d|d*7*24+hour).collect()}
    }
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Preview {draft:Draft,offsets:Vec<u32>,reviewed:bool}
#[derive(Default)]
pub(crate) struct JobsState {pub revision:u64,view:JobsView,filter:JobFilter,detail:Option<JobExample>,draft:Option<Draft>,preview:Option<Preview>}
type Control=(&'static str,Text,JobCommand,bool);
type Line=(String,Option<JobCommand>);
impl JobsState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_preview();}
    pub fn dismiss_preview(&mut self){self.preview=None;}
    #[cfg(test)]
    pub fn has_draft(&self)->bool{self.draft.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.preview.as_ref().is_some_and(|p|p.reviewed)}
    fn visible(&self,j:JobExample)->bool{
        (match self.view{JobsView::Queue=>!j.terminal(),JobsView::History=>j.terminal(),JobsView::Schedule=>false})&&j.matches(self.filter)
    }
    fn valid_preview(&self)->bool{self.preview.as_ref().is_some_and(|p|Some(p.draft)==self.draft&&!p.draft.paused&&!p.offsets.is_empty())}
    pub fn allowed(&self,c:JobCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            JobCommand::View(v)=>v!=self.view||self.detail.is_some(),
            JobCommand::Filter(f)=>self.view!=JobsView::Schedule&&self.detail.is_none()&&f!=self.filter,
            JobCommand::Inspect(j)=>self.detail.is_none()&&self.visible(j),
            JobCommand::Back=>self.detail.is_some(),
            JobCommand::Template(t)=>self.view==JobsView::Schedule&&self.draft.map(|d|d.template)!=Some(t),
            JobCommand::Recurrence(r)=>self.view==JobsView::Schedule&&self.draft.is_some_and(|d|d.recurrence!=r),
            JobCommand::Slot(s)=>self.view==JobsView::Schedule&&self.draft.is_some_and(|d|d.slot!=s),
            JobCommand::Missed(m)=>self.view==JobsView::Schedule&&self.draft.is_some_and(|d|d.missed!=m),
            JobCommand::Context(m)=>self.view==JobsView::Schedule&&self.draft.is_some_and(|d|d.context!=m),
            JobCommand::TogglePause|JobCommand::Reset=>self.view==JobsView::Schedule&&self.draft.is_some(),
            JobCommand::Preview=>self.view==JobsView::Schedule&&self.draft.is_some_and(|d|!d.paused)&&!self.valid_preview(),
            JobCommand::Review=>self.view==JobsView::Schedule&&self.valid_preview()&&self.preview.as_ref().is_some_and(|p|!p.reviewed),
        }
    }
    pub fn apply(&mut self,c:JobCommand)->bool{
        if !self.allowed(c){return false;}
        match c{
            JobCommand::View(v)=>{self.view=v;self.detail=None;self.filter=JobFilter::All;self.dismiss_preview();}
            JobCommand::Filter(f)=>self.filter=f,
            JobCommand::Inspect(j)=>self.detail=Some(j),
            JobCommand::Back=>self.detail=None,
            JobCommand::Template(t)=>{self.draft=Some(Draft::new(t));self.dismiss_preview();}
            JobCommand::Recurrence(r)=>{if let Some(d)=self.draft.as_mut(){d.recurrence=r;}self.dismiss_preview();}
            JobCommand::Slot(s)=>{if let Some(d)=self.draft.as_mut(){d.slot=s;}self.dismiss_preview();}
            JobCommand::Missed(m)=>{if let Some(d)=self.draft.as_mut(){d.missed=m;}self.dismiss_preview();}
            JobCommand::Context(m)=>{if let Some(d)=self.draft.as_mut(){d.context=m;}self.dismiss_preview();}
            JobCommand::TogglePause=>{if let Some(d)=self.draft.as_mut(){d.paused=!d.paused;}self.dismiss_preview();}
            JobCommand::Preview=>{let Some(draft)=self.draft else{return false;};self.preview=Some(Preview{draft,offsets:draft.occurrences(),reviewed:false});}
            JobCommand::Review=>{let Some(p)=self.preview.as_mut() else{return false;};p.reviewed=true;}
            JobCommand::Reset=>{self.draft=None;self.dismiss_preview();}
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("jobs-queue",Text::JobsQueue,JobCommand::View(JobsView::Queue),self.view==JobsView::Queue),
            ("jobs-history",Text::JobsHistory,JobCommand::View(JobsView::History),self.view==JobsView::History),
            ("jobs-schedule",Text::JobsSchedule,JobCommand::View(JobsView::Schedule),self.view==JobsView::Schedule)];
        if self.view!=JobsView::Schedule{
            if self.detail.is_some(){out.push(("jobs-back",Text::SettingsBack,JobCommand::Back,false));}
            else{
                for (id,label,f) in [("jobs-all",Text::JobsAll,JobFilter::All),("jobs-wait",Text::JobsWaiting,JobFilter::Waiting),("jobs-running",Text::JobsRunning,JobFilter::Running),("jobs-attention",Text::JobsAttention,JobFilter::Attention),("jobs-finished",Text::JobsFinished,JobFilter::Finished)]{
                    if (self.view==JobsView::Queue&&f==JobFilter::Finished)||(self.view==JobsView::History&&matches!(f,JobFilter::Waiting|JobFilter::Running)){continue;}
                    out.push((id,label,JobCommand::Filter(f),self.filter==f));
                }
            }
        }else{
            for (id,t) in [("jobs-maint",JobTemplate::Maintenance),("jobs-review-task",JobTemplate::Review),("jobs-test",JobTemplate::Tests)]{out.push((id,t.label(),JobCommand::Template(t),self.draft.is_some_and(|d|d.template==t)));}
            if let Some(d)=self.draft{
                for (id,r) in [("jobs-once",Recurrence::Once),("jobs-daily",Recurrence::Daily),("jobs-weekly",Recurrence::Weekly)]{out.push((id,r.label(),JobCommand::Recurrence(r),d.recurrence==r));}
                for (id,s) in [("jobs-early",Slot::Early),("jobs-late",Slot::Late)]{out.push((id,s.label(),JobCommand::Slot(s),d.slot==s));}
                for (id,m) in [("jobs-skip",MissedPolicy::Skip),("jobs-catch",MissedPolicy::CatchUp)]{out.push((id,m.label(),JobCommand::Missed(m),d.missed==m));}
                for (id,m) in [("jobs-snapshot",ContextMode::Snapshot),("jobs-live",ContextMode::Live)]{out.push((id,m.label(),JobCommand::Context(m),d.context==m));}
                out.extend([("jobs-pause",if d.paused{Text::JobsResume}else{Text::JobsPause},JobCommand::TogglePause,d.paused),
                    ("jobs-preview",Text::JobsPreview,JobCommand::Preview,self.valid_preview()),
                    ("jobs-review",Text::JobsReview,JobCommand::Review,self.preview.as_ref().is_some_and(|p|p.reviewed)),
                    ("jobs-reset",Text::JobsReset,JobCommand::Reset,false)]);
            }
        }
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let mut rows=vec![(local(l,"Synthetic jobs only. No actual execution or scheduling.","Trabajos sintéticos. Sin ejecución ni programación real.").into(),None)];
        if self.view!=JobsView::Schedule{
            if let Some(j)=self.detail{
                rows.push((format!("{} · {} · {}",j.id(),l.text(j.template().label()),j.state(l)),None));
                rows.push((format!("{}: {}",local(l,"Actual owner / account / workspace / lease","Propietario / cuenta / workspace / lease reales"),l.text(Text::ContextUnknown)),None));
                rows.push((format!("{}: {}",local(l,"Actual time / usage / result","Tiempo / uso / resultado reales"),l.text(Text::ContextUnknown)),None));
                rows.push((local(l,"Read-only example; no cancel, retry or approval authority.","Ejemplo de solo lectura; sin autoridad de cancelación, reintento ni aprobación.").into(),None));
            }else{
                let visible:Vec<_>=JobExample::ALL.into_iter().filter(|j|self.visible(*j)).collect();
                rows.push((format!("{}: {}",local(l,"Matching examples","Ejemplos coincidentes"),visible.len()),None));
                for j in visible{rows.push((format!("{} · {} · {}",j.id(),l.text(j.template().label()),j.state(l)),Some(JobCommand::Inspect(j))));}
            }
        }else if let Some(d)=self.draft{
            rows.push((format!("{} · {} · {}",l.text(d.template.label()),l.text(d.recurrence.label()),l.text(d.slot.label())),None));
            rows.push((format!("{} · {}",l.text(d.missed.label()),l.text(d.context.label())),None));
            rows.push((format!("{}: {}",local(l,"Real owner / model / permissions / budgets / next run","Propietario / modelo / permisos / límites / próxima ejecución reales"),l.text(Text::ContextUnknown)),None));
            rows.push((local(l,"UTC example only; IANA timezones, DST and actual missed-run handling are not evaluated.","Solo ejemplo UTC; no se evalúan zonas IANA, DST ni recuperación real de ejecuciones vencidas.").into(),None));
            if d.paused{rows.push((local(l,"Draft paused locally; no occurrence preview.","Borrador pausado localmente; sin vista previa de ocurrencias.").into(),None));}
            if let Some(p)=self.preview.as_ref().filter(|_|self.valid_preview()){
                rows.push((local(l,"Hypothetical offsets from day 0 at 00:00 UTC, not real dates.","Desplazamientos hipotéticos desde el día 0 a las 00:00 UTC; no son fechas reales.").into(),None));
                for &h in &p.offsets{rows.push((format!("{} +{} · {:02}:00 UTC",local(l,"Day","Día"),h/24,h%24),None));}
                if p.reviewed{rows.push((local(l,"Preview reviewed locally. No schedule registered and no permission granted.","Vista previa revisada localmente. Sin programación registrada ni permisos concedidos.").into(),None));}
            }
        }else{rows.push((local(l,"Choose an example template to prepare a draft.","Elige una plantilla de ejemplo para preparar un borrador.").into(),None));}
        rows
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn draft()->JobsState{let mut s=JobsState::default();assert!(s.apply(JobCommand::View(JobsView::Schedule)));assert!(s.apply(JobCommand::Template(JobTemplate::Maintenance)));s}
    #[test]
    fn queue_and_history_are_disjoint_and_attention_is_scoped(){
        let mut s=JobsState::default();assert!(s.allowed(JobCommand::Inspect(JobExample::Queued)));assert!(!s.allowed(JobCommand::Inspect(JobExample::Succeeded)));
        assert!(s.apply(JobCommand::Filter(JobFilter::Attention)));assert!(s.allowed(JobCommand::Inspect(JobExample::Approval)));assert!(!s.allowed(JobCommand::Inspect(JobExample::Running)));
        assert!(s.apply(JobCommand::View(JobsView::History)));assert!(s.allowed(JobCommand::Inspect(JobExample::Succeeded)));assert!(!s.allowed(JobCommand::Inspect(JobExample::Queued)));
        assert!(s.apply(JobCommand::Filter(JobFilter::Attention)));assert!(s.allowed(JobCommand::Inspect(JobExample::Failed)));assert!(!s.allowed(JobCommand::Inspect(JobExample::Succeeded)));
    }
    #[test]
    fn preview_is_bounded_and_exact(){
        let mut s=draft();assert!(s.apply(JobCommand::Preview));assert_eq!(s.preview.as_ref().map(|p|p.offsets.clone()),Some(vec![9]));
        assert!(s.apply(JobCommand::Recurrence(Recurrence::Daily)));assert!(s.apply(JobCommand::Slot(Slot::Late)));assert!(s.apply(JobCommand::Preview));assert_eq!(s.preview.as_ref().map(|p|p.offsets.clone()),Some(vec![18,42,66]));
        assert!(s.apply(JobCommand::Recurrence(Recurrence::Weekly)));assert!(s.apply(JobCommand::Preview));assert_eq!(s.preview.as_ref().map(|p|p.offsets.clone()),Some(vec![18,186,354]));
    }
    #[test]
    fn review_requires_fresh_preview_and_pause_blocks_preview(){
        let mut s=draft();assert!(!s.apply(JobCommand::Review));assert!(s.apply(JobCommand::Preview));assert!(s.apply(JobCommand::Review));assert!(!s.apply(JobCommand::Review));
        assert!(s.apply(JobCommand::TogglePause));assert!(s.preview.is_none());assert!(!s.apply(JobCommand::Preview));assert!(!s.apply(JobCommand::Review));
        assert!(s.apply(JobCommand::TogglePause));assert!(s.apply(JobCommand::Preview));assert!(!s.reviewed());assert!(s.apply(JobCommand::Review));
        assert!(s.apply(JobCommand::Missed(MissedPolicy::CatchUp)));assert!(!s.reviewed());assert!(!s.apply(JobCommand::Review));
    }
    #[test]
    fn draft_change_and_reset_revoke_review(){
        let mut s=draft();assert!(s.apply(JobCommand::Context(ContextMode::Live)));assert!(s.apply(JobCommand::Preview));assert!(s.apply(JobCommand::Review));
        assert!(s.apply(JobCommand::Template(JobTemplate::Tests)));assert!(s.preview.is_none());assert_eq!(s.draft.map(|d|d.context),Some(ContextMode::Snapshot));
        assert!(s.apply(JobCommand::Reset));assert!(s.draft.is_none());assert!(!s.apply(JobCommand::Preview));
    }
    #[test]
    fn leaving_view_and_refresh_never_preserve_review(){
        let mut s=draft();assert!(s.apply(JobCommand::Preview));assert!(s.apply(JobCommand::Review));
        assert!(s.apply(JobCommand::View(JobsView::Queue)));assert!(s.preview.is_none());assert!(s.draft.is_some());
        assert!(s.apply(JobCommand::View(JobsView::Schedule)));assert!(s.apply(JobCommand::Preview));s.enter();assert!(s.preview.is_none());
    }
    #[test]
    fn saturated_revision_fails_closed(){
        let mut s=draft();s.revision=u64::MAX;assert!(!s.apply(JobCommand::Preview));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
