//! Offline topology and placement-request projection. No discovery, network, runtime,
//! hardware measurements, identity, authorization, feasibility claim or benchmark.
use crate::{Locale,Text};

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum ClusterView {#[default] Nodes,Links,Plan}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum NodeFilter {#[default] All,Gpu,Cpu}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum NodeExample {Primary,Intel,Cpu}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum LinkExample {IntelLan,IntelDirect,CpuLan}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum PlacementMode {Local,Independent,Layers}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum RoutePreference {#[default] Auto,Lan,Direct}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum PlacementProfile {#[default] Balanced,Capacity,Performance,Latency,Power,Manual}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum RemoteWeight {Quarter,Half,ThreeQuarters}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ClusterCommand {
    View(ClusterView),Filter(NodeFilter),InspectNode(NodeExample),InspectLink(LinkExample),Back,
    Mode(PlacementMode),Target(NodeExample),Route(RoutePreference),Profile(PlacementProfile),
    Weight(RemoteWeight),Preview,Review,Reset,
}
fn local(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
impl NodeExample {
    const ALL:[Self;3]=[Self::Primary,Self::Intel,Self::Cpu];
    fn label(self)->Text{match self{Self::Primary=>Text::ClusterPrimary,Self::Intel=>Text::ClusterIntel,Self::Cpu=>Text::ClusterRemoteCpu}}
    fn id(self)->&'static str{match self{Self::Primary=>"example-coordinator",Self::Intel=>"example-intel",Self::Cpu=>"example-cpu"}}
    fn visible(self,f:NodeFilter)->bool{match f{NodeFilter::All=>true,NodeFilter::Gpu=>self!=Self::Cpu,NodeFilter::Cpu=>self==Self::Cpu}}
    fn role(self,l:Locale)->&'static str{match self{Self::Primary=>local(l,"Windows / CUDA candidate","Windows / candidato CUDA"),Self::Intel=>local(l,"Windows / Intel GPU candidate; NPU auxiliary only","Windows / candidato GPU Intel; NPU solo auxiliar"),Self::Cpu=>local(l,"Linux / CPU candidate","Linux / candidato CPU")}}
}
impl LinkExample {
    const ALL:[Self;3]=[Self::IntelLan,Self::IntelDirect,Self::CpuLan];
    fn endpoints(self)->(NodeExample,NodeExample){(NodeExample::Primary,match self{Self::IntelLan|Self::IntelDirect=>NodeExample::Intel,Self::CpuLan=>NodeExample::Cpu})}
    fn kind(self,l:Locale)->&'static str{match self{Self::IntelLan|Self::CpuLan=>local(l,"LAN candidate","Candidato LAN"),Self::IntelDirect=>local(l,"Future direct-link candidate","Candidato de enlace directo futuro")}}
}
impl PlacementMode {fn label(self)->Text{match self{Self::Local=>Text::ClusterLocal,Self::Independent=>Text::ClusterIndependent,Self::Layers=>Text::ClusterLayers}}}
impl RoutePreference {fn label(self)->Text{match self{Self::Auto=>Text::ClusterAuto,Self::Lan=>Text::ClusterLan,Self::Direct=>Text::ClusterDirect}}}
impl PlacementProfile {fn label(self)->Text{match self{Self::Balanced=>Text::ClusterBalanced,Self::Capacity=>Text::ClusterCapacity,Self::Performance=>Text::ClusterPerformance,Self::Latency=>Text::ClusterLatency,Self::Power=>Text::ClusterPower,Self::Manual=>Text::ClusterManual}}}
impl RemoteWeight {
    fn label(self)->Text{match self{Self::Quarter=>Text::Cluster25,Self::Half=>Text::Cluster50,Self::ThreeQuarters=>Text::Cluster75}}
    fn percent(self)->u8{match self{Self::Quarter=>25,Self::Half=>50,Self::ThreeQuarters=>75}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
enum Detail {Node(NodeExample),Link(LinkExample)}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Draft {mode:PlacementMode,target:Option<NodeExample>,route:RoutePreference,profile:PlacementProfile,weight:Option<RemoteWeight>}
impl Draft {
    fn new(mode:PlacementMode)->Self{Self{mode,target:None,route:RoutePreference::Auto,profile:PlacementProfile::Balanced,weight:None}}
    fn route_allowed(self,r:RoutePreference)->bool{self.mode!=PlacementMode::Local&&self.target.is_some()&&(r!=RoutePreference::Direct||self.target==Some(NodeExample::Intel))}
    fn valid(self)->bool{
        match self.mode{
            PlacementMode::Local=>self.target.is_none()&&self.route==RoutePreference::Auto&&self.weight.is_none()&&self.profile!=PlacementProfile::Manual,
            PlacementMode::Independent=>self.target.is_some_and(|t|t!=NodeExample::Primary)&&self.route_allowed(self.route)&&self.weight.is_none()&&self.profile!=PlacementProfile::Manual,
            PlacementMode::Layers=>self.target.is_some_and(|t|t!=NodeExample::Primary)&&self.route_allowed(self.route)&&(self.weight.is_some()==(self.profile==PlacementProfile::Manual)),
        }
    }
    // Proportions of the requested placement only, not layer counts or allocations.
    fn proportions(self)->Option<(u8,u8)>{
        if !self.valid()||self.mode!=PlacementMode::Layers{return None;}
        self.weight.map(|w|(100-w.percent(),w.percent()))
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
struct Preview {draft:Draft,reviewed:bool}
#[derive(Default)]
pub(crate) struct ClusterState {pub revision:u64,view:ClusterView,filter:NodeFilter,detail:Option<Detail>,draft:Option<Draft>,preview:Option<Preview>}
type Control=(&'static str,Text,ClusterCommand,bool);
type Line=(String,Option<ClusterCommand>);
impl ClusterState {
    pub fn enter(&mut self){self.revision=self.revision.saturating_add(1);self.dismiss_preview();}
    pub fn dismiss_preview(&mut self){self.preview=None;}
    #[cfg(test)]
    pub fn has_draft(&self)->bool{self.draft.is_some()}
    #[cfg(test)]
    pub fn reviewed(&self)->bool{self.preview.is_some_and(|p|p.reviewed)}
    fn valid_preview(&self)->bool{self.preview.is_some_and(|p|Some(p.draft)==self.draft&&p.draft.valid())}
    pub fn allowed(&self,c:ClusterCommand)->bool {
        if self.revision==u64::MAX{return false;}
        match c{
            ClusterCommand::View(v)=>v!=self.view||self.detail.is_some(),
            ClusterCommand::Filter(f)=>self.view==ClusterView::Nodes&&self.detail.is_none()&&self.filter!=f,
            ClusterCommand::InspectNode(n)=>self.view==ClusterView::Nodes&&self.detail.is_none()&&n.visible(self.filter),
            ClusterCommand::InspectLink(_)=>self.view==ClusterView::Links&&self.detail.is_none(),
            ClusterCommand::Back=>self.detail.is_some(),
            ClusterCommand::Mode(m)=>self.view==ClusterView::Plan&&self.draft.map(|d|d.mode)!=Some(m),
            ClusterCommand::Target(n)=>self.view==ClusterView::Plan&&n!=NodeExample::Primary&&self.draft.is_some_and(|d|d.mode!=PlacementMode::Local&&d.target!=Some(n)),
            ClusterCommand::Route(r)=>self.view==ClusterView::Plan&&self.draft.is_some_and(|d|d.route!=r&&d.route_allowed(r)),
            ClusterCommand::Profile(p)=>self.view==ClusterView::Plan&&self.draft.is_some_and(|d|d.profile!=p&&(p!=PlacementProfile::Manual||d.mode==PlacementMode::Layers)),
            ClusterCommand::Weight(w)=>self.view==ClusterView::Plan&&self.draft.is_some_and(|d|d.mode==PlacementMode::Layers&&d.profile==PlacementProfile::Manual&&d.weight!=Some(w)),
            ClusterCommand::Preview=>self.view==ClusterView::Plan&&self.draft.is_some_and(Draft::valid)&&!self.valid_preview(),
            ClusterCommand::Review=>self.view==ClusterView::Plan&&self.valid_preview()&&self.preview.is_some_and(|p|!p.reviewed),
            ClusterCommand::Reset=>self.view==ClusterView::Plan&&self.draft.is_some(),
        }
    }
    pub fn apply(&mut self,c:ClusterCommand)->bool{
        if !self.allowed(c){return false;}
        match c{
            ClusterCommand::View(v)=>{self.view=v;self.detail=None;self.dismiss_preview();}
            ClusterCommand::Filter(f)=>self.filter=f,
            ClusterCommand::InspectNode(n)=>self.detail=Some(Detail::Node(n)),
            ClusterCommand::InspectLink(l)=>self.detail=Some(Detail::Link(l)),
            ClusterCommand::Back=>self.detail=None,
            ClusterCommand::Mode(m)=>{self.draft=Some(Draft::new(m));self.dismiss_preview();}
            ClusterCommand::Target(n)=>{if let Some(d)=self.draft.as_mut(){d.target=Some(n);d.route=RoutePreference::Auto;}self.dismiss_preview();}
            ClusterCommand::Route(r)=>{if let Some(d)=self.draft.as_mut(){d.route=r;}self.dismiss_preview();}
            ClusterCommand::Profile(p)=>{if let Some(d)=self.draft.as_mut(){d.profile=p;d.weight=None;}self.dismiss_preview();}
            ClusterCommand::Weight(w)=>{if let Some(d)=self.draft.as_mut(){d.weight=Some(w);}self.dismiss_preview();}
            ClusterCommand::Preview=>{let Some(draft)=self.draft else{return false;};self.preview=Some(Preview{draft,reviewed:false});}
            ClusterCommand::Review=>{let Some(p)=self.preview.as_mut() else{return false;};p.reviewed=true;}
            ClusterCommand::Reset=>{self.draft=None;self.dismiss_preview();}
        }
        self.revision+=1;true
    }
    pub fn controls(&self)->Vec<Control>{
        let mut out=vec![
            ("cluster-nodes",Text::ClusterNodes,ClusterCommand::View(ClusterView::Nodes),self.view==ClusterView::Nodes),
            ("cluster-links",Text::ClusterLinks,ClusterCommand::View(ClusterView::Links),self.view==ClusterView::Links),
            ("cluster-plan",Text::ClusterPlan,ClusterCommand::View(ClusterView::Plan),self.view==ClusterView::Plan)];
        if self.detail.is_some(){out.push(("cluster-back",Text::SettingsBack,ClusterCommand::Back,false));return out;}
        match self.view{
            ClusterView::Nodes=>for (id,label,f) in [("cluster-all",Text::ClusterAll,NodeFilter::All),("cluster-gpu",Text::ClusterGpu,NodeFilter::Gpu),("cluster-cpu",Text::ClusterCpu,NodeFilter::Cpu)]{out.push((id,label,ClusterCommand::Filter(f),self.filter==f));},
            ClusterView::Links=>{},
            ClusterView::Plan=>{
                for (id,m) in [("cluster-local",PlacementMode::Local),("cluster-independent",PlacementMode::Independent),("cluster-layers",PlacementMode::Layers)]{out.push((id,m.label(),ClusterCommand::Mode(m),self.draft.is_some_and(|d|d.mode==m)));}
                if let Some(d)=self.draft{
                    if d.mode!=PlacementMode::Local{
                        for (id,n) in [("cluster-intel",NodeExample::Intel),("cluster-remote-cpu",NodeExample::Cpu)]{out.push((id,n.label(),ClusterCommand::Target(n),d.target==Some(n)));}
                        if d.target.is_some(){for (id,r) in [("cluster-auto",RoutePreference::Auto),("cluster-lan",RoutePreference::Lan),("cluster-direct",RoutePreference::Direct)]{if d.route_allowed(r){out.push((id,r.label(),ClusterCommand::Route(r),d.route==r));}}}
                    }
                    for (id,p) in [("cluster-balanced",PlacementProfile::Balanced),("cluster-capacity",PlacementProfile::Capacity),("cluster-performance",PlacementProfile::Performance),("cluster-latency",PlacementProfile::Latency),("cluster-power",PlacementProfile::Power),("cluster-manual",PlacementProfile::Manual)]{if p!=PlacementProfile::Manual||d.mode==PlacementMode::Layers{out.push((id,p.label(),ClusterCommand::Profile(p),d.profile==p));}}
                    if d.profile==PlacementProfile::Manual{for (id,w) in [("cluster-25",RemoteWeight::Quarter),("cluster-50",RemoteWeight::Half),("cluster-75",RemoteWeight::ThreeQuarters)]{out.push((id,w.label(),ClusterCommand::Weight(w),d.weight==Some(w)));}}
                    out.extend([("cluster-preview",Text::ClusterPreview,ClusterCommand::Preview,self.valid_preview()),("cluster-review",Text::ClusterReview,ClusterCommand::Review,self.preview.is_some_and(|p|p.reviewed)),("cluster-reset",Text::ClusterReset,ClusterCommand::Reset,false)]);
                }
            }
        }
        out
    }
    pub fn lines(&self,l:Locale)->Vec<Line>{
        let unknown=l.text(Text::ContextUnknown);
        let mut rows=vec![(local(l,"Synthetic topology only. No nodes discovered or paired.","Nodos sintéticos. Ningún nodo descubierto ni emparejado.").into(),None)];
        if let Some(detail)=self.detail{
            match detail{
                Detail::Node(n)=>{
                    rows.push((format!("{} · {}",l.text(n.label()),n.id()),None));rows.push((n.role(l).into(),None));
                    for field in [local(l,"Identity / health / lease / heartbeat","Identidad / salud / lease / heartbeat"),local(l,"CPU / GPU / NPU / driver / runtime","CPU / GPU / NPU / driver / runtime"),local(l,"Installed / free / reservable RAM","RAM instalada / libre / reservable"),local(l,"Dedicated / shared / reservable VRAM","VRAM dedicada / compartida / reservable"),local(l,"Storage / temperature / power","Almacenamiento / temperatura / consumo"),local(l,"Model inventory / validated capabilities","Inventario de modelos / capacidades validadas")]{rows.push((format!("{field}: {unknown}"),None));}
                    rows.push((local(l,"Shared memory is not additional capacity; no total is calculated.","La memoria compartida no es capacidad adicional; no se calcula un total.").into(),None));
                }
                Detail::Link(link)=>{
                    let (a,b)=link.endpoints();
                    rows.push((format!("{} ↔ {} · {}",l.text(a.label()),l.text(b.label()),link.kind(l)),None));
                    for field in [local(l,"Interface / IP / authenticated transport","Interfaz / IP / transporte autenticado"),local(l,"RTT / jitter / loss","RTT / jitter / pérdida"),local(l,"Throughput A → B / B → A","Caudal A → B / B → A"),local(l,"Sample time / RDMA validation","Fecha de muestra / validación RDMA")]{rows.push((format!("{field}: {unknown}"),None));}
                    rows.push((local(l,"Candidate link only; not connected or measured.","Solo enlace candidato; no conectado ni medido.").into(),None));
                }
            }
            return rows;
        }
        match self.view{
            ClusterView::Nodes=>for n in NodeExample::ALL.into_iter().filter(|n|n.visible(self.filter)){rows.push((format!("{} · {} · {}",l.text(n.label()),n.role(l),unknown),Some(ClusterCommand::InspectNode(n))));},
            ClusterView::Links=>for link in LinkExample::ALL{
                let (a,b)=link.endpoints();
                rows.push((format!("{} ↔ {} · {} · {}",l.text(a.label()),l.text(b.label()),link.kind(l),unknown),Some(ClusterCommand::InspectLink(link))));
            },
            ClusterView::Plan=>if let Some(d)=self.draft{
                rows.push((format!("{} · {}",l.text(d.mode.label()),l.text(d.profile.label())),None));
                if d.mode==PlacementMode::Local{rows.push((l.text(Text::ClusterPrimary).into(),None));}
                else{
                    rows.push((format!("{}: {}",local(l,"Requested target","Destino solicitado"),d.target.map(|n|l.text(n.label())).unwrap_or(unknown)),None));
                    rows.push((l.text(d.route.label()).into(),None));
                }
                if d.mode==PlacementMode::Layers{
                    rows.push((local(l,"Experimental layer mode; control-plane trust does not secure RPC data traffic.","Modo por capas experimental; la confianza del plano de control no protege el tráfico de datos RPC.").into(),None));
                    if d.profile==PlacementProfile::Manual&&d.weight.is_none(){rows.push((local(l,"Choose a remote weight before previewing.","Selecciona un peso remoto antes de previsualizar.").into(),None));}
                }
                if !d.valid(){rows.push((local(l,"Complete the requested placement before review.","Completa la asignación solicitada antes de revisar.").into(),None));}
                rows.push((format!("{}: {unknown}",local(l,"Actual placement / model fit / reserve / latency / throughput","Asignación real / capacidad del modelo / reserva / latencia / rendimiento")),None));
                rows.push((local(l,"Profiles are preferences only; no recommendation or compatibility is established.","Los perfiles son preferencias; no se establece recomendación ni compatibilidad.").into(),None));
                if let Some(p)=self.preview.filter(|_|self.valid_preview()){
                    rows.push((local(l,"Offline preview: request only, no effective placement.","Vista previa offline: solo solicitud, sin asignación efectiva.").into(),None));
                    if let Some((a,b))=p.draft.proportions(){rows.push((format!("{} {a}% / {} {b}%",l.text(Text::ClusterPrimary),local(l,"Remote","Remoto")),None));rows.push((local(l,"Weights are not exact layer counts, memory allocations or throughput estimates.","Los pesos no son recuentos exactos de capas, asignaciones de memoria ni estimaciones de rendimiento.").into(),None));}
                    if p.reviewed{rows.push((local(l,"Reviewed locally; no pairing, grant, reservation or execution.","Revisado localmente; sin emparejamiento, permisos, reserva ni ejecución.").into(),None));}
                }
            }else{rows.push((local(l,"Choose a placement mode to prepare a draft.","Elige un modo de asignación para preparar un borrador.").into(),None));},
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn plan(mode:PlacementMode)->ClusterState{let mut s=ClusterState::default();assert!(s.apply(ClusterCommand::View(ClusterView::Plan)));assert!(s.apply(ClusterCommand::Mode(mode)));s}
    #[test]
    fn node_filter_and_link_details_are_scoped(){
        let mut s=ClusterState::default();assert!(s.apply(ClusterCommand::Filter(NodeFilter::Gpu)));assert!(!s.apply(ClusterCommand::InspectNode(NodeExample::Cpu)));assert!(s.apply(ClusterCommand::InspectNode(NodeExample::Intel)));assert!(!s.apply(ClusterCommand::InspectLink(LinkExample::IntelDirect)));assert!(s.apply(ClusterCommand::View(ClusterView::Links)));assert!(s.apply(ClusterCommand::InspectLink(LinkExample::IntelDirect)));assert!(s.lines(Locale::En).iter().any(|(t,_)|t.contains("not connected or measured")));
    }
    #[test]
    fn topology_has_unique_routes_and_expected_endpoints(){
        for (i,&link) in LinkExample::ALL.iter().enumerate(){assert!(!LinkExample::ALL[..i].contains(&link));let (a,b)=link.endpoints();assert_eq!(a,NodeExample::Primary);assert_ne!(a,b);}
        assert_eq!(LinkExample::CpuLan.endpoints().1,NodeExample::Cpu);
    }
    #[test]
    fn local_mode_rejects_remote_options(){
        let mut s=plan(PlacementMode::Local);assert!(!s.apply(ClusterCommand::Target(NodeExample::Intel)));assert!(!s.apply(ClusterCommand::Route(RoutePreference::Lan)));assert!(!s.apply(ClusterCommand::Profile(PlacementProfile::Manual)));assert!(s.apply(ClusterCommand::Preview));assert!(s.apply(ClusterCommand::Review));
    }
    #[test]
    fn independent_worker_has_no_split_and_requires_target(){
        let mut s=plan(PlacementMode::Independent);assert!(!s.apply(ClusterCommand::Preview));assert!(!s.apply(ClusterCommand::Target(NodeExample::Primary)));assert!(s.apply(ClusterCommand::Target(NodeExample::Cpu)));assert!(!s.apply(ClusterCommand::Route(RoutePreference::Direct)));assert!(!s.apply(ClusterCommand::Weight(RemoteWeight::Half)));assert!(s.apply(ClusterCommand::Preview));assert_eq!(s.preview.and_then(|p|p.draft.proportions()),None);
    }
    #[test]
    fn manual_split_requires_weight_and_exact_complement(){
        let mut s=plan(PlacementMode::Layers);assert!(s.apply(ClusterCommand::Target(NodeExample::Intel)));assert!(s.apply(ClusterCommand::Profile(PlacementProfile::Manual)));assert!(!s.apply(ClusterCommand::Preview));
        for (w,expected) in [(RemoteWeight::Quarter,(75,25)),(RemoteWeight::Half,(50,50)),(RemoteWeight::ThreeQuarters,(25,75))]{assert!(s.apply(ClusterCommand::Weight(w)));assert!(s.apply(ClusterCommand::Preview));assert_eq!(s.preview.and_then(|p|p.draft.proportions()),Some(expected));assert!(s.apply(ClusterCommand::Review));}
        assert!(s.apply(ClusterCommand::Profile(PlacementProfile::Balanced)));assert!(!s.reviewed());assert!(s.apply(ClusterCommand::Preview));assert_eq!(s.preview.and_then(|p|p.draft.proportions()),None);
    }
    #[test]
    fn target_change_resets_route_and_invalidates_review(){
        let mut s=plan(PlacementMode::Layers);assert!(s.apply(ClusterCommand::Target(NodeExample::Intel)));assert!(s.apply(ClusterCommand::Route(RoutePreference::Direct)));assert!(s.apply(ClusterCommand::Preview));assert!(s.apply(ClusterCommand::Review));assert!(s.apply(ClusterCommand::Target(NodeExample::Cpu)));assert!(s.preview.is_none());assert_eq!(s.draft.map(|d|d.route),Some(RoutePreference::Auto));assert!(!s.apply(ClusterCommand::Route(RoutePreference::Direct)));assert!(!s.apply(ClusterCommand::Review));
    }
    #[test]
    fn mode_and_navigation_invalidate_previous_review(){
        let mut s=plan(PlacementMode::Local);assert!(s.apply(ClusterCommand::Preview));assert!(s.apply(ClusterCommand::Review));assert!(s.apply(ClusterCommand::Mode(PlacementMode::Layers)));assert!(s.preview.is_none());assert!(!s.apply(ClusterCommand::Preview));assert!(s.apply(ClusterCommand::Target(NodeExample::Intel)));assert!(s.apply(ClusterCommand::Preview));assert!(s.apply(ClusterCommand::View(ClusterView::Nodes)));assert!(s.preview.is_none());assert!(s.apply(ClusterCommand::View(ClusterView::Plan)));assert!(s.apply(ClusterCommand::Reset));assert!(s.draft.is_none());
    }
    #[test]
    fn exhausted_revision_fails_closed(){
        let mut s=plan(PlacementMode::Local);s.revision=u64::MAX;assert!(!s.apply(ClusterCommand::Preview));s.enter();assert_eq!(s.revision,u64::MAX);
    }
}
