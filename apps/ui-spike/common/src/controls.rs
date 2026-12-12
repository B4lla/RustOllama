//! Shared native control projection and visual tokens. Not an authority check:
//! only the existing model dispatch can validate a revision-bound action.
use crate::{Action,Locale,Palette,Text,DiffCopyToken,DiffSectionToken,TerminalCopyToken,ChatSelectionToken,ChatCodeToken,SourceToken,ConflictToken,ComposerToken,TerminalExportToken};

/// Clipboard effects stay in the native adapter. The model accepts only
/// a token projected from an accepted page or a reviewed selection.
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum ReviewCopy { Diff(DiffCopyToken), DiffSection(DiffSectionToken), Terminal(TerminalCopyToken), Chat(ChatSelectionToken),ChatCode(ChatCodeToken), Document(SourceToken,bool), ObservedDocument(ConflictToken), RecoveryDocument(SourceToken), Draft(ComposerToken), TerminalExport(TerminalExportToken) }
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct CopySpec { pub id:&'static str, pub label:Text, pub token:ReviewCopy }

/// Logical pixels; both adapters use the same compact padding and border.
pub const CONTROL_PADDING:f32=4.;
pub const CONTROL_BORDER:f32=1.;
pub const CONTROL_GAP:f32=4.;

pub(crate) type RawPanelControl=(&'static str,Text,Option<Action>,bool);

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ControlSpec {
    pub id:&'static str,
    pub label:Text,
    pub action:Option<Action>,
    pub selected:bool,
}
impl From<RawPanelControl> for ControlSpec {
    fn from((id,label,action,selected):RawPanelControl)->Self{Self{id,label,action,selected}}
}
impl ControlSpec {
    pub fn state(self)->ControlState{ControlState::new(self.action.is_some(),self.selected)}
    pub fn caption(self,locale:Locale)->String{self.state().caption(locale.text(self.label))}
}

#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct ControlState {pub enabled:bool,pub selected:bool}
impl ControlState {
    pub const fn new(enabled:bool,selected:bool)->Self{Self{enabled,selected}}
    /// A mark is deliberately independent of color and remains visible on
    /// a selected, currently unavailable control (e.g. the active view).
    pub fn caption(self,label:&str)->String{if self.selected{format!("✓ {label}")}else{label.into()}}
    pub const fn visual(self,p:Palette)->ControlVisual{
        ControlVisual{
            background:if self.selected{p.selected}else{p.control},
            foreground:if self.enabled||self.selected{p.text}else{p.disabled},
            border:p.border,
            focus_border:p.accent,
        }
    }
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct ControlVisual {pub background:u32,pub foreground:u32,pub border:u32,pub focus_border:u32}

#[cfg(test)]
mod tests{
    use super::*;
    use crate::{Panel,Theme};
    #[test]
    fn disabled_selection_remains_legible_without_action(){
        for theme in [Theme::Light,Theme::Dark]{
            let p=theme.palette();
            let disabled=ControlState::new(false,false);
            let current=ControlState::new(false,true);
            assert_eq!(disabled.visual(p).foreground,p.disabled);
            assert_eq!(current.visual(p).foreground,p.text);
            assert_eq!(current.visual(p).background,p.selected);
            assert_eq!(current.caption("Tab"),"✓ Tab");
            assert!(!current.enabled);
            assert_eq!(disabled.caption("Tab"),"Tab");
        }
    }
    #[test]
    fn interactive_states_share_the_same_geometry_and_focus_token(){
        for theme in [Theme::Light,Theme::Dark]{
            let p=theme.palette();
            for selected in [false,true]{
                let s=ControlState::new(true,selected);let v=s.visual(p);
                assert_eq!(v.foreground,p.text);
                assert_eq!(v.background,if selected{p.selected}else{p.control});
                assert_eq!(v.border,p.border);
                assert_eq!(v.focus_border,p.accent);
                assert_ne!(v.border,v.focus_border);
            }
        }
        assert_eq!((CONTROL_PADDING,CONTROL_BORDER,CONTROL_GAP),(4.,1.,4.));
    }
    #[test]
    fn spec_keeps_optional_action_and_localized_caption(){
        let a=Action::Select(Panel::Overview);
        let spec=ControlSpec::from(("example",Text::Overview,Some(a),false));
        assert_eq!(spec.action,Some(a));assert!(spec.state().enabled);
        assert_eq!(spec.caption(Locale::Es),Locale::Es.text(Text::Overview));
        let blocked=ControlSpec::from(("example",Text::Overview,None,true));
        assert_eq!(blocked.action,None);assert!(!blocked.state().enabled);
        assert_eq!(blocked.caption(Locale::En),format!("✓ {}",Locale::En.text(Text::Overview)));
    }
}
