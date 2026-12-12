//! Window-local catalog navigation over fixed synthetic descriptors.
//! Exactly one workspace and one chat are backed by the existing fixture root.
//! No new root, filesystem search, session creation, rename, delete, or database.
use crate::{Key,Motion,Locale,Panel,Text,unicode};
const MAX_QUERY:usize=128;
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Project {Workbench,Design,Research}
impl Project {
    pub const ALL:[Self;3]=[Self::Workbench,Self::Design,Self::Research];
    pub fn id(self)->&'static str {match self {Self::Workbench=>"fixture-workbench",Self::Design=>"example-design",Self::Research=>"example-research"}}
    pub fn label(self)->Text {match self {Self::Workbench=>Text::LibraryWorkbench,Self::Design=>Text::LibraryDesign,Self::Research=>Text::LibraryResearch}}
    fn bit(self)->u8 {match self {Self::Workbench=>1,Self::Design=>2,Self::Research=>4}}
    pub fn available(self)->bool {self==Self::Workbench}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Conversation {Fixture,Review,Notes,Design,Research}
impl Conversation {
    pub const ALL:[Self;5]=[Self::Fixture,Self::Review,Self::Notes,Self::Design,Self::Research];
    pub fn id(self)->&'static str {match self {Self::Fixture=>"fixture-chat",Self::Review=>"example-review",Self::Notes=>"example-notes",Self::Design=>"example-design-chat",Self::Research=>"example-research-chat"}}
    pub fn label(self)->Text {match self {Self::Fixture=>Text::LibraryFixtureChat,Self::Review=>Text::LibraryReviewChat,Self::Notes=>Text::LibraryNotesChat,Self::Design=>Text::LibraryDesignChat,Self::Research=>Text::LibraryResearchChat}}
    pub fn project(self)->Project {match self {Self::Fixture|Self::Review|Self::Notes=>Project::Workbench,Self::Design=>Project::Design,Self::Research=>Project::Research}}
    pub fn available(self)->bool {self==Self::Fixture}
    pub fn archived(self)->bool {self==Self::Notes}
    fn bit(self)->u8 {match self {Self::Fixture=>1,Self::Review=>2,Self::Notes=>4,Self::Design=>8,Self::Research=>16}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum LibraryView {#[default] Projects,History,Navigation}
impl LibraryView {
    pub const ALL:[Self;3]=[Self::Projects,Self::History,Self::Navigation];
    pub fn id(self)->&'static str {match self {Self::Projects=>"library-projects",Self::History=>"library-history",Self::Navigation=>"library-navigation"}}
    pub fn label(self)->Text {match self {Self::Projects=>Text::LibraryProjects,Self::History=>Text::LibraryHistory,Self::Navigation=>Text::LibraryNavigation}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash,Default)]
pub enum LibraryFilter {#[default] All,Favorites,Available,Archived}
impl LibraryFilter {
    pub const ALL:[Self;4]=[Self::All,Self::Favorites,Self::Available,Self::Archived];
    pub fn id(self)->&'static str {match self {Self::All=>"library-all",Self::Favorites=>"library-favorites",Self::Available=>"library-available",Self::Archived=>"library-archived"}}
    pub fn label(self)->Text {match self {Self::All=>Text::AgentAll,Self::Favorites=>Text::LibraryFavorites,Self::Available=>Text::LibraryAvailable,Self::Archived=>Text::LibraryArchived}}
}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum LibraryDetail {Project(Project),Conversation(Conversation)}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum LibraryCommand {View(LibraryView),Filter(LibraryFilter),ProjectScope(Option<Project>),Inspect(LibraryDetail),Favorite,Back,ClearQuery,Open(Panel)}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub struct LibraryToken {pub revision:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct LibraryLine {pub text:String,pub command:Option<LibraryCommand>}
impl LibraryLine {
    fn plain(text:impl Into<String>)->Self {Self{text:text.into(),command:None}}
    fn action(text:impl Into<String>,command:LibraryCommand)->Self {Self{text:text.into(),command:Some(command)}}
}
#[derive(Default)]
pub(crate) struct LibraryState {
    pub view:LibraryView,
    pub filter:LibraryFilter,
    pub scope:Option<Project>,
    pub detail:Option<LibraryDetail>,
    pub revision:u64,
    query:String,
    selected:Option<Panel>,
    project_favorites:u8,
    chat_favorites:u8,
}
impl LibraryState {
    pub fn advance(&mut self)->bool {let Some(next)=self.revision.checked_add(1) else{return false;};self.revision=next;true}
    pub fn enter(&mut self) {let _=self.advance();self.selected=None;}
    pub fn query(&self)->&str {&self.query}
    pub fn open_navigation(&mut self)->bool {
        if !self.advance(){return false;}
        self.view=LibraryView::Navigation;self.detail=None;self.filter=LibraryFilter::All;self.scope=None;self.query.clear();self.selected=None;true
    }
    pub fn selected_panel(&self,locale:Locale)->Option<Panel>{
        if self.view!=LibraryView::Navigation||self.detail.is_some(){return None;}
        self.selected.filter(|&p|self.can_open(p,locale))
    }
    fn move_selection(&mut self,motion:Motion)->bool{
        if self.view!=LibraryView::Navigation||self.detail.is_some(){return false;}
        // Panel matching is bilingual and independent of the current locale.
        let results=crate::PANELS.into_iter().filter(|&p|self.can_open(p,Locale::En)).collect::<Vec<_>>();
        let current=self.selected.and_then(|p|results.iter().position(|&r|r==p));
        let next=match motion{
            Motion::Down=>current.map_or(Some(0),|i|i.checked_add(1)),
            Motion::Up=>match current{Some(i)=>i.checked_sub(1),None=>results.len().checked_sub(1)},
            Motion::Home=>Some(0),
            Motion::End=>results.len().checked_sub(1),
            _=>None,
        }.and_then(|i|results.get(i).copied());
        let Some(next)=next else{return false;};
        if self.selected==Some(next){return false;}
        self.selected=Some(next);true
    }
    pub fn unique_panel(&self,locale:Locale)->Option<Panel>{
        if self.view!=LibraryView::Navigation||self.detail.is_some()||self.query.trim().is_empty(){return None;}
        let mut matches=crate::PANELS.into_iter().filter(|&p|self.can_open(p,locale));
        let first=matches.next()?;matches.next().is_none().then_some(first)
    }
    pub fn token(&self)->Option<LibraryToken> {
        (self.revision!=u64::MAX && self.detail.is_none()).then_some(LibraryToken{revision:self.revision})
    }
    pub fn key(&mut self,token:LibraryToken,key:Key<'_>)->bool {
        if self.token()!=Some(token) {return false;}
        match key {
            Key::Insert(s)|Key::Paste(s)=>{
                if s.is_empty() || s.chars().any(char::is_control) || self.query.len().saturating_add(s.len())>MAX_QUERY {return false;}
                self.query.push_str(s);self.selected=None;
            }
            Key::Backspace=>{
                if self.query.is_empty(){return false;}
                self.query.truncate(unicode::previous(&self.query,self.query.len()));self.selected=None;
            }
            Key::Escape=>{
                if self.query.is_empty()&&self.selected.is_none(){return false;}
                self.query.clear();self.selected=None;
            }
            Key::Move(motion,false)=>if !self.move_selection(motion){return false;},
            _=>return false,
        }
        self.advance()
    }
    fn matches_query(&self,id:&str,label:&str)->bool {
        let q=self.query.trim().to_lowercase();
        q.is_empty() || id.contains(&q) || label.to_lowercase().contains(&q)
    }
    pub fn favorite(&self,detail:LibraryDetail)->bool {
        match detail {LibraryDetail::Project(p)=>self.project_favorites&p.bit()!=0,LibraryDetail::Conversation(c)=>self.chat_favorites&c.bit()!=0}
    }
    fn project_visible(&self,p:Project,locale:Locale)->bool {
        self.matches_query(p.id(),locale.text(p.label())) && match self.filter {
            LibraryFilter::All=>true,LibraryFilter::Favorites=>self.favorite(LibraryDetail::Project(p)),LibraryFilter::Available=>p.available(),LibraryFilter::Archived=>false,
        }
    }
    fn chat_visible(&self,c:Conversation,locale:Locale)->bool {
        if self.scope.is_some_and(|p|p!=c.project()) {return false;}
        if !self.matches_query(c.id(),locale.text(c.label())) && !self.matches_query(c.project().id(),locale.text(c.project().label())) {return false;}
        match self.filter {
            LibraryFilter::All=>!c.archived(),LibraryFilter::Favorites=>self.favorite(LibraryDetail::Conversation(c)),
            LibraryFilter::Available=>c.available(),LibraryFilter::Archived=>c.archived(),
        }
    }
    fn navigable(panel:Panel)->bool {panel!=Panel::Library}
    pub fn can_open(&self,panel:Panel,_locale:Locale)->bool {
        match self.detail {
            Some(LibraryDetail::Project(p))=>p.available() && matches!(panel,Panel::Explorer|Panel::Changes|Panel::Terminal|Panel::Chat),
            Some(LibraryDetail::Conversation(c))=>c.available() && panel==Panel::Chat,
            None=>self.view==LibraryView::Navigation && Self::navigable(panel) && crate::navigation::matches_panel(panel,&self.query),
        }
    }
    pub fn allowed(&self,command:LibraryCommand,locale:Locale)->bool {
        if self.revision==u64::MAX {return false;}
        match command {
            LibraryCommand::View(view)=>view!=self.view || self.detail.is_some(),
            LibraryCommand::Filter(filter)=>self.detail.is_none() && self.view!=LibraryView::Navigation && self.filter!=filter && (filter!=LibraryFilter::Archived || self.view==LibraryView::History),
            LibraryCommand::ProjectScope(scope)=>self.view==LibraryView::History && self.detail.is_none() && scope!=self.scope,
            LibraryCommand::Inspect(LibraryDetail::Project(p))=>self.view==LibraryView::Projects && self.detail.is_none() && self.project_visible(p,locale),
            LibraryCommand::Inspect(LibraryDetail::Conversation(c))=>self.view==LibraryView::History && self.detail.is_none() && self.chat_visible(c,locale),
            LibraryCommand::Favorite|LibraryCommand::Back=>self.detail.is_some(),
            LibraryCommand::ClearQuery=>self.detail.is_none() && (!self.query.is_empty()||self.selected.is_some()),
            LibraryCommand::Open(panel)=>self.can_open(panel,locale),
        }
    }
    pub fn apply(&mut self,command:LibraryCommand,locale:Locale)->bool {
        if !self.allowed(command,locale) || !self.advance() {return false;}
        match command {
            LibraryCommand::View(view)=>{self.view=view;self.detail=None;self.filter=LibraryFilter::All;self.scope=None;self.query.clear();self.selected=None;}
            LibraryCommand::Filter(filter)=>self.filter=filter,
            LibraryCommand::ProjectScope(scope)=>self.scope=scope,
            LibraryCommand::Inspect(detail)=>self.detail=Some(detail),
            LibraryCommand::Favorite=>match self.detail {
                Some(LibraryDetail::Project(p))=>self.project_favorites^=p.bit(),
                Some(LibraryDetail::Conversation(c))=>self.chat_favorites^=c.bit(),None=>return false,
            },
            LibraryCommand::Back=>self.detail=None,
            LibraryCommand::ClearQuery=>{self.query.clear();self.selected=None;},
            LibraryCommand::Open(_)=>{}, // Model dispatch alone handles existing panel navigation.
        }
        true
    }
    pub fn lines(&self,locale:Locale)->Vec<LibraryLine> {
        let t=|key|locale.text(key);
        let mut lines=vec![LibraryLine::plain(t(Text::LibraryNotice))];
        if let Some(detail)=self.detail {
            let (id,label,available)=match detail {LibraryDetail::Project(p)=>(p.id(),p.label(),p.available()),LibraryDetail::Conversation(c)=>(c.id(),c.label(),c.available())};
            lines.push(LibraryLine::plain(format!("{} · {id}",t(label))));
            lines.push(LibraryLine::plain(t(if available{Text::LibraryFixtureAvailable}else{Text::LibraryMetadataOnly})));
            lines.push(LibraryLine::plain(format!("{}: {}",t(Text::LibraryFavorites),if self.favorite(detail){"★"}else{"—"})));
            if let LibraryDetail::Conversation(c)=detail {
                lines.push(LibraryLine::plain(format!("{}: {}",t(Text::LibraryProjects),t(c.project().label()))));
                lines.push(LibraryLine::plain(format!("{} / {} / {}: {}",t(Text::AgentModel),t(Text::ContextTokens),t(Text::AgentSampleTime),t(Text::ContextUnknown))));
                if c.archived(){lines.push(LibraryLine::plain(t(Text::LibraryArchived)));}
            } else {
                lines.push(LibraryLine::plain(format!("{} / {}: {}",t(Text::LibraryRoot),t(Text::LibraryRevision),t(Text::ContextUnknown))));
            }
            if available {
                for panel in [Panel::Explorer,Panel::Chat,Panel::Changes,Panel::Terminal] {
                    if self.can_open(panel,locale) {
                        lines.push(LibraryLine::action(format!("{} · {}",t(Text::LibraryOpen),locale.panel(panel)),LibraryCommand::Open(panel)));
                    }
                }
            }
        } else {
            let start=lines.len();
            match self.view {
                LibraryView::Projects=>for p in Project::ALL {
                    if self.project_visible(p,locale) {
                        let d=LibraryDetail::Project(p);let marker=if self.favorite(d){"★ "}else{""};
                        lines.push(LibraryLine::action(format!("{marker}{} · {}",t(p.label()),t(if p.available(){Text::LibraryFixtureAvailable}else{Text::LibraryMetadataOnly})),LibraryCommand::Inspect(d)));
                    }
                },
                LibraryView::History=>for c in Conversation::ALL {
                    if self.chat_visible(c,locale) {
                        let d=LibraryDetail::Conversation(c);let marker=if self.favorite(d){"★ "}else{""};
                        lines.push(LibraryLine::action(format!("{marker}{} · {} · {}",t(c.label()),t(c.project().label()),t(if c.available(){Text::LibraryFixtureAvailable}else{Text::LibraryMetadataOnly})),LibraryCommand::Inspect(d)));
                    }
                },
                LibraryView::Navigation=>for panel in crate::PANELS {
                    if self.can_open(panel,locale) {
                        let marker=if self.selected_panel(locale)==Some(panel){"▸ "}else{""};
                        lines.push(LibraryLine::action(format!("{marker}{} · {} · {}",locale.text(crate::NavGroup::for_panel(panel).label()),locale.panel(panel),locale.description(panel)),LibraryCommand::Open(panel)));
                    }
                },
            }
            let count=lines.len()-start;
            if count==0 {lines.push(LibraryLine::plain(t(Text::NoMatches)));}
            lines.push(LibraryLine::plain(format!("{}: {count}",t(Text::Rows))));
        }
        lines
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_backed_fixture_has_open_actions_and_no_arbitrary_paths() {
        let mut s=LibraryState::default();let locale=Locale::En;
        assert!(s.apply(LibraryCommand::Inspect(LibraryDetail::Project(Project::Design)),locale));
        assert!(!s.allowed(LibraryCommand::Open(Panel::Chat),locale));
        assert!(s.apply(LibraryCommand::Back,locale));
        assert!(s.apply(LibraryCommand::Inspect(LibraryDetail::Project(Project::Workbench)),locale));
        assert!(s.allowed(LibraryCommand::Open(Panel::Explorer),locale));
        assert!(!s.allowed(LibraryCommand::Open(Panel::Settings),locale));
    }
    #[test]
    fn favorites_and_project_scope_filter_without_moving_data() {
        let mut s=LibraryState::default();let l=Locale::En;
        assert!(s.apply(LibraryCommand::Inspect(LibraryDetail::Project(Project::Design)),l));
        assert!(s.apply(LibraryCommand::Favorite,l));assert!(s.apply(LibraryCommand::Back,l));
        assert!(s.apply(LibraryCommand::Filter(LibraryFilter::Favorites),l));
        assert!(s.project_visible(Project::Design,l));assert!(!s.project_visible(Project::Workbench,l));
        assert!(s.apply(LibraryCommand::View(LibraryView::History),l));
        assert!(s.apply(LibraryCommand::ProjectScope(Some(Project::Research)),l));
        assert!(s.chat_visible(Conversation::Research,l));assert!(!s.chat_visible(Conversation::Fixture,l));
    }
    #[test]
    fn archived_metadata_is_not_openable() {
        let mut s=LibraryState::default();let l=Locale::En;
        assert!(s.apply(LibraryCommand::View(LibraryView::History),l));
        assert!(!s.chat_visible(Conversation::Notes,l));
        assert!(s.apply(LibraryCommand::Filter(LibraryFilter::Archived),l));
        assert!(s.apply(LibraryCommand::Inspect(LibraryDetail::Conversation(Conversation::Notes)),l));
        assert!(!s.allowed(LibraryCommand::Open(Panel::Chat),l));
    }
    #[test]
    fn query_is_bounded_unicode_and_revision_scoped() {
        let mut s=LibraryState::default();let l=Locale::Es;
        let token=s.token().expect("query");
        assert!(!s.key(token,Key::Paste(&"a".repeat(MAX_QUERY+1))));
        assert!(!s.key(token,Key::Paste("a\nb")));
        assert!(s.key(token,Key::Insert("diseño")));
        assert!(!s.key(token,Key::Backspace));assert!(s.project_visible(Project::Design,l));
        let token=s.token().expect("query");assert!(s.key(token,Key::Backspace));assert_eq!(s.query(),"diseñ");
        assert!(s.apply(LibraryCommand::ClearQuery,l));
    }
    #[test]
    fn navigation_cursor_is_explicit_bounded_and_invalidated_by_query(){
        let mut s=LibraryState::default();let locale=Locale::En;
        assert!(s.open_navigation());
        let token=s.token().expect("query");
        assert!(s.key(token,Key::Move(Motion::Down,false)));
        assert_eq!(s.selected_panel(locale),Some(Panel::Overview));
        assert!(!s.key(token,Key::Move(Motion::Down,false)));
        let token=s.token().expect("query");
        assert!(!s.key(token,Key::Move(Motion::Up,false)));
        assert!(s.key(token,Key::Move(Motion::End,false)));
        assert_eq!(s.selected_panel(locale),Some(Panel::Browser));
        let token=s.token().expect("query");
        assert!(!s.key(token,Key::Move(Motion::Down,false)));
        assert!(s.key(token,Key::Insert("runtime")));
        assert!(s.selected_panel(locale).is_none());
        assert!(s.unique_panel(locale).is_none());
        let token=s.token().expect("query");
        assert!(s.key(token,Key::Move(Motion::Down,false)));
        assert!(s.selected_panel(locale).is_some_and(|p|crate::NavGroup::Runtime.panels().contains(&p)));
        let token=s.token().expect("query");
        assert!(s.key(token,Key::Escape));
        assert!(s.query().is_empty()&&s.selected_panel(locale).is_none());
        assert!(s.apply(LibraryCommand::View(LibraryView::Projects),locale));
        let token=s.token().expect("query");
        assert!(!s.key(token,Key::Move(Motion::Down,false)));
    }
    #[test]
    fn navigation_is_filtered_and_cannot_reenter_itself() {
        let mut s=LibraryState::default();let l=Locale::En;
        assert!(s.apply(LibraryCommand::View(LibraryView::Navigation),l));
        assert!(!s.allowed(LibraryCommand::Open(Panel::Library),l));
        let token=s.token().expect("query");assert!(s.key(token,Key::Insert("terminal")));
        assert!(s.allowed(LibraryCommand::Open(Panel::Terminal),l));
        assert!(!s.allowed(LibraryCommand::Open(Panel::Chat),l));
    }
}
