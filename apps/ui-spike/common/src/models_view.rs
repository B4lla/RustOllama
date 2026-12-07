//! Offline model-management fixtures, without runtime, paths or authority.
use crate::{Locale, Text};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ModelView { #[default] Catalog, Compare, Plan }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ModelFilter { #[default] All, Single, Split }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelExample { Compact, Balanced, Large, Sharded }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RequestedBackend { #[default] Auto, Cpu, Cuda }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RequestedContext { #[default] K4, K8, K16 }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ModelCommand { View(ModelView), Filter(ModelFilter), Inspect(ModelExample), Back, ToggleCompare, UseInPlan, Backend(RequestedBackend), Context(RequestedContext), Review, Reset }

fn local(locale:Locale,en:&'static str,es:&'static str)->&'static str { match locale {Locale::En=>en,Locale::Es=>es} }
impl ModelExample {
    const ALL:[Self;4]=[Self::Compact,Self::Balanced,Self::Large,Self::Sharded];
    fn name(self,locale:Locale)->&'static str {match self {Self::Compact=>local(locale,"Compact example","Ejemplo compacto"),Self::Balanced=>local(locale,"Balanced example","Ejemplo equilibrado"),Self::Large=>local(locale,"Large example","Ejemplo grande"),Self::Sharded=>local(locale,"Split example","Ejemplo dividido")}}
    // Invented sizes, not real models or runtime memory estimates.
    fn parts(self)->&'static [u32] {match self {Self::Compact=>&[2048],Self::Balanced=>&[4096],Self::Large=>&[8192],Self::Sharded=>&[6144,4096]}}
    fn total(self)->u32 {self.parts().iter().copied().sum()}
    fn quant(self)->&'static str {match self {Self::Large=>"Q8_0",_=>"Q4_K_M"}}
}
impl RequestedBackend {fn label(self)->Text {match self {Self::Auto=>Text::ModelsAuto,Self::Cpu=>Text::ModelsCpu,Self::Cuda=>Text::ModelsCuda}}}
impl RequestedContext {fn label(self)->Text {match self {Self::K4=>Text::Models4k,Self::K8=>Text::Models8k,Self::K16=>Text::Models16k}}}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct LoadRequest {model:ModelExample,backend:RequestedBackend,context:RequestedContext}
#[derive(Default)]
pub(crate) struct ModelsState {
    pub revision:u64,
    view:ModelView,
    filter:ModelFilter,
    detail:Option<ModelExample>,
    compare:[Option<ModelExample>;2],
    request:Option<LoadRequest>,
    reviewed:bool,
}
type Control=(&'static str,Text,ModelCommand,bool);
type Line=(String,Option<ModelCommand>);
impl ModelsState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_review();}
    pub fn dismiss_review(&mut self){self.reviewed=false;}
    #[cfg(test)]
    pub fn has_request(&self)->bool{self.request.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.reviewed}
    fn visible(&self,m:ModelExample)->bool {match self.filter {ModelFilter::All=>true,ModelFilter::Single=>m.parts().len()==1,ModelFilter::Split=>m.parts().len()>1}}
    pub fn allowed(&self,c:ModelCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c {
            ModelCommand::View(v)=>v!=self.view||self.detail.is_some(),
            ModelCommand::Filter(f)=>self.view==ModelView::Catalog&&self.detail.is_none()&&f!=self.filter,
            ModelCommand::Inspect(m)=>self.view==ModelView::Catalog&&self.detail.is_none()&&self.visible(m),
            ModelCommand::Back=>self.view==ModelView::Catalog&&self.detail.is_some(),
            ModelCommand::ToggleCompare=>self.view==ModelView::Catalog&&self.detail.is_some_and(|m|self.compare.contains(&Some(m))||self.compare.contains(&None)),
            ModelCommand::UseInPlan=>self.view==ModelView::Catalog&&self.detail.is_some(),
            ModelCommand::Backend(b)=>self.view==ModelView::Plan&&self.request.is_some_and(|r|r.backend!=b),
            ModelCommand::Context(k)=>self.view==ModelView::Plan&&self.request.is_some_and(|r|r.context!=k),
            ModelCommand::Review=>self.view==ModelView::Plan&&self.request.is_some()&&!self.reviewed,
            ModelCommand::Reset=>self.view==ModelView::Plan&&self.request.is_some(),
        }
    }
    pub fn apply(&mut self,c:ModelCommand)->bool {
        if !self.allowed(c){return false;}
        match c {
            ModelCommand::View(v)=>{self.view=v;self.detail=None;self.dismiss_review();}
            ModelCommand::Filter(f)=>self.filter=f,
            ModelCommand::Inspect(m)=>self.detail=Some(m),
            ModelCommand::Back=>self.detail=None,
            ModelCommand::ToggleCompare=>{
                let Some(m)=self.detail else{return false;};
                if let Some(slot)=self.compare.iter_mut().find(|s|**s==Some(m)){*slot=None;}
                else if let Some(slot)=self.compare.iter_mut().find(|s|s.is_none()){*slot=Some(m);}
                else{return false;}
            }
            ModelCommand::UseInPlan=>{
                let Some(model)=self.detail else{return false;};
                if self.request.map(|r|r.model)!=Some(model){self.request=Some(LoadRequest{model,backend:RequestedBackend::Auto,context:RequestedContext::K4});}
                self.view=ModelView::Plan;self.detail=None;self.dismiss_review();
            }
            ModelCommand::Backend(b)=>{let Some(r)=self.request.as_mut() else{return false;};r.backend=b;self.dismiss_review();}
            ModelCommand::Context(k)=>{let Some(r)=self.request.as_mut() else{return false;};r.context=k;self.dismiss_review();}
            ModelCommand::Review=>self.reviewed=true,
            ModelCommand::Reset=>{self.request=None;self.dismiss_review();}
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("models-catalog",Text::ModelsCatalog,ModelCommand::View(ModelView::Catalog),self.view==ModelView::Catalog),
            ("models-compare",Text::ModelsCompare,ModelCommand::View(ModelView::Compare),self.view==ModelView::Compare),
            ("models-plan",Text::ModelsPlan,ModelCommand::View(ModelView::Plan),self.view==ModelView::Plan),
        ];
        match self.view {
            ModelView::Catalog if self.detail.is_none()=>for (id,label,f) in [("models-all",Text::ModelsAll,ModelFilter::All),("models-single",Text::ModelsSingle,ModelFilter::Single),("models-split",Text::ModelsSplit,ModelFilter::Split)] {out.push((id,label,ModelCommand::Filter(f),self.filter==f));},
            ModelView::Catalog=>if let Some(m)=self.detail {
                let selected=self.compare.contains(&Some(m));
                out.extend([("models-back",Text::SettingsBack,ModelCommand::Back,false),
                    ("models-compare-toggle",if selected{Text::ModelsRemove}else{Text::ModelsAdd},ModelCommand::ToggleCompare,selected),
                    ("models-use",Text::ModelsUse,ModelCommand::UseInPlan,false)]);
            },
            ModelView::Plan=>if let Some(r)=self.request {
                for (id,b) in [("models-auto",RequestedBackend::Auto),("models-cpu",RequestedBackend::Cpu),("models-cuda",RequestedBackend::Cuda)] {out.push((id,b.label(),ModelCommand::Backend(b),r.backend==b));}
                for (id,k) in [("models-k4",RequestedContext::K4),("models-k8",RequestedContext::K8),("models-k16",RequestedContext::K16)] {out.push((id,k.label(),ModelCommand::Context(k),r.context==k));}
                out.extend([("models-review",Text::ModelsReview,ModelCommand::Review,self.reviewed),("models-reset",Text::ModelsReset,ModelCommand::Reset,false)]);
            },
            ModelView::Compare=>{}
        }
        out
    }
    fn descriptor(m:ModelExample,l:Locale)->Vec<Line>{
        vec![(m.name(l).into(),None),
            (format!("{}: {} MiB",local(l,"Example artifact size","Tamaño de artefacto de ejemplo"),m.total()),None),
            (format!("{}: {} · {:?} MiB",local(l,"Example parts","Partes de ejemplo"),m.parts().len(),m.parts()),None),
            (format!("{}: {}",local(l,"Example quantization","Cuantización de ejemplo"),m.quant()),None),
            (format!("{}: {}",local(l,"Presence / verified hash / license","Presencia / hash verificado / licencia"),l.text(Text::ContextUnknown)),None)]
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let mut rows=vec![(local(l,"Synthetic descriptors only; no installed files or runtime connected.","Solo fichas sintéticas; sin archivos instalados ni runtime conectado.").into(),None)];
        match self.view {
            ModelView::Catalog=>if let Some(m)=self.detail {rows.extend(Self::descriptor(m,l));if !self.compare.contains(&Some(m))&&!self.compare.contains(&None){rows.push((local(l,"Comparison full: remove one example first.","Comparación llena: quita primero un ejemplo.").into(),None));}}
                else {for m in ModelExample::ALL.into_iter().filter(|m|self.visible(*m)){
                    let mark=if self.compare.contains(&Some(m)){"✓ "}else{""};
                    rows.push((format!("{mark}{} · {} MiB · {}",m.name(l),m.total(),m.quant()),Some(ModelCommand::Inspect(m))));
                }},
            ModelView::Compare=>{
                rows.push((local(l,"Select up to two examples from the catalog.","Selecciona hasta dos ejemplos desde el catálogo.").into(),None));
                let selected:Vec<_>=self.compare.iter().flatten().copied().collect();
                if selected.is_empty(){rows.push((local(l,"No examples selected.","No hay ejemplos seleccionados.").into(),None));}
                for &m in &selected {rows.extend(Self::descriptor(m,l));}
                if let [a,b]=selected.as_slice(){rows.push((format!("{}: {} MiB",local(l,"Example artifact size difference","Diferencia de tamaño de ejemplo"),a.total().abs_diff(b.total())),None));}
            }
            ModelView::Plan=>if let Some(r)=self.request {
                rows.extend(Self::descriptor(r.model,l));
                rows.push((l.text(r.backend.label()).into(),None));
                rows.push((format!("{}: {}",local(l,"Requested context","Contexto solicitado"),l.text(r.context.label())),None));
                rows.push((format!("{}: {}",local(l,"Actual RAM / VRAM / KV / model limit","RAM / VRAM / KV / límite real"),l.text(Text::ContextUnknown)),None));
                rows.push((local(l,"Artifact size is not runtime memory. Fit, support and effective context are unknown.","El tamaño del artefacto no es memoria de ejecución. Capacidad, soporte y contexto efectivo desconocidos.").into(),None));
                if self.reviewed{rows.push((local(l,"Offline request reviewed; no load or download authorized.","Solicitud offline revisada; no autoriza carga ni descarga.").into(),None));}
            }else{rows.push((local(l,"Choose an example in the catalog first.","Selecciona primero un ejemplo en el catálogo.").into(),None));},
        }
        rows
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn filter_rejects_hidden_example_and_exact_split_sum(){
        let mut s=ModelsState::default();
        assert!(s.apply(ModelCommand::Filter(ModelFilter::Split)));
        assert!(!s.apply(ModelCommand::Inspect(ModelExample::Compact)));
        assert!(s.apply(ModelCommand::Inspect(ModelExample::Sharded)));
        assert_eq!(ModelExample::Sharded.total(),10240);
    }
    #[test]
    fn compare_is_bounded_and_removal_releases_slot(){
        let mut s=ModelsState::default();
        for m in [ModelExample::Compact,ModelExample::Balanced] {
            assert!(s.apply(ModelCommand::Inspect(m)));assert!(s.apply(ModelCommand::ToggleCompare));assert!(s.apply(ModelCommand::Back));
        }
        assert!(s.apply(ModelCommand::Inspect(ModelExample::Large)));assert!(!s.apply(ModelCommand::ToggleCompare));
        assert!(s.apply(ModelCommand::Back));assert!(s.apply(ModelCommand::Inspect(ModelExample::Compact)));
        assert!(s.apply(ModelCommand::ToggleCompare));assert!(s.apply(ModelCommand::Back));
        assert!(s.apply(ModelCommand::Inspect(ModelExample::Large)));assert!(s.apply(ModelCommand::ToggleCompare));
        assert!(s.apply(ModelCommand::View(ModelView::Compare)));
        assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("difference")&&t.contains("4096")));
    }
    #[test]
    fn request_requires_model_and_review_never_survives_changes(){
        let mut s=ModelsState::default();assert!(!s.apply(ModelCommand::Review));
        assert!(s.apply(ModelCommand::Inspect(ModelExample::Compact)));assert!(s.apply(ModelCommand::UseInPlan));
        assert!(s.apply(ModelCommand::Review));assert!(!s.apply(ModelCommand::Review));
        assert!(s.apply(ModelCommand::Context(RequestedContext::K16)));assert!(!s.reviewed);
        assert!(s.apply(ModelCommand::Review));s.enter();assert!(!s.reviewed);
        assert!(s.apply(ModelCommand::Reset));assert!(s.request.is_none());assert!(!s.apply(ModelCommand::Review));
    }
    #[test]
    fn changing_model_resets_requested_profile_and_keeps_unknowns(){
        let mut s=ModelsState::default();
        assert!(s.apply(ModelCommand::Inspect(ModelExample::Compact)));assert!(s.apply(ModelCommand::UseInPlan));
        assert!(s.apply(ModelCommand::Backend(RequestedBackend::Cuda)));assert!(s.apply(ModelCommand::Context(RequestedContext::K16)));
        assert!(s.apply(ModelCommand::View(ModelView::Catalog)));assert!(s.apply(ModelCommand::Inspect(ModelExample::Large)));assert!(s.apply(ModelCommand::UseInPlan));
        assert_eq!(s.request,Some(LoadRequest{model:ModelExample::Large,backend:RequestedBackend::Auto,context:RequestedContext::K4}));
        assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("not runtime memory")));
    }
    #[test]
    fn exhausted_revision_fails_closed(){
        let mut s=ModelsState::default();s.revision=u64::MAX;
        assert!(!s.apply(ModelCommand::Inspect(ModelExample::Compact)));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
