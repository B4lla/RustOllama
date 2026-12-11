//! Native Floem candidate for the same real F07 panel controller.
//! In-process only. The caller owns authorization, lease and invalidation.
//! No product toolkit selection or background read is implied.
use ai_context_engine::selection::{
    dashboard::ContextStatus,
    panel_view::{List,PanelModel,PanelSource,WorkbenchSource,presentation::{number,category,title}},
};
pub use ai_context_engine::selection::panel_view::presentation::{Language,Palette};
use floem::{
    IntoView,prelude::Color,
    reactive::{RwSignal,SignalWith,SignalUpdate},
    views::{Decorators,button,dyn_stack,h_stack,label,scroll,v_stack},
};
use floem::style::FlexWrap;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab { Overview, Files, Instructions }
impl Tab {
    fn list(self)->Option<List>{match self{Self::Overview=>None,Self::Files=>Some(List::Files),Self::Instructions=>Some(List::Instructions)}}
}
#[derive(Clone, Copy)]
enum Action{Tab(Tab),Refresh,Previous,Next}
#[derive(Clone,PartialEq,Eq,Hash)]
enum Row{
    Occupancy{label:String,value:String,detail:String,fill:Option<u16>,over:bool},
    Heading(String),
    Metric{label:String,value:String},
    Item{title:String,detail:String},
    Note{body:String,warning:bool},
}
struct State<S>{
    source:S,model:PanelModel,tab:Tab,language:Language,palette:Palette,
}
impl<S:PanelSource> State<S>{
    fn refresh(&mut self){let _=self.model.refresh(&mut self.source);}
    fn dispatch(&mut self,action:Action){
        match action{
            Action::Tab(tab)=>{self.tab=tab;self.refresh();}
            Action::Refresh=>self.refresh(),
            Action::Previous|Action::Next=>if let Some(list)=self.tab.list(){
                let _=self.model.move_page(&mut self.source,list,matches!(action,Action::Next));
            },
        }
    }
    fn enabled(&self,action:Action)->bool{match action{
        Action::Previous=>self.tab.list().is_some_and(|l|self.model.has_previous(l)),
        Action::Next=>self.tab.list().is_some_and(|l|self.model.has_next(l)),_=>true,
    }}
    fn rows(&self)->Vec<Row>{
        let l=self.language;
        if let Some(error)=self.model.error(){
            return vec![Row::Note{body:format!("{} ({error:?})",l.text("Context unavailable. Refresh to retry.","Contexto no disponible. Actualiza para reintentar.")),warning:true}];
        }
        let Some(h)=self.model.header() else{return vec![Row::Note{body:l.text("Refresh to load authorized context metadata.","Actualiza para cargar los metadatos de contexto autorizados.").into(),warning:false}]};
        if let Some(list)=self.tab.list(){
            let mut rows=Vec::new();
            if let Some(page)=self.model.page(list){
                if page.entries.is_empty(){rows.push(Row::Note{body:l.text("No included items","No hay elementos incluidos").into(),warning:false});}
                for entry in &page.entries{
                    let mut detail=format!("{} · {} B · {}: {}",category(entry.category,l),entry.bytes,l.text("Estimated tokens","Tokens estimados"),number(entry.estimated_tokens,l));
                    if entry.pinned{detail.push_str(l.text(" · Pinned"," · Fijado"));}
                    if entry.critical{detail.push_str(l.text(" · Protected"," · Protegido"));}
                    if entry.availability=="stale"{detail.push_str(l.text(" · Stale"," · Obsoleto"));}
                    rows.push(Row::Item{title:title(entry,l),detail});
                }
            }
            return rows;
        }
        let c=&h.context;
        let basis=c.occupancy_basis_points.as_deref().and_then(|v|v.parse::<u128>().ok());
        let value=basis.map_or_else(||l.text("Not measured","Sin medición").to_owned(),|b|format!("{}.{:02}%",b/100,b%100));
        let status=match c.status{
            ContextStatus::Unknown=>l.text("No exact tokenizer receipt","No hay recuento exacto del tokenizador"),
            ContextStatus::WithinBudget=>l.text("Within input budget","Dentro del presupuesto de entrada"),
            ContextStatus::OverBudget=>l.text("Input budget exceeded","Presupuesto de entrada superado"),
        };
        let mut rows=vec![Row::Occupancy{label:l.text("Context occupancy","Ocupación del contexto").into(),
            value,detail:format!("{} / {} · {status}",number(c.measured_input,l),c.effective_input),
            fill:basis.map(|b|b.min(10_000) as u16),over:c.status==ContextStatus::OverBudget},
            Row::Heading(l.text("Model and session limits","Límites del modelo y sesión").into())];
        for (label,value) in [
            (l.text("Session window","Ventana de sesión"),Some(c.session_window)),
            (l.text("Effective input","Entrada efectiva"),Some(c.effective_input)),
            (l.text("Declared model limit","Límite declarado del modelo"),c.declared_model_window),
            (l.text("Runtime slot limit","Límite del slot del runtime"),c.reported_runtime_window),
            (l.text("Configured cap","Límite configurado"),c.configured_cap),
            (l.text("Output reserve","Reserva de salida"),Some(c.output_reserve)),
            (l.text("Safety margin","Margen de seguridad"),Some(c.safety_margin)),
            (if c.excess_input.is_some(){l.text("Excess input","Entrada excedida")}else{l.text("Available input","Entrada disponible")},c.excess_input.or(c.available_input)),
        ]{rows.push(Row::Metric{label:label.into(),value:number(value,l)});}
        rows.push(Row::Heading(l.text("Breakdown by category","Desglose por categoría").into()));
        rows.push(Row::Note{body:l.text("Fragment estimates are not additive.","Las estimaciones de fragmentos no son aditivas.").into(),warning:false});
        for r in &h.categories{
            rows.push(Row::Item{title:format!("{} · {}: {}",category(r.category,l),l.text("Estimated tokens","Tokens estimados"),number(r.estimated_attribution,l)),
                detail:format!("{} {} · {} {} · {} {} · {} {} · {} {}",r.active,l.text("active","activos"),r.archived,l.text("archived","archivados"),
                    r.pinned,l.text("pinned","fijados"),r.stale,l.text("stale","obsoletos"),r.unknown_active_items,l.text("unmeasured","sin medir"))});
        }
        rows.push(Row::Note{body:format!("{}: {} · {}: {} · {}: {}",l.text("Archived","Archivados"),h.archived_count,
            l.text("Events","Eventos"),h.event_count,l.text("Revision","Revisión"),h.revision),warning:false});
        rows
    }
}
/// Construct in the active Floem reactive scope. The host retains this
/// handle to invalidate cached metadata immediately on revocation/logout.
pub struct ContextPanel<S:PanelSource+'static>{state:RwSignal<State<S>>}
impl<S:PanelSource+'static> Copy for ContextPanel<S>{}
impl<S:PanelSource+'static> Clone for ContextPanel<S>{fn clone(&self)->Self{*self}}
fn color(rgb:u32)->Color{Color::rgb8((rgb>>16)as u8,(rgb>>8)as u8,rgb as u8)}
impl<S:PanelSource+'static> ContextPanel<S>{
    pub fn new(source:S,language:Language,palette:Palette)->Self{
        Self{state:RwSignal::new(State{source,model:PanelModel::default(),tab:Tab::Overview,language,palette})}
    }
    pub fn refresh(self){self.state.update(State::refresh);}
    pub fn invalidate(self){self.state.update(|s|s.model.invalidate());}
    pub fn replace_source(self,source:S){self.state.update(move |s|{s.model.invalidate();s.source=source;});}
    pub fn set_presentation(self,language:Language,palette:Palette){
        self.state.update(move |s|{s.language=language;s.palette=palette;});
    }
    fn control(self,en:&'static str,es:&'static str,action:Action)->impl IntoView + use<S>{
        let model=self.state;
        button(label(move ||model.with(|s|s.language.text(en,es))))
            .keyboard_navigable().disabled(move ||!model.with(|s|s.enabled(action)))
            .action(move ||model.update(|s|if s.enabled(action){s.dispatch(action);}))
            .style(move |style|model.with(|s|{
                let p=s.palette;let selected=matches!(action,Action::Tab(t) if t==s.tab);
                style.padding(7.).border(1.).border_radius(5.)
                    .border_color(color(if selected{p.accent}else{p.border}))
                    .background(color(p.surface)).color(color(if s.enabled(action){p.text}else{p.muted}))
            }))
    }
    pub fn view(self)->impl IntoView + use<S>{
        let model=self.state;
        let rows=dyn_stack(
            move ||model.with(|s|s.rows().into_iter().enumerate().collect::<Vec<_>>()),
            |entry|entry.clone(),
            move |(_,row)|{
                let p=move ||model.with(|s|s.palette);
                match row{
                    Row::Heading(text)=>label(move ||text.clone()).style(move |s|s.font_size(15.).font_bold().color(color(p().text))).into_any(),
                    Row::Note{body,warning}=>label(move ||body.clone()).style(move |s|s.color(color(if warning{p().warning}else{p().muted})).font_size(12.)).into_any(),
                    Row::Metric{label:name,value}=>h_stack((
                        label(move ||name.clone()).style(move |s|s.flex_basis(0.).flex_grow(1.).color(color(p().muted))),
                        label(move ||value.clone()).style(move |s|s.font_bold().color(color(p().text))),
                    )).style(move |s|s.width_full().padding(9.).border(1.).border_radius(5.).border_color(color(p().border)).background(color(p().surface))).into_any(),
                    Row::Item{title,detail}=>v_stack((
                        label(move ||title.clone()).style(move |s|s.font_bold().color(color(p().text))),
                        label(move ||detail.clone()).style(move |s|s.font_size(12.).color(color(p().muted))),
                    )).style(move |s|s.width_full().padding(10.).row_gap(4.).border(1.).border_radius(5.)
                        .border_color(color(p().border)).background(color(p().surface))).into_any(),
                    Row::Occupancy{label:name,value,detail,fill,over}=>{
                        let filled=f32::from(fill.unwrap_or(0));
                        let rest=10_000.-filled;
                        v_stack((
                            label(move ||name.clone()).style(move |s|s.color(color(p().muted))),
                            label(move ||value.clone()).style(move |s|s.font_size(24.).font_bold().color(color(if over{p().warning}else{p().accent}))),
                            h_stack((
                                label(||"").style(move |s|s.flex_basis(0.).flex_grow(filled).height(8.).background(color(if over{p().warning}else{p().accent}))),
                                label(||"").style(move |s|s.flex_basis(0.).flex_grow(rest).height(8.).background(color(p().border))),
                            )).style(|s|s.width_full()),
                            label(move ||detail.clone()).style(move |s|s.font_size(12.).color(color(if over{p().warning}else{p().muted}))),
                        )).style(move |s|s.width_full().padding(14.).row_gap(8.).border(1.).border_radius(8.)
                            .border_color(color(p().border)).background(color(p().surface))).into_any()
                    }
                }
            }
        ).style(|s|s.flex_col().width_full().row_gap(8.));
        let paging=h_stack((
            self.control("Previous","Anterior",Action::Previous),
            label(move ||model.with(|s|s.tab.list().and_then(|l|s.model.range(l))
                .map_or_else(String::new,|(a,b,total)|format!("{a}–{b} / {total}")))),
            self.control("Next","Siguiente",Action::Next),
        )).style(move |s|if model.with(|s|s.tab.list().is_some()&&s.model.header().is_some()){
            s.column_gap(8.).width_full()
        }else{s.hide()});
        v_stack((
            h_stack((label(move ||model.with(|s|s.language.text("Context","Contexto"))).style(|s|s.font_size(20.).font_bold().flex_grow(1.)),
                self.control("Refresh","Actualizar",Action::Refresh))).style(|s|s.width_full().column_gap(8.)),
            h_stack((
                self.control("Overview","Resumen",Action::Tab(Tab::Overview)),
                self.control("Files","Archivos",Action::Tab(Tab::Files)),
                self.control("Skills & instructions","Skills e instrucciones",Action::Tab(Tab::Instructions)),
            )).style(|s|s.width_full().flex_wrap(FlexWrap::Wrap).row_gap(6.).column_gap(6.)),
            scroll(rows).style(|s|s.flex_grow(1.).min_height(0.).width_full()),
            paging,
        )).style(move |s|model.with(|m|s.width_full().height_full().padding(14.).row_gap(10.)
            .background(color(m.palette.canvas)).color(color(m.palette.text))))
    }
}


/// Embeddable workbench mount with a replaceable authenticated source.
/// The owning workbench calls attach on chat selection and detach on
/// logout, lease loss or scope change. Refresh only after host publication.
pub struct WorkbenchContext {
    panel: ContextPanel<WorkbenchSource>,
}
impl WorkbenchContext {
    pub fn new(language: Language, palette: Palette) -> Self {
        Self { panel: ContextPanel::new(WorkbenchSource::default(), language, palette) }
    }
    pub fn attach(&self, source: impl PanelSource + 'static) -> Result<(), ai_context_engine::Error> {
        let mut result = Ok(());
        self.panel.state.update(|state| {
            state.tab = Tab::Overview;
            result = state.model.switch_source(&mut state.source, WorkbenchSource::attached(source));
        });
        result
    }
    pub fn detach(&self) {
        self.panel.state.update(|state| {
            state.tab = Tab::Overview;
            let _ = state.model.switch_source(&mut state.source, WorkbenchSource::default());
        });
    }
    pub fn refresh(&self) { self.panel.refresh(); }
    pub fn set_presentation(&self, language: Language, palette: Palette) {
        self.panel.set_presentation(language, palette);
    }
    pub fn view(&self) -> impl IntoView + use<> {
        self.panel.view()
    }
}
