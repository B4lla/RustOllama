//! Offline provider/account projection. Fixed synthetic IDs, no authentication,
//! discovery, provider negotiation, usage, transfer, session creation or execution.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ProvidersView {#[default] Accounts,Capabilities,Usage,Session}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ProviderExample {#[default] Local,Codex,Claude}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum AccountExample {Personal,Work}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum CapabilityExample {Chat,Agent,Image,Effort,Tools,Subagents,Compaction,Resume,Fork,Usage,Limits,Cost,Permissions}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ProviderModelExample {provider:ProviderExample,alternate:bool}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ProviderEffortExample {model:ProviderModelExample,alternate:bool}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum SessionKind {#[default] New,Handoff}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ProviderCommand {
    View(ProvidersView),Provider(ProviderExample),Account(AccountExample),Capability(CapabilityExample),Back,
    Model(ProviderModelExample),Effort(Option<ProviderEffortExample>),Kind(SessionKind),InspectSummary,Preview,Review,Reset,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl ProviderExample {
    const ALL:[Self;3]=[Self::Local,Self::Codex,Self::Claude];
    fn label(self)->Text{match self{Self::Local=>Text::ProvidersLocal,Self::Codex=>Text::ProvidersCodex,Self::Claude=>Text::ProvidersClaude}}
    fn id(self)->&'static str{match self{Self::Local=>"fixture-local",Self::Codex=>"fixture-codex",Self::Claude=>"fixture-claude"}}
    fn requires_account(self)->bool{self!=Self::Local}
    fn requirement(self,l:Locale)->&'static str{match self{
        Self::Local=>local(l,"Inference adapter candidate; local harness only if separately validated.","Candidato de inferencia; harness local solo si se valida por separado."),
        Self::Codex=>local(l,"Agent adapter candidate: official pinned App Server and permitted private subscription flow required.","Candidato de agente: App Server oficial fijado y flujo privado de suscripción permitido."),
        Self::Claude=>local(l,"Agent adapter candidate: subscription integration requires authorized modality; no paid API or unofficial authentication.","Candidato de agente: integración por suscripción requiere modalidad autorizada; sin API facturable ni autenticación no oficial.")}}
}
impl AccountExample {
    fn label(self)->Text{match self{Self::Personal=>Text::ProvidersPersonal,Self::Work=>Text::ProvidersWork}}
    fn id(self)->&'static str{match self{Self::Personal=>"personal",Self::Work=>"work"}}
}
impl ProviderModelExample {
    pub fn new(provider:ProviderExample,alternate:bool)->Self{Self{provider,alternate}}
    fn label(self)->Text{if self.alternate{Text::ProvidersModelB}else{Text::ProvidersModelA}}
    fn id(self)->String{format!("{}-model-{}",self.provider.id(),if self.alternate{"b"}else{"a"})}
    fn effort(self,alternate:bool)->Option<ProviderEffortExample>{
        // Fixture mapping only. Local and model B have no explicit example effort.
        (self.provider.requires_account()&&!self.alternate).then_some(ProviderEffortExample{model:self,alternate})
    }
}
impl ProviderEffortExample {
    fn label(self)->Text{if self.alternate{Text::ProvidersEffortB}else{Text::ProvidersEffortA}}
    fn id(self)->String{format!("{}-effort-{}",self.model.id(),if self.alternate{"b"}else{"a"})}
}
impl CapabilityExample {
    const ALL:[Self;13]=[Self::Chat,Self::Agent,Self::Image,Self::Effort,Self::Tools,Self::Subagents,Self::Compaction,Self::Resume,Self::Fork,Self::Usage,Self::Limits,Self::Cost,Self::Permissions];
    fn name(self,l:Locale)->&'static str{match self{
        Self::Chat=>local(l,"Chat","Chat"),Self::Agent=>local(l,"Native agent","Agente nativo"),
        Self::Image=>local(l,"Image input","Entrada de imagen"),Self::Effort=>local(l,"Native effort IDs","IDs de esfuerzo nativos"),
        Self::Tools=>local(l,"Tool toggles","Activación de herramientas"),Self::Subagents=>local(l,"Native subagents","Subagentes nativos"),
        Self::Compaction=>local(l,"Context compaction","Compactación de contexto"),Self::Resume=>local(l,"Resume","Reanudación"),
        Self::Fork=>local(l,"Fork","Bifurcación"),Self::Usage=>local(l,"Token usage","Uso de tokens"),
        Self::Limits=>local(l,"Rate windows / reset","Ventanas de cuota / reset"),Self::Cost=>local(l,"Cost / currency","Coste / moneda"),
        Self::Permissions=>local(l,"Permission events","Eventos de permisos")}}
    fn example(self,p:ProviderExample)->ExampleStatus{
        // Demonstrates three-state rendering, not real provider support.
        match (p,self){
            (_,Self::Chat)=>ExampleStatus::Supported,
            (ProviderExample::Local,Self::Agent|Self::Subagents|Self::Limits)=>ExampleStatus::Unsupported,
            (ProviderExample::Codex|ProviderExample::Claude,Self::Agent)=>ExampleStatus::Supported,
            _=>ExampleStatus::Unknown,
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum ExampleStatus {Supported,Unsupported,Unknown}
impl ExampleStatus {fn name(self,l:Locale)->&'static str{match self{Self::Supported=>local(l,"Supported in fixture","Soportado en ejemplo"),Self::Unsupported=>local(l,"Unsupported in fixture","No soportado en ejemplo"),Self::Unknown=>local(l,"Unknown","Desconocido")}}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Draft {provider:ProviderExample,account:Option<AccountExample>,model:Option<ProviderModelExample>,effort:Option<ProviderEffortExample>,kind:SessionKind}
impl Draft {
    fn new(provider:ProviderExample)->Self{Self{provider,account:None,model:None,effort:None,kind:SessionKind::New}}
    fn valid(self)->bool{
        self.account.is_some()==self.provider.requires_account()&&self.model.is_some_and(|m|m.provider==self.provider)
            &&self.effort.map_or(true,|e|Some(e.model)==self.model&&e.model.effort(e.alternate)==Some(e))
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Preview {draft:Draft,reviewed:bool}
#[derive(Default)]
pub(crate) struct ProvidersState {
    pub revision:u64,view:ProvidersView,provider:ProviderExample,detail:Option<CapabilityExample>,draft:Option<Draft>,
    summary_inspected:bool,preview:Option<Preview>,
}
type Control=(&'static str,Text,ProviderCommand,bool);
type Line=(String,Option<ProviderCommand>);
impl ProvidersState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_preview();}
    pub fn dismiss_preview(&mut self){self.preview=None;self.summary_inspected=false;}
    #[cfg(test)]
    pub fn has_draft(&self)->bool{self.draft.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.preview.is_some_and(|p|p.reviewed)}
    fn ready(&self)->bool{self.draft.is_some_and(|d|d.valid()&&(d.kind!=SessionKind::Handoff||self.summary_inspected))}
    fn valid_preview(&self)->bool{self.ready()&&self.preview.is_some_and(|p|Some(p.draft)==self.draft)}
    pub fn allowed(&self,c:ProviderCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            ProviderCommand::View(v)=>v!=self.view||self.detail.is_some(),
            ProviderCommand::Provider(p)=>if self.view==ProvidersView::Session{self.draft.map(|d|d.provider)!=Some(p)}else{self.detail.is_none()&&p!=self.provider},
            ProviderCommand::Account(a)=>self.view==ProvidersView::Session&&self.draft.is_some_and(|d|d.provider.requires_account()&&d.account!=Some(a)),
            ProviderCommand::Capability(_)=>self.view==ProvidersView::Capabilities&&self.detail.is_none(),
            ProviderCommand::Back=>self.detail.is_some(),
            ProviderCommand::Model(m)=>self.view==ProvidersView::Session&&self.draft.is_some_and(|d|m.provider==d.provider&&(!d.provider.requires_account()||d.account.is_some())&&d.model!=Some(m)),
            ProviderCommand::Effort(e)=>self.view==ProvidersView::Session&&self.draft.is_some_and(|d|d.model.is_some()&&d.effort!=e&&e.map_or(true,|e|Some(e.model)==d.model&&e.model.effort(e.alternate)==Some(e))),
            ProviderCommand::Kind(k)=>self.view==ProvidersView::Session&&self.draft.is_some_and(|d|d.kind!=k),
            ProviderCommand::InspectSummary=>self.view==ProvidersView::Session&&self.draft.is_some_and(|d|d.valid()&&d.kind==SessionKind::Handoff)&&!self.summary_inspected,
            ProviderCommand::Preview=>self.view==ProvidersView::Session&&self.ready()&&!self.valid_preview(),
            ProviderCommand::Review=>self.view==ProvidersView::Session&&self.valid_preview()&&self.preview.is_some_and(|p|!p.reviewed),
            ProviderCommand::Reset=>self.view==ProvidersView::Session&&self.draft.is_some(),
        }
    }
    pub fn apply(&mut self,c:ProviderCommand)->bool{
        if !self.allowed(c){return false;}
        match c{
            ProviderCommand::View(v)=>{self.view=v;self.detail=None;self.dismiss_preview();}
            ProviderCommand::Provider(p)=>if self.view==ProvidersView::Session{self.draft=Some(Draft::new(p));self.dismiss_preview();}else{self.provider=p;},
            ProviderCommand::Account(a)=>{if let Some(d)=self.draft.as_mut(){d.account=Some(a);d.model=None;d.effort=None;}self.dismiss_preview();}
            ProviderCommand::Capability(c)=>self.detail=Some(c),
            ProviderCommand::Back=>self.detail=None,
            ProviderCommand::Model(m)=>{if let Some(d)=self.draft.as_mut(){d.model=Some(m);d.effort=None;}self.dismiss_preview();}
            ProviderCommand::Effort(e)=>{if let Some(d)=self.draft.as_mut(){d.effort=e;}self.dismiss_preview();}
            ProviderCommand::Kind(k)=>{if let Some(d)=self.draft.as_mut(){d.kind=k;}self.dismiss_preview();}
            ProviderCommand::InspectSummary=>self.summary_inspected=true,
            ProviderCommand::Preview=>{let Some(draft)=self.draft else{return false;};self.preview=Some(Preview{draft,reviewed:false});}
            ProviderCommand::Review=>{let Some(p)=self.preview.as_mut() else{return false;};p.reviewed=true;}
            ProviderCommand::Reset=>{self.draft=None;self.dismiss_preview();}
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("providers-accounts",Text::ProvidersAccounts,ProviderCommand::View(ProvidersView::Accounts),self.view==ProvidersView::Accounts),
            ("providers-capabilities",Text::ProvidersCapabilities,ProviderCommand::View(ProvidersView::Capabilities),self.view==ProvidersView::Capabilities),
            ("providers-usage",Text::ProvidersUsage,ProviderCommand::View(ProvidersView::Usage),self.view==ProvidersView::Usage),
            ("providers-session",Text::ProvidersSession,ProviderCommand::View(ProvidersView::Session),self.view==ProvidersView::Session)];
        if self.detail.is_some(){out.push(("providers-back",Text::SettingsBack,ProviderCommand::Back,false));return out;}
        for (id,p) in [("providers-local",ProviderExample::Local),("providers-codex",ProviderExample::Codex),("providers-claude",ProviderExample::Claude)]{
            out.push((id,p.label(),ProviderCommand::Provider(p),if self.view==ProvidersView::Session{self.draft.is_some_and(|d|d.provider==p)}else{self.provider==p}));
        }
        if self.view==ProvidersView::Session{
            if let Some(d)=self.draft{
                if d.provider.requires_account(){
                    for (id,a) in [("providers-personal",AccountExample::Personal),("providers-work",AccountExample::Work)]{out.push((id,a.label(),ProviderCommand::Account(a),d.account==Some(a)));}
                }
                if !d.provider.requires_account()||d.account.is_some(){
                    for (id,alt) in [("providers-model-a",false),("providers-model-b",true)]{let m=ProviderModelExample::new(d.provider,alt);out.push((id,m.label(),ProviderCommand::Model(m),d.model==Some(m)));}
                }
                if let Some(m)=d.model{
                    out.push(("providers-effort-default",Text::ProvidersDefault,ProviderCommand::Effort(None),d.effort.is_none()));
                    for (id,alt) in [("providers-effort-a",false),("providers-effort-b",true)]{if let Some(e)=m.effort(alt){out.push((id,e.label(),ProviderCommand::Effort(Some(e)),d.effort==Some(e)));}}
                }
                for (id,k,label) in [("providers-new",SessionKind::New,Text::ProvidersNew),("providers-handoff",SessionKind::Handoff,Text::ProvidersHandoff)]{out.push((id,label,ProviderCommand::Kind(k),d.kind==k));}
                if d.kind==SessionKind::Handoff{out.push(("providers-summary",Text::ProvidersInspectSummary,ProviderCommand::InspectSummary,self.summary_inspected));}
                out.extend([("providers-preview",Text::ProvidersPreview,ProviderCommand::Preview,self.valid_preview()),("providers-review",Text::ProvidersReview,ProviderCommand::Review,self.preview.is_some_and(|p|p.reviewed)),("providers-reset",Text::ProvidersReset,ProviderCommand::Reset,false)]);
            }
        }
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let unknown=local(l,"Unknown / not verified","Desconocido / no verificado");
        let mut rows=vec![(local(l,"Synthetic providers and accounts only. No login, discovery or execution.","Proveedores y perfiles sintéticos. Sin login, descubrimiento ni ejecución.").into(),None)];
        match self.view{
            ProvidersView::Accounts=>{
                rows.push((format!("{} · {}",l.text(self.provider.label()),self.provider.id()),None));
                rows.push((self.provider.requirement(l).into(),None));
                if self.provider.requires_account(){for a in [AccountExample::Personal,AccountExample::Work]{
                    rows.push((format!("{} · {}-{} · {unknown}",l.text(a.label()),self.provider.id(),a.id()),None));
                }}else{rows.push((local(l,"Local fixture has no external account.","El ejemplo local no tiene cuenta externa.").into(),None));}
                rows.push((format!("{}: {unknown}",local(l,"Real identity / entitlement / scope / expiry / revocation","Identidad / acceso / ámbito / caducidad / revocación reales")),None));
                rows.push((local(l,"No credential input, vault access, login/logout or account rotation.","Sin entrada de credenciales, acceso al vault, login/logout ni rotación de cuentas.").into(),None));
            }
            ProvidersView::Capabilities=>{
                rows.push((format!("{} · {}: {unknown}",l.text(self.provider.label()),local(l,"Negotiated version","Versión negociada")),None));
                if let Some(c)=self.detail{rows.push((format!("{} · {}",c.name(l),c.example(self.provider).name(l)),None));rows.push((format!("{}: {unknown}",local(l,"Effective support / schema / freshness / entitlement","Soporte efectivo / esquema / vigencia / acceso")),None));}
                else{for c in CapabilityExample::ALL{rows.push((format!("{} · {}",c.name(l),c.example(self.provider).name(l)),Some(ProviderCommand::Capability(c))));}}
                rows.push((local(l,"Three-state fixture demonstration; all real capabilities remain unknown. No private reasoning is exposed.","Demostración sintética de tres estados; todas las capacidades reales siguen desconocidas. No se expone razonamiento privado.").into(),None));
            }
            ProvidersView::Usage=>{
                rows.push((l.text(self.provider.label()).into(),None));
                for field in [local(l,"Input / output / cache / total tokens","Tokens entrada / salida / caché / total"),local(l,"Subscription buckets / units / window / reset","Cuotas de suscripción / unidades / ventana / reset"),local(l,"Official source / timestamp / account","Fuente oficial / fecha / cuenta"),local(l,"Actual API cost / currency / usage","Coste API / moneda / uso reales")]{rows.push((format!("{field}: {unknown}"),None));}
                rows.push((local(l,"A2: 0 EUR/month additional API budget, paid API and uncertain extra cost blocked. No paid fallback, credit purchase or quota circumvention.","A2: 0 EUR/mes de presupuesto API adicional; API facturable y coste extra incierto bloqueados. Sin fallback de pago, compra de créditos ni elusión de cuotas.").into(),None));
                rows.push((local(l,"Subscription limits and API charges are separate; no inferred balance or aggregation across accounts.","Cuotas de suscripción y cargos API separados; sin saldo inferido ni agregación entre cuentas.").into(),None));
            }
            ProvidersView::Session=>if let Some(d)=self.draft{
                rows.push((format!("{} · {}",l.text(d.provider.label()),d.provider.id()),None));
                rows.push((d.provider.requirement(l).into(),None));
                if d.provider.requires_account(){rows.push((format!("{}: {}",local(l,"Requested fixture account","Cuenta de ejemplo solicitada"),d.account.map(|a|format!("{}-{}",d.provider.id(),a.id())).unwrap_or_else(||unknown.into())),None));}
                rows.push((format!("{}: {}",local(l,"Requested fixture model","Modelo de ejemplo solicitado"),d.model.map(ProviderModelExample::id).unwrap_or_else(||unknown.into())),None));
                rows.push((format!("{}: {}",local(l,"Requested effort","Esfuerzo solicitado"),d.effort.map(ProviderEffortExample::id).unwrap_or_else(||l.text(Text::ProvidersDefault).into())),None));
                rows.push((if d.kind==SessionKind::New{local(l,"New thread requested; no existing session modified.","Nuevo hilo solicitado; ninguna sesión existente modificada.")}else{local(l,"Handoff requests a new segment, never reuse remote thread/KV or transfer history implicitly.","Traspaso solicita un segmento nuevo, nunca reutilizar thread/KV remoto ni transferir historial implícitamente.")}.into(),None));
                if d.kind==SessionKind::Handoff{
                    rows.push((local(l,"Fixed scope: synthetic summary descriptor only; no real messages, files, secrets or payload.","Ámbito fijo: solo descriptor de resumen sintético; sin mensajes, archivos, secretos ni payload reales.").into(),None));
                    if self.summary_inspected{rows.push((local(l,"Summary scope inspected locally, not approved for transfer.","Ámbito del resumen inspeccionado localmente, no autorizado para transferencia.").into(),None));}
                }
                if !self.ready(){rows.push((local(l,"Complete the fixture request and inspect handoff scope if selected.","Completa la solicitud de ejemplo e inspecciona el ámbito de traspaso si se selecciona.").into(),None));}
                rows.push((local(l,"A2: paid/uncertain-cost execution blocked. Actual provider availability, entitlement and native IDs unverified.","A2: ejecución facturable o de coste incierto bloqueada. Disponibilidad, acceso e IDs nativos reales no verificados.").into(),None));
                if let Some(p)=self.preview.filter(|_|self.valid_preview()){
                    rows.push((local(l,"Offline preview only; not bound to an authenticated account or live run.","Vista previa offline; no vinculada a cuenta autenticada ni run real.").into(),None));
                    if p.reviewed{rows.push((local(l,"Reviewed locally; no session, dispatch, context transfer or permission.","Revisado localmente; sin sesión, despacho, transferencia de contexto ni permiso.").into(),None));}
                }
            }else{rows.push((local(l,"Choose a fixture provider to prepare a new request.","Elige un proveedor de ejemplo para preparar una solicitud nueva.").into(),None));},
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn session(p:ProviderExample)->ProvidersState{let mut s=ProvidersState::default();assert!(s.apply(ProviderCommand::View(ProvidersView::Session)));assert!(s.apply(ProviderCommand::Provider(p)));s}
    fn select(s:&mut ProvidersState,p:ProviderExample){if p.requires_account(){assert!(s.apply(ProviderCommand::Account(AccountExample::Personal)));}assert!(s.apply(ProviderCommand::Model(ProviderModelExample::new(p,false))));}
    #[test]
    fn external_profile_required_and_local_account_rejected(){
        let mut s=session(ProviderExample::Codex);assert!(!s.apply(ProviderCommand::Model(ProviderModelExample::new(ProviderExample::Codex,false))));assert!(!s.apply(ProviderCommand::Preview));select(&mut s,ProviderExample::Codex);assert!(s.apply(ProviderCommand::Preview));
        let mut s=session(ProviderExample::Local);assert!(!s.apply(ProviderCommand::Account(AccountExample::Work)));select(&mut s,ProviderExample::Local);assert!(s.apply(ProviderCommand::Preview));
    }
    #[test]
    fn model_and_effort_scope_is_exact(){
        let mut s=session(ProviderExample::Codex);select(&mut s,ProviderExample::Codex);
        let other=ProviderModelExample::new(ProviderExample::Claude,false);assert!(!s.apply(ProviderCommand::Model(other)));assert!(!s.apply(ProviderCommand::Effort(other.effort(false))));
        let m=ProviderModelExample::new(ProviderExample::Codex,false);assert!(s.apply(ProviderCommand::Effort(m.effort(false))));assert!(s.apply(ProviderCommand::Model(ProviderModelExample::new(ProviderExample::Codex,true))));assert!(s.draft.is_some_and(|d|d.effort.is_none()));assert!(!s.apply(ProviderCommand::Effort(m.effort(true))));
    }
    #[test]
    fn account_and_provider_switch_clear_dependent_choices(){
        let mut s=session(ProviderExample::Codex);select(&mut s,ProviderExample::Codex);assert!(s.apply(ProviderCommand::Preview));assert!(s.apply(ProviderCommand::Review));
        assert!(s.apply(ProviderCommand::Account(AccountExample::Work)));assert!(s.draft.is_some_and(|d|d.model.is_none()&&d.effort.is_none()));assert!(!s.reviewed());assert!(!s.apply(ProviderCommand::Preview));
        assert!(s.apply(ProviderCommand::Provider(ProviderExample::Claude)));assert_eq!(s.draft,Some(Draft::new(ProviderExample::Claude)));assert!(!s.apply(ProviderCommand::Review));
    }
    #[test]
    fn handoff_requires_scope_review_and_never_grants_transfer(){
        let mut s=session(ProviderExample::Claude);select(&mut s,ProviderExample::Claude);assert!(s.apply(ProviderCommand::Kind(SessionKind::Handoff)));assert!(!s.apply(ProviderCommand::Preview));
        assert!(s.apply(ProviderCommand::InspectSummary));assert!(s.apply(ProviderCommand::Preview));assert!(s.apply(ProviderCommand::Review));assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("no session, dispatch, context transfer or permission")));
        assert!(s.apply(ProviderCommand::Model(ProviderModelExample::new(ProviderExample::Claude,true))));assert!(!s.summary_inspected);assert!(!s.apply(ProviderCommand::Preview));
    }
    #[test]
    fn capabilities_are_examples_with_unknown_effective_support(){
        let mut s=ProvidersState::default();assert!(s.apply(ProviderCommand::View(ProvidersView::Capabilities)));assert!(s.apply(ProviderCommand::Capability(CapabilityExample::Agent)));
        let rows=s.lines(Locale::En);assert!(rows.iter().any(|(t,_)|t.contains("Unsupported in fixture")));assert!(rows.iter().any(|(t,_)|t.contains("Effective support")));
        assert!(!s.apply(ProviderCommand::Provider(ProviderExample::Codex)));assert!(s.apply(ProviderCommand::Back));assert!(s.apply(ProviderCommand::Provider(ProviderExample::Codex)));assert!(s.apply(ProviderCommand::Capability(CapabilityExample::Agent)));assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("Supported in fixture")));
    }
    #[test]
    fn usage_has_no_inferred_balance_and_a2_is_explicit(){
        let mut s=ProvidersState::default();assert!(s.apply(ProviderCommand::View(ProvidersView::Usage)));assert!(s.apply(ProviderCommand::Provider(ProviderExample::Claude)));let rows=s.lines(Locale::En);assert!(rows.iter().any(|(t,_)|t.contains("0 EUR/month")));assert!(rows.iter().any(|(t,_)|t.contains("no inferred balance")));assert!(!s.apply(ProviderCommand::Account(AccountExample::Personal)));assert!(!s.apply(ProviderCommand::Preview));
    }
    #[test]
    fn navigation_refresh_and_reset_invalidate_preview(){
        let mut s=session(ProviderExample::Local);select(&mut s,ProviderExample::Local);assert!(s.apply(ProviderCommand::Preview));assert!(s.apply(ProviderCommand::Review));s.enter();assert!(!s.reviewed());assert!(s.has_draft());assert!(s.apply(ProviderCommand::Preview));assert!(s.apply(ProviderCommand::View(ProvidersView::Accounts)));assert!(!s.valid_preview());assert!(s.apply(ProviderCommand::View(ProvidersView::Session)));assert!(s.apply(ProviderCommand::Reset));assert!(!s.has_draft());
    }
    #[test]
    fn exhausted_revision_fails_closed(){
        let mut s=session(ProviderExample::Local);s.revision=u64::MAX;assert!(!s.apply(ProviderCommand::Reset));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
