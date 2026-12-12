//! Offline native browser chrome, fixed page descriptors and policy review.
//! No URLs are parsed or opened; no network, WebView, DOM, filesystem or permissions.
use crate::{Locale,Text};

const MAX_TABS:usize=4;
const MAX_HISTORY:usize=8;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum BrowserView {#[default] Pages,Inspect,Policy}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct BrowserTabId(u64);
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
enum PageKind {Web,Preview}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum PageExample {WebHome,WebArticle,WebRestricted,LocalHome,LocalRoute,LocalUnavailable}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum WebPolicyKind {Human,Agent,Models,Cloud,Lan,Camera,Download,Upload,OAuth,Automation}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum BrowserCommand {
    View(BrowserView),OpenWeb,OpenLocal,Select(BrowserTabId),Close,Back,Forward,Reload,
    Navigate(PageExample),Policy(WebPolicyKind),PolicyBack,Review,ResetReview,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl PageExample {
    fn kind(self)->PageKind{match self{Self::WebHome|Self::WebArticle|Self::WebRestricted=>PageKind::Web,_=>PageKind::Preview}}
    fn label(self)->Text{match self{Self::WebHome=>Text::BrowserWebHome,Self::WebArticle=>Text::BrowserWebArticle,Self::WebRestricted=>Text::BrowserWebRestricted,Self::LocalHome=>Text::BrowserLocalHome,Self::LocalRoute=>Text::BrowserLocalRoute,Self::LocalUnavailable=>Text::BrowserLocalUnavailable}}
    fn id(self)->&'static str{match self{Self::WebHome=>"fixture-web-home",Self::WebArticle=>"fixture-web-article",Self::WebRestricted=>"fixture-web-restricted",Self::LocalHome=>"fixture-preview-home",Self::LocalRoute=>"fixture-preview-route",Self::LocalUnavailable=>"fixture-preview-unavailable"}}
    fn address(self)->&'static str{match self{
        Self::WebHome=>"https://docs.example.invalid/",
        Self::WebArticle=>"https://docs.example.invalid/article",
        Self::WebRestricted=>"blocked fixture descriptor (no address)",
        Self::LocalHome=>"loopback preview descriptor /",
        Self::LocalRoute=>"loopback preview descriptor /demo",
        Self::LocalUnavailable=>"unverified loopback preview descriptor",
    }}
    fn available(self)->bool{!matches!(self,Self::WebRestricted|Self::LocalUnavailable)}
    fn candidates(self)->[Self;3]{match self.kind(){PageKind::Web=>[Self::WebHome,Self::WebArticle,Self::WebRestricted],PageKind::Preview=>[Self::LocalHome,Self::LocalRoute,Self::LocalUnavailable]}}
    fn body(self,l:Locale)->&'static str{match self{
        Self::WebHome=>local(l,"Fixed example documentation. The origin is deliberately invalid.","Documentación fija de ejemplo. El origen es deliberadamente inválido."),
        Self::WebArticle=>local(l,"Fixed example article. Page text is untrusted data, never tool authority.","Artículo fijo de ejemplo. El texto de página es dato no confiable, nunca autoridad de herramientas."),
        Self::LocalHome=>local(l,"Fixed project preview. No registered process or listening port.","Preview fijo de proyecto. Sin proceso registrado ni puerto en escucha."),
        Self::LocalRoute=>local(l,"Fixed route within the same preview descriptor; no server or publication.","Ruta fija dentro del mismo descriptor preview; sin servidor ni publicación."),
        _=>local(l,"This example cannot be opened.","Este ejemplo no puede abrirse."),
    }}
    fn blocked(self,l:Locale)->&'static str{match self{
        Self::WebRestricted=>local(l,"Blocked example: remote fetch cannot access private, loopback or metadata destinations.","Ejemplo bloqueado: fetch remoto no puede acceder a destinos privados, loopback ni metadata."),
        Self::LocalUnavailable=>local(l,"Blocked example: workspace process and loopback port not verified.","Ejemplo bloqueado: proceso del workspace y puerto loopback no verificados."),
        _=>local(l,"No connection attempted.","No se intenta conexión."),
    }}
}
impl WebPolicyKind {
    const ALL:[Self;10]=[Self::Human,Self::Agent,Self::Models,Self::Cloud,Self::Lan,Self::Camera,Self::Download,Self::Upload,Self::OAuth,Self::Automation];
    fn label(self)->Text{match self{Self::Human=>Text::BrowserHuman,Self::Agent=>Text::BrowserAgent,Self::Models=>Text::BrowserModels,Self::Cloud=>Text::BrowserCloud,Self::Lan=>Text::BrowserLan,Self::Camera=>Text::BrowserCamera,Self::Download=>Text::BrowserDownload,Self::Upload=>Text::BrowserUpload,Self::OAuth=>Text::BrowserOAuth,Self::Automation=>Text::BrowserAutomation}}
    fn requirement(self,l:Locale)->&'static str{match self{
        Self::Human=>local(l,"Separate human toggle, isolated workspace profile, no privileged bridge.","Toggle humano separado, perfil aislado por workspace, sin bridge privilegiado."),
        Self::Agent=>local(l,"Default deny; separate tool scope, HTTPS by default, DNS/socket validation and each redirect rechecked.","Deny por defecto; ámbito de herramienta separado, HTTPS por defecto, validación DNS/socket y de cada redirect."),
        Self::Models=>local(l,"Separate model download scope, source, artifact and storage checks.","Ámbito de descarga de modelos separado, comprobaciones de origen, artefacto y almacenamiento."),
        Self::Cloud=>local(l,"Separate official provider consent, approved account and A2 cost policy.","Consentimiento oficial de proveedor separado, cuenta aprobada y política de coste A2."),
        Self::Lan=>local(l,"Separate worker scope and authenticated route; remote fetch cannot inherit LAN access.","Ámbito de worker separado y ruta autenticada; fetch remoto no hereda acceso LAN."),
        Self::Camera=>local(l,"Deny/ask explicitly; no grant inferred from browsing.","Deny/ask explícito; no se deduce permiso al navegar."),
        Self::Download=>local(l,"Explicit destination and controlled size, content and storage.","Destino explícito y tamaño, contenido y almacenamiento controlados."),
        Self::Upload=>local(l,"Explicit approval for sensitive files/forms and exact destination.","Aprobación explícita de archivos/formularios sensibles y destino exacto."),
        Self::OAuth=>local(l,"Official system-browser flow when required; no copied cookies or tokens.","Flujo oficial en navegador del sistema cuando proceda; sin cookies ni tokens copiados."),
        Self::Automation=>local(l,"Isolated automation profile; no human cookies or privileged IPC.","Perfil de automatización aislado; sin cookies humanas ni IPC privilegiado."),
    }}
}
#[derive(Debug,Clone,PartialEq,Eq)]
struct Tab {id:BrowserTabId,kind:PageKind,history:Vec<PageExample>,index:usize}
impl Tab {
    fn page(&self)->PageExample{self.history[self.index]}
    fn can_navigate(&self,p:PageExample)->bool{p.kind()==self.kind&&p.available()&&p!=self.page()}
    fn navigate(&mut self,p:PageExample)->bool{
        if !self.can_navigate(p){return false;}
        self.history.truncate(self.index+1);
        if self.history.len()==MAX_HISTORY{self.history.remove(0);}
        self.history.push(p);self.index=self.history.len()-1;true
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum ReviewTarget {Page(BrowserTabId,PageExample),Policy(WebPolicyKind)}
#[derive(Default)]
pub(crate) struct BrowserState {
    pub revision:u64,view:BrowserView,tabs:Vec<Tab>,active:Option<BrowserTabId>,next_id:u64,
    policy:Option<WebPolicyKind>,review:Option<ReviewTarget>,
}
type Control=(&'static str,Text,BrowserCommand,bool);
type Line=(String,Option<BrowserCommand>);
impl BrowserState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_review();}
    pub fn dismiss_review(&mut self){self.review=None;}
    #[cfg(test)]
    pub fn tab_count(&self)->usize{self.tabs.len()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.target().is_some()&&self.target()==self.review}
    fn active_tab(&self)->Option<&Tab>{self.active.and_then(|id|self.tabs.iter().find(|t|t.id==id))}
    fn active_mut(&mut self)->Option<&mut Tab>{let id=self.active?;self.tabs.iter_mut().find(|t|t.id==id)}
    fn target(&self)->Option<ReviewTarget>{match self.view{
        BrowserView::Pages=>None,
        BrowserView::Inspect=>self.active_tab().map(|t|ReviewTarget::Page(t.id,t.page())),
        BrowserView::Policy=>self.policy.map(ReviewTarget::Policy),
    }}
    fn can_open(&self)->bool{self.view==BrowserView::Pages&&self.tabs.len()<MAX_TABS&&self.next_id<u64::MAX}
    pub fn allowed(&self,c:BrowserCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            BrowserCommand::View(v)=>v!=self.view,
            BrowserCommand::OpenWeb|BrowserCommand::OpenLocal=>self.can_open(),
            BrowserCommand::Select(id)=>self.view==BrowserView::Pages&&self.active!=Some(id)&&self.tabs.iter().any(|t|t.id==id),
            BrowserCommand::Close|BrowserCommand::Reload=>self.view==BrowserView::Pages&&self.active_tab().is_some(),
            BrowserCommand::Back=>self.view==BrowserView::Pages&&self.active_tab().is_some_and(|t|t.index>0),
            BrowserCommand::Forward=>self.view==BrowserView::Pages&&self.active_tab().is_some_and(|t|t.index+1<t.history.len()),
            BrowserCommand::Navigate(p)=>self.view==BrowserView::Pages&&self.active_tab().is_some_and(|t|t.can_navigate(p)),
            BrowserCommand::Policy(_)=>self.view==BrowserView::Policy&&self.policy.is_none(),
            BrowserCommand::PolicyBack=>self.view==BrowserView::Policy&&self.policy.is_some(),
            BrowserCommand::Review=>self.target().is_some()&&self.target()!=self.review,
            BrowserCommand::ResetReview=>self.target().is_some()&&self.target()==self.review,
        }
    }
    pub fn apply(&mut self,c:BrowserCommand)->bool{
        if !self.allowed(c){return false;}
        if !matches!(c,BrowserCommand::Review){self.dismiss_review();}
        match c{
            BrowserCommand::View(v)=>{self.view=v;self.policy=None;}
            BrowserCommand::OpenWeb|BrowserCommand::OpenLocal=>{
                let p=if c==BrowserCommand::OpenWeb{PageExample::WebHome}else{PageExample::LocalHome};
                let id=BrowserTabId(self.next_id);self.next_id+=1;
                self.tabs.push(Tab{id,kind:p.kind(),history:vec![p],index:0});self.active=Some(id);
            }
            BrowserCommand::Select(id)=>self.active=Some(id),
            BrowserCommand::Close=>{
                let Some(i)=self.active.and_then(|id|self.tabs.iter().position(|t|t.id==id)) else{return false;};
                self.tabs.remove(i);self.active=if self.tabs.is_empty(){None}else{Some(self.tabs[i.min(self.tabs.len()-1)].id)};
            }
            BrowserCommand::Back=>{if let Some(t)=self.active_mut(){t.index-=1;}}
            BrowserCommand::Forward=>{if let Some(t)=self.active_mut(){t.index+=1;}}
            BrowserCommand::Reload=>{} // refresh invalidates stale commands, not network
            BrowserCommand::Navigate(p)=>{if !self.active_mut().is_some_and(|t|t.navigate(p)){return false;}}
            BrowserCommand::Policy(p)=>self.policy=Some(p),
            BrowserCommand::PolicyBack=>self.policy=None,
            BrowserCommand::Review=>self.review=self.target(),
            BrowserCommand::ResetReview=>{},
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("browser-pages",Text::BrowserPages,BrowserCommand::View(BrowserView::Pages),self.view==BrowserView::Pages),
            ("browser-inspect",Text::BrowserInspect,BrowserCommand::View(BrowserView::Inspect),self.view==BrowserView::Inspect),
            ("browser-policy",Text::BrowserPolicy,BrowserCommand::View(BrowserView::Policy),self.view==BrowserView::Policy)];
        match self.view{
            BrowserView::Pages=>{
                out.extend([("browser-open-web",Text::BrowserOpenWeb,BrowserCommand::OpenWeb,false),("browser-open-local",Text::BrowserOpenLocal,BrowserCommand::OpenLocal,false)]);
                if let Some(t)=self.active_tab(){
                    out.extend([("browser-back",Text::BrowserBack,BrowserCommand::Back,false),("browser-forward",Text::BrowserForward,BrowserCommand::Forward,false),("browser-reload",Text::BrowserReload,BrowserCommand::Reload,false),("browser-close",Text::BrowserClose,BrowserCommand::Close,false)]);
                    for (id,p) in [("browser-page-a",t.page().candidates()[0]),("browser-page-b",t.page().candidates()[1]),("browser-page-c",t.page().candidates()[2])]{out.push((id,p.label(),BrowserCommand::Navigate(p),p==t.page()));}
                }
            }
            BrowserView::Inspect=>{},
            BrowserView::Policy=>if self.policy.is_some(){out.push(("browser-policy-back",Text::SettingsBack,BrowserCommand::PolicyBack,false));},
        }
        if self.target().is_some(){out.extend([("browser-review",Text::BrowserReview,BrowserCommand::Review,self.target()==self.review),("browser-reset-review",Text::BrowserReset,BrowserCommand::ResetReview,false)]);}
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let unknown=local(l,"Unknown / not verified","Desconocido / no verificado");
        let mut rows=vec![(local(l,"Synthetic pages and policy only. No browser engine, connection or permission.","Ejemplos sintéticos de páginas y políticas. Sin motor web, conexión ni permiso.").into(),None)];
        match self.view{
            BrowserView::Pages=>{
                rows.push((format!("{}: {}/{}",local(l,"Open example tabs","Pestañas de ejemplo abiertas"),self.tabs.len(),MAX_TABS),None));
                for t in &self.tabs{
                    rows.push((format!("{} #{} · {}{}",if self.active==Some(t.id){local(l,"Active tab","Pestaña activa")}else{local(l,"Tab","Pestaña")},t.id.0,l.text(t.page().label()),if t.kind==PageKind::Preview{" · preview"}else{" · web"}),Some(BrowserCommand::Select(t.id))));
                }
                if let Some(t)=self.active_tab(){
                    let p=t.page();rows.push((format!("{} · {}",l.text(p.label()),p.address()),None));
                    rows.push((p.body(l).into(),None));
                    rows.push((format!("{}: {}/{} (max {})",local(l,"History position","Posición del historial"),t.index+1,t.history.len(),MAX_HISTORY),None));
                    let restricted=p.candidates()[2];rows.push((restricted.blocked(l).into(),None));
                }else{rows.push((local(l,"No open tabs; no host to start or stop.","Sin pestañas abiertas; ningún host que iniciar o detener.").into(),None));}
            }
            BrowserView::Inspect=>{
                if let Some(t)=self.active_tab(){
                    let p=t.page();rows.push((format!("{} · {}",p.id(),p.address()),None));
                    rows.push((p.body(l).into(),None));
                    for field in [local(l,"Actual final URL / response / TLS","URL final / respuesta / TLS reales"),local(l,"DOM / CSP / content size / source time","DOM / CSP / tamaño / fecha de fuente"),local(l,"Profile / process / permissions","Perfil / proceso / permisos")]{rows.push((format!("{field}: {unknown}"),None));}
                    if t.kind==PageKind::Preview{rows.push((local(l,"Preview requires authenticated workspace registration and verified loopback ownership; never publication.","Preview requiere registro autenticado del workspace y propietario loopback verificado; nunca publicación.").into(),None));}
                    rows.push((local(l,"Only static descriptor inspected, not real HTML or DOM.","Solo descriptor estático inspeccionado, no HTML ni DOM real.").into(),None));
                }else{rows.push((local(l,"Open an example tab before inspection.","Abre una pestaña de ejemplo antes de inspeccionar.").into(),None));}
            }
            BrowserView::Policy=>{
                if let Some(p)=self.policy{
                    rows.push((l.text(p.label()).into(),None));rows.push((p.requirement(l).into(),None));
                    rows.push((format!("{}: {unknown}",local(l,"Effective authorization / enforcement","Autorización / aplicación efectiva")),None));
                }else{for p in WebPolicyKind::ALL{rows.push((format!("{} · {unknown}",l.text(p.label())),Some(BrowserCommand::Policy(p))));}}
                rows.push((local(l,"D83–D89 reference only: no arbitrary file URLs, no inherited egress and no privileged bridge. SSRF protection requires real transport tests.","Referencia D83–D89: sin file URLs arbitrarias, egress heredado ni bridge privilegiado. Protección SSRF requiere pruebas reales de transporte.").into(),None));
            }
        }
        if self.target().is_some()&&self.target()==self.review{rows.push((local(l,"Example reviewed locally; no navigation, network permission or action authorized.","Ejemplo revisado localmente; sin navegación, permiso de red ni acción autorizados.").into(),None));}
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn tabs_are_bounded_and_ids_never_reused(){
        let mut s=BrowserState::default();
        for _ in 0..MAX_TABS{assert!(s.apply(BrowserCommand::OpenWeb));}
        assert!(!s.apply(BrowserCommand::OpenLocal));let old=s.active.unwrap();assert!(s.apply(BrowserCommand::Close));assert!(s.apply(BrowserCommand::OpenLocal));assert_ne!(s.active,Some(old));assert!(!s.apply(BrowserCommand::Select(old)));
    }
    #[test]
    fn tab_histories_are_independent_and_forward_is_truncated(){
        let mut s=BrowserState::default();assert!(s.apply(BrowserCommand::OpenWeb));let web=s.active.unwrap();
        assert!(s.apply(BrowserCommand::Navigate(PageExample::WebArticle)));assert!(s.apply(BrowserCommand::OpenLocal));assert!(s.apply(BrowserCommand::Navigate(PageExample::LocalRoute)));
        assert!(s.apply(BrowserCommand::Select(web)));assert_eq!(s.active_tab().unwrap().page(),PageExample::WebArticle);assert!(s.apply(BrowserCommand::Back));assert!(s.apply(BrowserCommand::Forward));assert!(s.apply(BrowserCommand::Back));assert!(s.apply(BrowserCommand::Navigate(PageExample::WebArticle)));assert!(!s.apply(BrowserCommand::Forward));
    }
    #[test]
    fn history_cap_and_reload_preserve_position(){
        let mut s=BrowserState::default();assert!(s.apply(BrowserCommand::OpenWeb));
        for i in 0..20{assert!(s.apply(BrowserCommand::Navigate(if i%2==0{PageExample::WebArticle}else{PageExample::WebHome})));}
        let before=s.active_tab().unwrap().clone();assert_eq!(before.history.len(),MAX_HISTORY);assert!(s.apply(BrowserCommand::Reload));assert_eq!(s.active_tab(),Some(&before));
    }
    #[test]
    fn blocked_and_cross_kind_requests_do_not_mutate_history(){
        let mut s=BrowserState::default();assert!(s.apply(BrowserCommand::OpenWeb));let before=s.active_tab().unwrap().clone();let rev=s.revision;
        for p in [PageExample::WebRestricted,PageExample::LocalHome,PageExample::LocalUnavailable]{assert!(!s.apply(BrowserCommand::Navigate(p)));}
        assert_eq!(s.active_tab(),Some(&before));assert_eq!(s.revision,rev);assert!(s.apply(BrowserCommand::OpenLocal));assert!(!s.apply(BrowserCommand::Navigate(PageExample::LocalUnavailable)));assert!(!s.apply(BrowserCommand::Navigate(PageExample::WebArticle)));
    }
    #[test]
    fn close_last_tab_and_empty_inspection_are_safe(){
        let mut s=BrowserState::default();assert!(!s.apply(BrowserCommand::Close));assert!(s.apply(BrowserCommand::OpenLocal));assert!(s.apply(BrowserCommand::Close));assert!(s.active.is_none());assert_eq!(s.tab_count(),0);assert!(!s.apply(BrowserCommand::Back));assert!(s.apply(BrowserCommand::View(BrowserView::Inspect)));assert!(!s.apply(BrowserCommand::Review));
    }
    #[test]
    fn review_is_bound_to_page_or_policy_and_cleared_on_navigation(){
        let mut s=BrowserState::default();assert!(s.apply(BrowserCommand::OpenWeb));assert!(!s.apply(BrowserCommand::Review));assert!(s.apply(BrowserCommand::View(BrowserView::Inspect)));assert!(s.apply(BrowserCommand::Review));assert!(s.reviewed());assert!(s.apply(BrowserCommand::View(BrowserView::Pages)));assert!(!s.reviewed());assert!(s.apply(BrowserCommand::Navigate(PageExample::WebArticle)));assert!(s.apply(BrowserCommand::View(BrowserView::Policy)));assert!(s.apply(BrowserCommand::Policy(WebPolicyKind::Agent)));assert!(s.apply(BrowserCommand::Review));assert!(s.reviewed());assert!(s.apply(BrowserCommand::PolicyBack));assert!(!s.reviewed());
    }
    #[test]
    fn policy_review_does_not_change_effective_requirements(){
        let mut s=BrowserState::default();assert!(s.apply(BrowserCommand::View(BrowserView::Policy)));assert!(s.apply(BrowserCommand::Policy(WebPolicyKind::Agent)));let before=s.lines(Locale::En);assert!(s.apply(BrowserCommand::Review));let after=s.lines(Locale::En);assert!(before.iter().all(|r|after.contains(r)));assert!(after.iter().any(|(t,_)|t.contains("no navigation, network permission")));assert!(!s.apply(BrowserCommand::OpenWeb));s.enter();assert!(!s.reviewed());
    }
    #[test]
    fn exhausted_revision_and_ids_fail_closed(){
        let mut s=BrowserState::default();s.next_id=u64::MAX;assert!(!s.apply(BrowserCommand::OpenWeb));s.revision=u64::MAX;assert!(!s.apply(BrowserCommand::View(BrowserView::Policy)));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
