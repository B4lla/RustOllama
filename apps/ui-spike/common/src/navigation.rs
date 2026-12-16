//! Shared compact navigation. No executable commands, file search or external effects.
use crate::{Locale,Panel,Text};
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum NavGroup {Home,Code,AI,Runtime,Admin}
impl NavGroup {
    pub const ALL:[Self;5]=[Self::Home,Self::Code,Self::AI,Self::Runtime,Self::Admin];
    pub fn id(self)->&'static str{match self{Self::Home=>"nav-home",Self::Code=>"nav-code",Self::AI=>"nav-ai",Self::Runtime=>"nav-runtime",Self::Admin=>"nav-admin"}}
    pub fn label(self)->Text{match self{Self::Home=>Text::NavHome,Self::Code=>Text::NavCode,Self::AI=>Text::NavAI,Self::Runtime=>Text::NavRuntime,Self::Admin=>Text::NavAdmin}}
    pub fn panels(self)->&'static [Panel]{match self{
        Self::Home=>&[Panel::Overview,Panel::Chat,Panel::Library],
        Self::Code=>&[Panel::Explorer,Panel::Source,Panel::Changes,Panel::Terminal,Panel::Browser],
        Self::AI=>&[Panel::Context,Panel::Visual,Panel::Agents,Panel::Studio],
        Self::Runtime=>&[Panel::Models,Panel::Providers,Panel::Jobs,Panel::Cluster,Panel::Performance],
        Self::Admin=>&[Panel::Settings,Panel::Security,Panel::Audit],
    }}
    pub fn landing(self)->Panel{match self{Self::Home=>Panel::Overview,Self::Code=>Panel::Explorer,Self::AI=>Panel::Context,Self::Runtime=>Panel::Models,Self::Admin=>Panel::Settings}}
    pub fn for_panel(panel:Panel)->Self{match panel{
        Panel::Overview|Panel::Chat|Panel::Library=>Self::Home,
        Panel::Explorer|Panel::Source|Panel::Changes|Panel::Terminal|Panel::Browser=>Self::Code,
        Panel::Context|Panel::Visual|Panel::Agents|Panel::Studio=>Self::AI,
        Panel::Models|Panel::Providers|Panel::Jobs|Panel::Cluster|Panel::Performance=>Self::Runtime,
        Panel::Settings|Panel::Security|Panel::Audit=>Self::Admin,
    }}
}
pub fn has_page_controls(panel:Panel)->bool{matches!(panel,Panel::Explorer|Panel::Source|Panel::Chat|Panel::Changes|Panel::Terminal)}
pub fn has_large_fixture_control(panel:Panel)->bool{matches!(panel,Panel::Explorer|Panel::Source)}
pub fn quick_navigation_shortcut(name:&str,primary:bool,shift:bool,alt:bool)->bool{primary&&!shift&&!alt&&name.eq_ignore_ascii_case("k")}
/// Ctrl/Cmd+PageUp/Down switches tabs; Shift additionally reorders.
/// These combinations are not text motions in the shared editor keyboard map.
pub fn tab_navigation_shortcut(name:&str,primary:bool,shift:bool,alt:bool)->Option<(bool,bool)>{
    if !primary||alt{return None;}
    if name.eq_ignore_ascii_case("pageup"){Some((false,shift))}
    else if name.eq_ignore_ascii_case("pagedown"){Some((true,shift))}
    else{None}
}
fn folded(input:&str)->String{
    input.chars().flat_map(char::to_lowercase).map(|c|match c{'á'|'à'|'ä'=>'a','é'|'è'|'ë'=>'e','í'|'ì'|'ï'=>'i','ó'|'ò'|'ö'=>'o','ú'|'ù'|'ü'=>'u',other=>other}).collect()
}
fn aliases(panel:Panel)->&'static str{match panel{
    Panel::Overview=>"inicio home dashboard resumen",
    Panel::Chat=>"conversation conversación mensaje assistant",
    Panel::Library=>"projects proyectos history historial biblioteca",
    Panel::Explorer=>"files archivos tree árbol",
    Panel::Source=>"editor code código source fuente",
    Panel::Changes=>"git diff patch cambios",
    Panel::Terminal=>"shell consola terminal",
    Panel::Browser=>"web browser navegador localhost preview",
    Panel::Context=>"contexto compaction compactación tokens",
    Panel::Visual=>"visual response diagram diagrama gráfico",
    Panel::Agents=>"agent subagent agentes delegación",
    Panel::Studio=>"skills mcp tools marketplace herramientas",
    Panel::Models=>"gguf model modelo catálogo",
    Panel::Providers=>"codex claude account cuenta proveedor",
    Panel::Jobs=>"scheduler automation automatización programación",
    Panel::Cluster=>"nodes nodos hardware distributed distribuido",
    Panel::Performance=>"benchmark rendimiento memoria vram",
    Panel::Settings=>"preferences configuración ajustes",
    Panel::Security=>"permissions permisos privacy privacidad backup restauración",
    Panel::Audit=>"audit auditoría events eventos logs",
}}
/// All nonempty query terms must match within the fixed catalog; neither user
/// input nor fixture data is interpreted as an executable command.
pub(crate) fn matches_panel(panel:Panel,query:&str)->bool{
    let group=NavGroup::for_panel(panel);
    let corpus=folded(&format!("{} {} {} {} {} {}",panel.label(),Locale::En.panel(panel),Locale::Es.panel(panel),Locale::En.text(group.label()),Locale::Es.text(group.label()),aliases(panel)));
    let q=folded(query);
    q.split_whitespace().all(|term|corpus.contains(term))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn groups_partition_all_panels_exactly_once(){
        for p in crate::PANELS{assert_eq!(NavGroup::ALL.into_iter().filter(|g|g.panels().contains(&p)).count(),1);assert!(NavGroup::for_panel(p).panels().contains(&p));}
        assert_eq!(NavGroup::ALL.iter().map(|g|g.panels().len()).sum::<usize>(),crate::PANELS.len());
        for g in NavGroup::ALL{assert!(g.panels().contains(&g.landing()));assert!(g.panels().len()<=5);}
    }
    #[test]
    fn aliases_are_bilingual_and_terms_are_conjunctive(){
        assert!(matches_panel(Panel::Security,"privacidad backup"));
        assert!(matches_panel(Panel::Settings,"configuracion"));
        assert!(matches_panel(Panel::Providers,"Claude cuenta"));
        assert!(!matches_panel(Panel::Models,"Claude cuenta"));
        assert!(matches_panel(Panel::Browser,"localhost"));
        assert!(!matches_panel(Panel::Browser,"localhost terminal"));
    }
    #[test]
    fn page_controls_are_only_on_paged_views(){
        for p in crate::PANELS{
            assert_eq!(has_page_controls(p),matches!(p,Panel::Explorer|Panel::Source|Panel::Chat|Panel::Changes|Panel::Terminal));
            if has_large_fixture_control(p){assert!(has_page_controls(p));}
        }
    }
    #[test]
    fn shortcut_does_not_consume_altgr_shift_or_plain_text(){
        assert!(quick_navigation_shortcut("K",true,false,false));
        assert!(!quick_navigation_shortcut("k",false,false,false));
        assert!(!quick_navigation_shortcut("k",true,true,false));
        assert!(!quick_navigation_shortcut("k",true,false,true));
        assert!(!quick_navigation_shortcut("f",true,false,false));
    }
    #[test]
    fn tab_shortcuts_do_not_capture_plain_page_motions_or_alt(){
        assert_eq!(tab_navigation_shortcut("PageUp",true,false,false),Some((false,false)));
        assert_eq!(tab_navigation_shortcut("pagedown",true,true,false),Some((true,true)));
        assert_eq!(tab_navigation_shortcut("pageup",false,false,false),None);
        assert_eq!(tab_navigation_shortcut("pagedown",true,false,true),None);
        assert_eq!(tab_navigation_shortcut("tab",true,true,false),None);
    }

}
