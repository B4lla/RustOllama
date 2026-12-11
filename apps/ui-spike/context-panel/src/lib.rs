//! Native, embeddable GPUI context inspector for the F07 dashboard.
//! This is an isolated UI candidate, not a choice of the final workbench.
//! The caller supplies an authenticated in-process PanelSource and notifies
//! the view on scope changes/revocation. No IPC, file access or model calls.
use ai_context_engine::selection::{
    dashboard::{ContextStatus, Entry, Header, Provenance},
    panel_view::{List, PanelModel, PanelSource},
};
use gpui::{div, prelude::*, px, relative, rgb, Context, FontWeight, KeyDownEvent, Window};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Language { English, Spanish }
impl Language {
    fn text(self, en: &'static str, es: &'static str) -> &'static str {
        match self { Self::English => en, Self::Spanish => es }
    }
}
#[derive(Clone, Copy)]
pub struct Palette {
    pub canvas: u32,
    pub surface: u32,
    pub border: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub warning: u32,
}
impl Palette {
    pub const LIGHT: Self = Self { canvas:0xf7f7f8, surface:0xffffff, border:0xd9dce1, text:0x20242a,
        muted:0x535b66, accent:0x335d88, warning:0x9b432f };
    pub const DARK: Self = Self { canvas:0x1b1d21, surface:0x23262b, border:0x42464d, text:0xe9ebee,
        muted:0xb1b7c1, accent:0x8db7e5, warning:0xf0a28e };
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab { Overview, Files, Instructions }
impl Tab {
    fn list(self) -> Option<List> {
        match self { Self::Overview=>None, Self::Files=>Some(List::Files), Self::Instructions=>Some(List::Instructions) }
    }
}
#[derive(Clone, Copy)]
enum Action { Tab(Tab), Refresh, Previous, Next }

pub struct ContextPanel<S: PanelSource + 'static> {
    source: S,
    model: PanelModel,
    tab: Tab,
    language: Language,
    palette: Palette,
}
impl<S: PanelSource + 'static> ContextPanel<S> {
    pub fn new(source: S, language: Language, palette: Palette) -> Self {
        // Host refreshes explicitly. Opening or painting a view performs no I/O.
        Self { source, model:PanelModel::default(), tab:Tab::Overview, language, palette }
    }
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let _ = self.model.refresh(&mut self.source);
        cx.notify();
    }
    pub fn invalidate(&mut self, cx: &mut Context<Self>) {
        self.model.invalidate();
        cx.notify();
    }
    pub fn set_presentation(&mut self, language: Language, palette: Palette, cx: &mut Context<Self>) {
        self.language=language; self.palette=palette; cx.notify();
    }
    /// Replacing the backend invalidates every cached row and cursor.
    pub fn replace_source(&mut self, source:S, cx:&mut Context<Self>) {
        self.source=source; self.invalidate(cx);
    }
    fn dispatch(&mut self, action:Action, cx:&mut Context<Self>) {
        match action {
            Action::Tab(tab) => { self.tab=tab; self.refresh(cx); }
            Action::Refresh => self.refresh(cx),
            Action::Previous | Action::Next => {
                if let Some(list)=self.tab.list() {
                    let _=self.model.move_page(&mut self.source,list,matches!(action,Action::Next));
                }
                cx.notify();
            }
        }
    }
    fn control(&self,id:&'static str,label:&'static str,action:Action,enabled:bool,selected:bool,cx:&mut Context<Self>) -> impl IntoElement + use<S> {
        let p=self.palette;
        let button=div().id(id).px(px(10.)).py(px(6.)).rounded(px(5.))
            .border_1().border_color(rgb(if selected{p.accent}else{p.border}))
            .bg(rgb(p.surface)).text_color(rgb(if enabled{p.text}else{p.muted})).child(label);
        if enabled {
            button.tab_index(0).cursor_pointer().in_focus(move |style|style.border_color(rgb(p.accent)))
                .on_click(cx.listener(move |this,_,_,cx|this.dispatch(action,cx)))
                .on_key_down(cx.listener(move |this,event:&KeyDownEvent,_,cx|{
                    if matches!(event.keystroke.key.as_str(),"enter"|"space"){
                        this.dispatch(action,cx); cx.stop_propagation();
                    }
                }))
        } else { button }
    }
}
fn number(n:Option<u64>, language:Language)->String {
    n.map_or_else(||language.text("Unknown","Desconocido").to_owned(),|v|v.to_string())
}
fn category(value:&str, l:Language)->String {
    let text=match value {
        "system"=>l.text("System","Sistema"), "policy"=>l.text("Policies","Políticas"),
        "objective"=>l.text("Objective","Objetivo"), "user"=>l.text("User","Usuario"),
        "project_instructions"=>l.text("Project instructions","Instrucciones del proyecto"),
        "skill"=>l.text("Skills","Skills"), "tool_schema"=>l.text("Tool schemas","Esquemas de herramientas"),
        "history"=>l.text("History","Historial"), "file"=>l.text("Files","Archivos"),
        "attachment"=>l.text("Attachments","Adjuntos"), "tool_call"=>l.text("Tool calls","Llamadas"),
        "tool_result"=>l.text("Tool results","Resultados"), "memory"=>l.text("Memory","Memoria"),
        "summary"=>l.text("Summaries","Resúmenes"), "overhead"=>l.text("Overhead","Sobrecarga"),
        "decision"=>l.text("Decisions","Decisiones"), "pending"=>l.text("Pending","Pendientes"),
        "evidence"=>l.text("Evidence","Evidencias"), "approval"=>l.text("Approvals","Aprobaciones"),
        "revision"=>l.text("Revisions","Revisiones"), _=>return value.to_owned(),
    };text.to_owned()
}
fn title(entry:&Entry,l:Language)->String {
    match &entry.provenance{
        Provenance::Unknown=>format!("{} · {}",entry.id,l.text("Unknown origin","Origen desconocido")),
        Provenance::File{relative_label,first_line,last_line,..}=>match (first_line,last_line){
            (Some(a),Some(b))=>format!("{relative_label}:{a}–{b}"),_=>relative_label.clone(),
        },
        Provenance::Attachment{label}|Provenance::Instruction{label}=>label.clone(),
        Provenance::Skill{name,version}=>format!("{name} · {}",version.as_deref().unwrap_or(l.text("Unknown version","Versión desconocida"))),
        Provenance::SkillResource{name,relative_label,version}=>format!("{name} / {relative_label} · {}",version.as_deref().unwrap_or(l.text("Unknown version","Versión desconocida"))),
    }
}
fn metric(label:&'static str,value:String,p:Palette)->impl IntoElement {
    div().flex().flex_col().flex_1().min_w_0().gap(px(4.)).p(px(12.))
        .rounded(px(6.)).border_1().border_color(rgb(p.border)).bg(rgb(p.surface))
        .child(div().text_sm().text_color(rgb(p.muted)).child(label))
        .child(div().text_lg().font_weight(FontWeight::BOLD).child(value))
}
fn overview(h:&Header,l:Language,p:Palette)->impl IntoElement {
    let c=&h.context;
    let basis=c.occupancy_basis_points.as_deref().and_then(|v|v.parse::<u128>().ok());
    let usage=basis.map_or_else(||l.text("Not measured","Sin medición").to_owned(),|b|format!("{}.{:02}%",b/100,b%100));
    let color=if c.status==ContextStatus::OverBudget{p.warning}else{p.accent};
    let mut bar=div().h(px(8.)).w_full().rounded(px(4.)).bg(rgb(p.border));
    if let Some(b)=basis{
        bar=bar.child(div().h_full().w(relative((b.min(10_000) as f32)/10_000.)).rounded(px(4.)).bg(rgb(color)));
    }
    let status=match c.status{
        ContextStatus::Unknown=>l.text("No exact tokenizer receipt","No hay recuento exacto del tokenizador"),
        ContextStatus::WithinBudget=>l.text("Within input budget","Dentro del presupuesto de entrada"),
        ContextStatus::OverBudget=>l.text("Input budget exceeded","Presupuesto de entrada superado"),
    };
    let usage_card=div().flex().flex_col().gap(px(8.)).p(px(16.)).rounded(px(8.))
        .border_1().border_color(rgb(p.border)).bg(rgb(p.surface))
        .child(div().text_sm().text_color(rgb(p.muted)).child(l.text("Context occupancy","Ocupación del contexto")))
        .child(div().flex().items_center().justify_between().child(div().text_xl().font_weight(FontWeight::BOLD).text_color(rgb(color)).child(usage))
            .child(format!("{} / {}",number(c.measured_input,l),c.effective_input)))
        .child(bar).child(div().text_sm().text_color(rgb(color)).child(status));
    let limits=div().flex().flex_col().gap(px(8.))
        .child(div().flex().gap(px(8.))
            .child(metric(l.text("Session window","Ventana de sesión"),c.session_window.to_string(),p))
            .child(metric(l.text("Effective input","Entrada efectiva"),c.effective_input.to_string(),p)))
        .child(div().flex().gap(px(8.))
            .child(metric(l.text("Declared model limit","Límite declarado del modelo"),number(c.declared_model_window,l),p))
            .child(metric(l.text("Runtime slot limit","Límite del slot del runtime"),number(c.reported_runtime_window,l),p)))
        .child(div().flex().gap(px(8.))
            .child(metric(l.text("Configured cap","Límite configurado"),number(c.configured_cap,l),p))
            .child(metric(l.text("Output reserve","Reserva de salida"),c.output_reserve.to_string(),p)))
        .child(div().flex().gap(px(8.))
            .child(metric(l.text("Safety margin","Margen de seguridad"),c.safety_margin.to_string(),p))
            .child(metric(if c.excess_input.is_some(){l.text("Excess input","Entrada excedida")}else{l.text("Available input","Entrada disponible")},
                number(c.excess_input.or(c.available_input),l),p)));
    let mut rows=div().flex().flex_col().gap(px(2.));
    for r in &h.categories{
        rows=rows.child(div().flex().flex_col().gap(px(3.)).py(px(8.)).border_b_1().border_color(rgb(p.border))
            .child(div().flex().justify_between().child(category(r.category,l))
                .child(format!("{}: {}",l.text("Estimated tokens","Tokens estimados"),number(r.estimated_attribution,l))))
            .child(div().text_sm().text_color(rgb(p.muted)).child(format!("{} {} · {} {} · {} {} · {} {} · {} {}",
                r.active,l.text("active","activos"),r.archived,l.text("archived","archivados"),r.pinned,l.text("pinned","fijados"),
                r.stale,l.text("stale","obsoletos"),r.unknown_active_items,l.text("unmeasured","sin medir")))));
    }
    div().flex().flex_col().gap(px(12.)).child(usage_card).child(limits)
        .child(div().font_weight(FontWeight::BOLD).child(l.text("Breakdown by category","Desglose por categoría")))
        .child(div().text_sm().text_color(rgb(p.muted)).child(l.text("Fragment estimates are not additive.","Las estimaciones de fragmentos no son aditivas.")))
        .child(rows)
        .child(div().text_sm().text_color(rgb(p.muted)).child(format!("{}: {} · {}: {} · {}: {}",
            l.text("Archived","Archivados"),h.archived_count,l.text("Events","Eventos"),h.event_count,l.text("Revision","Revisión"),h.revision)))
}
impl<S:PanelSource+'static> Render for ContextPanel<S>{
    fn render(&mut self,_window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        let l=self.language;let p=self.palette;
        let mut content=div().flex().flex_col().gap(px(10.));
        if let Some(error)=self.model.error(){
            content=content.child(div().text_color(rgb(p.warning)).child(format!("{} ({error:?})",l.text("Context unavailable. Refresh to retry.","Contexto no disponible. Actualiza para reintentar."))));
        } else if let Some(header)=self.model.header(){
            match self.tab.list(){
                None=>{content=content.child(overview(header,l,p));}
                Some(list)=>{
                    if let Some(page)=self.model.page(list){
                        if page.entries.is_empty(){
                            content=content.child(l.text("No included items","No hay elementos incluidos"));
                        }
                        for row in &page.entries{
                            let mut details=format!("{} · {} B · {}: {}",category(row.category,l),row.bytes,
                                l.text("Estimated tokens","Tokens estimados"),number(row.estimated_tokens,l));
                            if row.pinned{details.push_str(l.text(" · Pinned"," · Fijado"));}
                            if row.critical{details.push_str(l.text(" · Protected"," · Protegido"));}
                            if row.availability=="stale"{details.push_str(l.text(" · Stale"," · Obsoleto"));}
                            content=content.child(div().flex().flex_col().gap(px(4.)).p(px(10.)).rounded(px(5.))
                                .bg(rgb(p.surface)).border_1().border_color(rgb(p.border))
                                .child(div().font_weight(FontWeight::BOLD).child(title(row,l)))
                                .child(div().text_sm().text_color(rgb(p.muted)).child(details)));
                        }
                    }
                    if let Some((a,b,total))=self.model.range(list){
                        content=content.child(div().flex().items_center().gap(px(8.))
                            .child(self.control("context-prev",l.text("Previous","Anterior"),Action::Previous,self.model.has_previous(list),false,cx))
                            .child(format!("{a}–{b} / {total}"))
                            .child(self.control("context-next",l.text("Next","Siguiente"),Action::Next,self.model.has_next(list),false,cx)));
                    }
                }
            }
        }else{content=content.child(l.text("Refresh to load authorized context metadata.","Actualiza para cargar los metadatos de contexto autorizados."));}
        div().id("f07-context-panel").tab_group().size_full().flex().flex_col().gap(px(10.)).p(px(14.))
            .bg(rgb(p.canvas)).text_color(rgb(p.text))
            .child(div().flex().items_center().justify_between()
                .child(div().text_xl().font_weight(FontWeight::BOLD).child(l.text("Context","Contexto")))
                .child(self.control("context-refresh",l.text("Refresh","Actualizar"),Action::Refresh,true,false,cx)))
            .child(div().flex().gap(px(6.))
                .child(self.control("context-overview",l.text("Overview","Resumen"),Action::Tab(Tab::Overview),true,self.tab==Tab::Overview,cx))
                .child(self.control("context-files",l.text("Files","Archivos"),Action::Tab(Tab::Files),true,self.tab==Tab::Files,cx))
                .child(self.control("context-instructions",l.text("Skills & instructions","Skills e instrucciones"),Action::Tab(Tab::Instructions),true,self.tab==Tab::Instructions,cx)))
            .child(div().id("context-scroll").flex_1().min_h_0().overflow_y_scroll().child(content))
    }
}
