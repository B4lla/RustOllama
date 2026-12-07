//! Shared view model for F00a's two native candidates; edits remain in memory.
//! Only generated synthetic fixtures are supported. No product DB, IPC or processes.
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use ai_performance::{DIFF_LINES, FILE_COUNT, MESSAGE_COUNT, SOURCE_BYTES, TERMINAL_LINES};

mod editor;
pub use editor::{EditCommand, EditError, TabView, MAX_TABS, MAX_BUFFER_BYTES};
use editor::{Content, Loaded, Tabs};
mod presentation;
pub use presentation::{Locale, Theme, Preferences, Text, Palette, SPACE_SMALL, SPACE, PADDING, NAV_WIDTH, CONTEXT_WIDTH, CONTROL_RADIUS};
mod diff;
pub use diff::{DiffKind, DiffLine, DiffSummary, DiffJump, DiffMode, DiffFile, DiffCopyToken, DiffCopyScope,DiffSectionToken, MAX_DIFF_FILES};
mod diff_review;
pub use diff_review::{DiffCell, DiffPair};
use diff::Diff;
mod code_view;
pub use code_view::{CodeKind, CodeLine, CodeSpan};
mod input;
mod unicode;
mod composition;
mod native_text;
pub use native_text::{NativeText, utf16_to_byte, byte_to_utf16, utf16_range, byte_range};
mod session;
mod layout;
pub use layout::{LayoutPrefs, LayoutPlan, LayoutCommand, WindowSize, LAYOUT_CONTROLS, MAX_WINDOWS};
use layout::WindowLease;
use session::{Session, SessionStore, TabState, SplitState};
pub use composition::{Composition, MAX_PREEDIT_BYTES};
mod pointer;
pub use pointer::{PointerSelection, SpanHit, span_hits, display_spans};
pub use input::{InputMode, Key, Motion, Selection, keyboard};
mod markdown;
pub use markdown::{ChatMode, ChatRole, ChatMessage, Markdown, Block, BlockKind, InlineKind, InlineSpan,ChatCodeToken,CellAlign};
mod chat_index;
mod chat_review;
mod composer;
mod settings;
mod studio;
mod context_plan;
mod visual;
mod agents_view;
mod library;
mod models_view;
mod jobs_view;
mod cluster_view;
mod performance_view;
mod security_view;
mod providers_view;
mod browser_view;
mod navigation;
mod controls;
mod explorer;
pub use explorer::{ExplorerFilter,ExplorerToken,ExplorerNode};
use explorer::ExplorerPlan;
pub use controls::{ControlSpec,ControlState,ControlVisual,CopySpec,ReviewCopy,CONTROL_PADDING,CONTROL_BORDER,CONTROL_GAP};
use controls::RawPanelControl;
pub use navigation::{NavGroup,has_page_controls,has_large_fixture_control,quick_navigation_shortcut,tab_navigation_shortcut};
pub use browser_view::{BrowserView,BrowserTabId,PageExample,WebPolicyKind,BrowserCommand};
use browser_view::BrowserState;
pub use providers_view::{ProvidersView,ProviderExample,AccountExample,CapabilityExample,ProviderModelExample,ProviderEffortExample,SessionKind,ProviderCommand};
use providers_view::ProvidersState;
pub use security_view::{SecurityView,PermissionKind,IdentityKind,RecoveryExample,ReviewCheck,SecurityCommand};
use security_view::SecurityState;
pub use performance_view::{PerformanceView,SamplePhase,SampleCache,SampleFilter,SampleId,MemoryScenario,MemoryContext,MemoryConcurrency,MemorySize,PerformanceCommand};
use performance_view::PerformanceState;
pub use cluster_view::{ClusterView,NodeFilter,NodeExample,LinkExample,PlacementMode,RoutePreference,PlacementProfile,RemoteWeight,ClusterCommand};
use cluster_view::ClusterState;
pub use jobs_view::{JobsView,JobFilter,JobExample,JobTemplate,Recurrence,Slot,MissedPolicy,ContextMode,JobCommand};
use jobs_view::JobsState;
pub use models_view::{ModelView,ModelFilter,ModelExample,ModelCommand,RequestedBackend,RequestedContext};
use models_view::ModelsState;
mod audit_view;
pub use audit_view::{AuditRun,AuditKind,AuditCommand,AuditToken};
use audit_view::AuditState;
pub use library::{LibraryView,LibraryFilter,LibraryDetail,LibraryCommand,LibraryToken,Project,Conversation};
use library::LibraryState;
pub use agents_view::{AgentView,AgentFilter,AgentCommand,TaskId,TaskState};
use agents_view::AgentState;
pub use visual::{VisualSample, VisualCommand, VisualSort, VisualLine, VisualMark, QuestionState};
use visual::VisualState;
pub use context_plan::{ContextCommand, ContextToken, CompactPolicy};
pub use studio::{StudioSection,StudioItem,Exposure,StudioCommand,StudioToken};
use studio::Studio;
pub use settings::{SettingsSection, SettingsCommand, CatalogEntry, CatalogStatus};
use settings::Settings;
pub use composer::{Route, ContextRef, ComposerToken, ComposeCommand, MAX_DRAFT_BYTES};
use composer::Composer;
pub use chat_review::{ChatScope, ChatToken, ChatCommand,ChatSelectionToken,ChatSelectionCommand};
use chat_review::{ChatReview,ChatSelection};
mod source_index;
mod viewport;
pub use viewport::{RowGeometry,row_geometry,virtual_page_width,flat_page_width,ViewportGeometry,ViewportLanding,ScrollIntent,FLAT_ROW_HEIGHT,raw_lines,PageLanding,Landing,SOURCE_ROW_HEIGHT,RAW_HEADER_HEIGHT,RAW_LINE_HEIGHT,RAW_PADDING};
use source_index::SourceIndex;
mod read_queue;
pub use read_queue::{ReadRequest, ReadCompletion};
use read_queue::{ReadQueue, ReadStore, SourceWork, HistoryKey, HistoryWork, HistoryResult};
use std::sync::atomic::AtomicBool;
use chat_index::ChatIndex;
mod terminal;
pub use terminal::{TerminalColor, TerminalSpan, TerminalStyle};
mod terminal_index;
pub use terminal_index::{TerminalRecording, TerminalToken, TerminalCopyToken, TerminalCommand};
use terminal_index::TerminalIndex;
mod search;
pub use search::{FixtureQuery, Match, SourceToken, MAX_MATCHES, MAX_QUERY_BYTES};

pub const PAGE_SIZE: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitAxis { SideBySide, Stacked }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SplitCommand { Previous, Next, PinActive, Close, Swap }

#[derive(Clone, Copy)]
enum Notice { DirtyClose, TabLimit, EditRejected(EditError) }
impl Notice {
    fn render(self, locale: Locale) -> String {
        match self {
            Self::DirtyClose => locale.text(Text::DirtyClose).into(),
            Self::TabLimit => locale.text(Text::TabLimit).into(),
            Self::EditRejected(error) => format!("{}: {error:?}", locale.text(Text::EditRejected)),
        }
    }
}

struct Split {
    axis: SplitAxis,
    tab: u64,
    start: usize,
    generation: u64,
    observed_revision: u64,
}
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const MAX_SOURCE_LINES: usize = SOURCE_BYTES; // minimum one byte per physical line
const FOLDER_COUNT: usize = 100;
const FILES_PER_FOLDER: usize = FILE_COUNT / FOLDER_COUNT;
const MAX_TREE_ROWS: usize = FOLDER_COUNT + FILE_COUNT;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel { Overview, Chat, Explorer, Source, Changes, Terminal, Settings, Studio, Context, Visual, Agents, Library, Audit, Models, Jobs, Cluster, Performance, Security, Providers, Browser }

pub const PANELS: [Panel; 20] = [
    Panel::Overview, Panel::Chat, Panel::Explorer, Panel::Source, Panel::Changes, Panel::Terminal, Panel::Settings, Panel::Studio, Panel::Context, Panel::Visual, Panel::Agents, Panel::Library, Panel::Audit, Panel::Models, Panel::Jobs, Panel::Cluster, Panel::Performance, Panel::Security, Panel::Providers, Panel::Browser,
];

impl Panel {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Chat => "Chat",
            Self::Explorer => "Explorer",
            Self::Source => "Source",
            Self::Changes => "Changes",
            Self::Terminal => "Terminal",
            Self::Settings => "Settings",
            Self::Studio => "Studio",
            Self::Context => "Context",
            Self::Visual => "Visual",
            Self::Agents => "Agents",
            Self::Library => "Library",
            Self::Models => "Models",
            Self::Jobs => "Jobs",
            Self::Cluster => "Cluster",
            Self::Performance => "Performance",
            Self::Security => "Security",
            Self::Providers => "Providers",
            Self::Browser => "Browser",
            Self::Audit => "Audit",
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Overview => "No runtime, browser, provider or terminal process is started.",
            Self::Chat => "Indexed synthetic JSONL messages; rendered Markdown or source.",
            Self::Explorer => "Expandable fixture folders; metadata for the current page only.",
            Self::Source => "Fixture source tabs; memory-only edits, no save.",
            Self::Changes => "Unified diff source; no patch application.",
            Self::Terminal => "Recorded ANSI fixture; no PTY or command execution.",
            Self::Settings => "Local presentation settings and disconnected catalog.",
            Self::Studio => "Fixture skills, disconnected marketplace and requested toolset.",
            Self::Context => "Draft-only context selection and requested compaction policy.",
            Self::Visual => "Validated native visual response fixtures.",
            Self::Agents => "Synthetic task tree, dependencies and approval inspection.",
            Self::Library => "Fixture project catalog, conversation metadata and panel navigation.",
            Self::Models => "Synthetic model catalog, comparison and offline load request.",
            Self::Jobs => "Synthetic jobs, history and offline schedule preview.",
            Self::Cluster => "Offline node inventory, link map and placement request.",
            Self::Performance => "Synthetic benchmark comparison, memory budgets and diagnostics.",
            Self::Security => "Policy, identity and offline recovery review.",
            Self::Providers => "Offline accounts, capabilities and session routing preview.",
            Self::Browser => "Offline browser tabs, local preview and web permission review.",
            Self::Audit => "Synthetic read-only run timeline and diagnostics.",
        }
    }
}

/// Destructive operations are reviewed against a bounded window-local snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CloseScope { Tab(u64), Others(u64), AllTabs, Discard(u64), Window }
#[derive(Debug, Clone, PartialEq, Eq)]
struct CloseSnapshot {
    panel: Panel,
    active: Option<u64>,
    tabs: Vec<(SourceToken, bool)>,
    targets: Vec<SourceToken>,
    dirty: usize,
    composer: Option<(u64, bool)>,
    studio: Option<(u64, bool)>,
}
struct CloseReview { id: u64, scope: CloseScope, snapshot: CloseSnapshot }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Select(Panel), OpenNavigation, ReturnNavigation{revision:u64}, Previous, Next, Refresh,
    ToggleFolder(usize),
    ExplorerFilter { revision:u64, filter:ExplorerFilter },
    ExplorerClear { revision:u64 },
    ExplorerEdge { revision:u64, start:usize, last:bool },
    ExplorerOpen { revision:u64,start:usize,node:ExplorerNode },
    RevealSource { tab:SourceToken },
    OpenFile { folder: usize, file: usize },
    OpenLargeSource,
    SelectTab(u64), CloseTab(u64),
    RequestClose(CloseScope), ConfirmClose(u64), CancelClose(u64),
    StepTab { from:u64, to:u64, forward:bool },
    MoveTab { id:u64, neighbor:u64, forward:bool },
    Edit { tab: u64, revision: u64, command: EditCommand },
    Find { token: SourceToken, query: FixtureQuery },
    MatchStep { token: SourceToken, generation: u64, selected: usize, forward: bool },
    ClearFind { token: SourceToken, generation: u64 },
    GoToLine { token: SourceToken, line: usize },
    ToggleFold { token: SourceToken, line: usize, collapsed: bool },
    SetAllFolds { token:SourceToken, generation:u64, collapse:bool },
    EditorInput { token:SourceToken, find:bool },
    SetSplit(SplitAxis),
    Split { generation: u64, command: SplitCommand },
    SetLocale(Locale), SetTheme(Theme), SaveSession,
    Layout(LayoutCommand), NewWindow,
    SetChatMode(ChatMode),
    Settings { revision: u64, command: SettingsCommand },
    Studio { revision: u64, command: StudioCommand },
    OpenToolset(ComposerToken),
    OpenContext(ComposerToken),
    OpenVisual(ComposerToken),
    Agents {revision:u64,command:AgentCommand},
    Library {revision:u64,command:LibraryCommand},
    Models {revision:u64,command:ModelCommand},
    Jobs {revision:u64,command:JobCommand},
    Cluster {revision:u64,command:ClusterCommand},
    Performance {revision:u64,command:PerformanceCommand},
    Security {revision:u64,command:SecurityCommand},
    Providers {revision:u64,command:ProviderCommand},
    Browser {revision:u64,command:BrowserCommand},
    Audit {revision:u64,command:AuditCommand},
    Visual { revision:u64, command:VisualCommand },
    Context { token:ContextToken, command:ContextCommand },
    Compose { token: ComposerToken, command: ComposeCommand },
    ChatReview { token: ChatToken, command: ChatCommand },
    ChatSelect { token:ChatSelectionToken, command:ChatSelectionCommand },
    ChatEdge { generation: u64, start: usize, last: bool },
    JumpDiff { generation: u64, start: usize, from: Option<usize>, to: usize, command: DiffJump },
    SetDiffContext { generation: u64, start: usize, collapsed: bool },
    SetDiffMode(DiffMode),
    SetTerminalRecording(TerminalRecording),
    Terminal { token: TerminalToken, revision:u64, command: TerminalCommand },
    FocusDiffFile { generation: u64, start: usize, from: usize, to: usize },
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Row {
    pub index: usize,
    pub text: String,
    pub action: Option<Action>,
    pub diff: Option<DiffLine>,
    pub diff_pair: Option<DiffPair>,
    pub terminal: Option<Vec<TerminalSpan>>,
    pub chat: Option<ChatMessage>,
    pub code: Option<CodeLine>,
    pub fold_action: Option<Action>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub panel: Panel,
    pub start: usize,
    pub rows: std::sync::Arc<Vec<Row>>,
    pub has_more: bool,
    pub error: Option<String>,
    pub source_name: Option<String>,
    pub loading: bool,
}

impl Display {
    fn empty(panel: Panel, start: usize) -> Self {
        Self { panel, start, rows: std::sync::Arc::new(Vec::new()), has_more: false, error: None, source_name: None, loading: false }
    }

    pub fn heading(&self) -> String { self.heading_for(Locale::En) }
    pub fn heading_for(&self, locale: Locale) -> String {
        match &self.source_name {
            Some(name) => format!("{} · {name}", locale.panel(Panel::Source)),
            None => locale.panel(self.panel).into(),
        }
    }

    pub fn can_previous(&self) -> bool { self.start != 0 && !self.loading }
    pub fn can_next(&self) -> bool { self.has_more && self.error.is_none() && !self.loading }

    pub fn status(&self) -> String { self.status_for(Locale::En) }
    pub fn status_for(&self, locale: Locale) -> String {
        if self.loading { return locale.text(Text::LoadingPage).into(); }
        if let Some(error) = &self.error {
            return format!("{}: {error}", locale.text(Text::Unavailable));
        }
        if self.panel == Panel::Overview { return locale.text(Text::Idle).into(); }
        if self.rows.is_empty() { return locale.text(Text::Empty).into(); }
        let end = if self.panel == Panel::Source {
            self.rows.last().map_or(self.start, |row| row.index+1+row.code.as_ref().map_or(0, CodeLine::folded_count))
        } else { self.start + self.rows.len() };
        format!("{} {}–{} · {}", locale.text(Text::Rows), self.start + 1,
            end, locale.text(if self.has_more { Text::More } else { Text::End }))
    }
}

/// One primary page and at most one visible split preview. Native adapters
/// opt into a shared latest-only disk-read queue; small buffers stay in memory.
pub struct Model {
    root: PathBuf,
    display: Display,
    expanded: [bool; FOLDER_COUNT],
    explorer_start: usize,
    explorer_result_start:usize,
    explorer_revision:u64,
    explorer_draft:String,
    explorer_plan:Option<Arc<ExplorerPlan>>,
    source: Source,
    tabs: Tabs,
    notice: Option<Notice>,
    split: Option<Split>,
    split_page: Option<Display>,
    split_generation: u64,
    preferences: Preferences,
    diff: Option<Diff>,
    diff_generation: u64,
    diff_mode: DiffMode,
    diff_view: Option<Display>,
    // Physical row, not a file ordinal or projected row index.
    diff_focus: Option<usize>,
    diff_context_collapsed: bool,
    chat: Option<Arc<ChatIndex>>,
    chat_generation: u64,
    chat_mode: ChatMode,
    chat_review: Option<ChatReview>,
    chat_scope: ChatScope,
    chat_draft: String,
    chat_review_generation: u64,
    chat_review_failed: bool,
    chat_selection:ChatSelection,
    composer: Composer,
    settings: Settings,
    studio: Studio,
    context_generation:u64,
    visual:VisualState,
    agents:AgentState,
    library:LibraryState,
    navigation_origin:Option<Panel>,
    models:ModelsState,
    jobs:JobsState,
    cluster:ClusterState,
    performance:PerformanceState,
    security:SecurityState,
    providers:ProvidersState,
    browser:BrowserState,
    audit:AuditState,
    visual_lines:Vec<VisualLine>,
    terminal_index: Option<Arc<TerminalIndex>>,
    terminal_recording: TerminalRecording,
    terminal_generation: u64,
    terminal_view: Option<Display>,
    terminal_search: Option<search::Search>,
    terminal_search_generation: u64,
    terminal_search_failed: bool,
    history_pending: Option<HistoryKey>,
    terminal_draft: String,
    terminal_selection: Option<(usize,usize)>,
    terminal_extend: bool,
    terminal_selection_revision:u64,
    source_indexes: Vec<(Source, std::sync::Arc<SourceIndex>)>,
    background_reads: bool,
    reads: ReadQueue,
    pointer_drag: Option<pointer::PointerDrag>,
    composition: Option<Composition>,
    session: Option<SessionStore>,
    session_status: Text,
    layout: LayoutPrefs,
    layout_tools: bool,
    viewport_width: u16,
    window_size: Option<WindowSize>,
    windows: WindowLease,
    window_notice: Option<Text>,
    close_revision: u64,
    close_review: Option<CloseReview>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Source { Large, File { folder: usize, file: usize } }

impl Source {
    fn name(self) -> String {
        match self {
            Self::Large => "large.rs".to_owned(),
            Self::File { folder, file } => format!("dir-{folder:03}/file-{file:03}.rs"),
        }
    }
}

impl Model {
    pub fn new(root: PathBuf) -> io::Result<Self> {
        regular_dir(&root)?;
        let marker = regular_file(&root.join("COMPLETE.txt"), 64)?;
        let mut contents = String::new();
        marker.take(65).read_to_string(&mut contents)?;
        if contents.trim_end_matches(['\r', '\n']) != "synthetic-fixtures-v1" {
            return Err(invalid("invalid fixture completion marker"));
        }
        Ok(Self { root, display: Display::empty(Panel::Overview, 0), expanded: [false; FOLDER_COUNT], explorer_start: 0, explorer_result_start:0, explorer_revision:0, explorer_draft:String::new(), explorer_plan:None, source: Source::Large, tabs: Tabs::default(), notice: None, split: None, split_page: None, split_generation: 0, preferences: Preferences::default(), diff: None, diff_generation: 0, diff_mode: DiffMode::Unified, diff_view: None, diff_focus: None, diff_context_collapsed: false, chat: None, chat_generation: 0, chat_mode: ChatMode::Rendered, chat_review: None, chat_scope: ChatScope::All, chat_draft: String::new(), chat_review_generation: 0, chat_review_failed: false, chat_selection:ChatSelection::default(), composer: Composer::default(), settings: Settings::default(), studio: Studio::default(), context_generation:0, visual:VisualState::default(), agents:AgentState::default(), library:LibraryState::default(), navigation_origin:None, models:ModelsState::default(), jobs:JobsState::default(), cluster:ClusterState::default(), performance:PerformanceState::default(), security:SecurityState::default(), providers:ProvidersState::default(), browser:BrowserState::default(), audit:AuditState::default(), visual_lines:Vec::new(), terminal_index: None, terminal_recording: TerminalRecording::Main, terminal_generation: 0, terminal_view: None, terminal_search: None, terminal_search_generation: 0, terminal_search_failed: false, history_pending: None, terminal_draft: String::new(), terminal_selection: None, terminal_extend: false, terminal_selection_revision:0, source_indexes: Vec::new(), background_reads: false, reads: ReadQueue::default(), pointer_drag: None, composition: None, session: None, session_status: Text::SessionDisabled, layout: LayoutPrefs::default(), layout_tools: false, viewport_width: 1200, window_size: None, windows: WindowLease::first(), window_notice: None, close_revision: 0, close_review: None })
    }

    pub fn display(&self) -> &Display { &self.display }
    /// A derived page for native rendering only; original rows and page offsets remain authoritative.
    pub fn presentation_display(&self) -> &Display {
        match self.display.panel {
            Panel::Changes => self.diff_view.as_ref().unwrap_or(&self.display),
            Panel::Terminal => self.terminal_view.as_ref().unwrap_or(&self.display),
            _ => &self.display,
        }
    }
    pub fn diff_mode(&self) -> DiffMode { self.diff_mode }
    pub fn terminal_recording(&self) -> TerminalRecording { self.terminal_recording }
    pub fn terminal_token(&self) -> Option<TerminalToken> {
        if self.display.panel != Panel::Terminal || self.display.loading || self.display.error.is_some() { return None; }
        self.terminal_index.as_ref()?;
        Some(TerminalToken { generation:self.terminal_generation, start:self.display.start, recording:self.terminal_recording })
    }
    fn clear_terminal_state(&mut self) {
        self.terminal_view = None;
        self.clear_terminal_search();
        self.terminal_draft.clear();
        self.reset_terminal_selection();
    }
    fn reset_terminal_selection(&mut self){
        if self.terminal_selection.is_some()||self.terminal_extend{
            self.terminal_selection_revision=self.terminal_selection_revision.saturating_add(1);
        }
        self.terminal_selection=None;
        self.terminal_extend=false;
    }
    pub fn terminal_range_mode(&self) -> bool { self.terminal_extend }
    fn terminal_bounds(&self) -> Option<(usize,usize)> {
        let (a,b) = self.terminal_selection?;
        Some((a.min(b),a.max(b)))
    }
    fn terminal_row_command(&self, index: usize) -> TerminalCommand {
        TerminalCommand::Row { index, selected:self.terminal_bounds().is_some_and(|(a,b)| a<=index && index<=b),
            matched:self.terminal_search.as_ref().is_some_and(|s| s.contains_line(index+1)) }
    }
    fn terminal_row_action(&self,token:TerminalToken,index:usize)->Option<Action>{
        (self.terminal_selection_revision!=u64::MAX).then(||Action::Terminal {
            token,revision:self.terminal_selection_revision,command:self.terminal_row_command(index)
        })
    }
    fn rebuild_terminal_view(&mut self) {
        let Some(token) = self.terminal_token() else { self.terminal_view=None; return; };
        // Query draft changes without changed match/selection flags need not
        // clone the page or invalidate toolkit row geometry.
        if self.terminal_view.as_ref().is_some_and(|view|view.start==self.display.start
            && view.rows.len()==self.display.rows.len()
            && view.rows.iter().zip(self.display.rows.iter()).all(|(old,raw)|
                old.index==raw.index && old.action==self.terminal_row_action(token,raw.index))){
            return;
        }
        let mut view = self.display.clone();
        let mut rows = Vec::with_capacity(view.rows.len());
        for row in view.rows.iter() {
            let mut row = row.clone();
            row.action = self.terminal_row_action(token,row.index);
            rows.push(row);
        }
        view.rows = std::sync::Arc::new(rows);
        self.terminal_view = Some(view);
    }
    pub fn terminal_status(&self) -> String {
        if self.terminal_token().is_none() { return String::new(); }
        let count = self.terminal_index.as_deref().map_or(0,TerminalIndex::count);
        let selected = self.terminal_bounds().map_or_else(||"0".to_owned(),|(a,b)|
            format!("{} ({}–{})",b-a+1,a+1,b+1));
        format!("{}: {count} · {}: {selected}", self.text(Text::Rows),self.text(Text::TerminalSelected))
    }
    pub fn terminal_draft(&self) -> &str { &self.terminal_draft }
    pub fn terminal_search_status(&self) -> String {
        if matches!(self.history_pending, Some(HistoryKey::Terminal(..))) { return self.text(Text::HistorySearching).into(); }
        if self.terminal_search_failed { return self.text(Text::ChatSearchFailed).into(); }
        self.terminal_search.as_ref().map_or_else(String::new,|s| s.status_for(self.locale()))
    }
    fn clear_terminal_search(&mut self) {
        if matches!(self.history_pending, Some(HistoryKey::Terminal(..))) { self.cancel_history_search(); }
        self.terminal_search = None;
        self.terminal_search_failed = false;
    }
    pub fn terminal_focus_row(&self) -> Option<usize> {
        self.terminal_token()?;
        let line = self.terminal_search.as_ref()?.current()?.line.checked_sub(1)?;
        self.presentation_display().rows.iter().position(|r| r.index == line)
    }
    pub fn terminal_copy_token(&self, selection: bool) -> Option<TerminalCopyToken> {
        let page = self.terminal_token()?;
        let selection = if selection { Some(self.terminal_bounds()?) } else { None };
        if self.display.rows.is_empty() { return None; }
        Some(TerminalCopyToken { page,selection,
            selection_revision:selection.map(|_|self.terminal_selection_revision) })
    }
    pub fn terminal_copy(&self, token: TerminalCopyToken) -> Option<String> {
        if self.terminal_copy_token(token.selection.is_some()) != Some(token) { return None; }
        let index = self.terminal_index.as_ref()?;
        let (start,end) = token.selection.map_or((token.page.start,token.page.start+PAGE_SIZE),|(a,b)| (a,b+1));
        index.copy(start,end.min(index.count())).map(str::to_owned)
    }
    pub fn terminal_action(&self, command: TerminalCommand) -> Option<Action> {
        let token = self.terminal_token()?;
        let index = self.terminal_index.as_ref()?;
        if self.terminal_selection_revision==u64::MAX{return None;}
        let enabled = match command {
            TerminalCommand::First => token.start != 0,
            TerminalCommand::Last => token.start != index.last_start(),
            TerminalCommand::ClearSelection => self.terminal_selection.is_some(),
            TerminalCommand::ToggleRange => !self.display.rows.is_empty(),
            TerminalCommand::SelectPage => self.display.rows.first().zip(self.display.rows.last())
                .is_some_and(|(a,b)|self.terminal_selection!=Some((a.index,b.index))),
            TerminalCommand::ClearSearch => self.terminal_search.is_some() || self.terminal_search_failed ||
                matches!(self.history_pending, Some(HistoryKey::Terminal(..))) || !self.terminal_draft.is_empty(),
            TerminalCommand::Step { search,selected,forward:_ } => self.terminal_search.as_ref().is_some_and(|s|
                s.generation == search && s.selected == selected && s.matches.len()>1),
            TerminalCommand::Row { index,.. } => self.display.rows.iter().any(|r| r.index == index)
                && self.terminal_row_command(index) == command,
        };
        enabled.then_some(Action::Terminal { token,revision:self.terminal_selection_revision,command })
    }
    pub fn terminal_step(&self, forward: bool) -> Option<Action> {
        let s = self.terminal_search.as_ref()?;
        self.terminal_action(TerminalCommand::Step { search:s.generation,selected:s.selected,forward })
    }
    /// Explicit bounded literal search. Native mode uses the shared worker;
    /// the visible recording and selection remain usable while it runs.
    pub fn terminal_find(&mut self, token: TerminalToken, query: &str) -> Result<(), EditError> {
        if self.terminal_token() != Some(token) { return Err(EditError::Stale); }
        search::Search::validate_query(query)?;
        let generation = self.terminal_search_generation.checked_add(1).ok_or(EditError::Limit)?;
        let index = Arc::clone(self.terminal_index.as_ref().ok_or(EditError::Missing)?);
        self.clear_terminal_search();
        self.terminal_search_generation = generation;
        self.terminal_draft = query.to_owned();
        if self.background_reads {
            let key = HistoryKey::Terminal(token, generation);
            let work = HistoryWork::Terminal { token, revision: generation, index, query: query.to_owned() };
            if self.reads.enqueue(self.root.clone(), token.start, ReadStore::History(work)).is_err() {
                self.terminal_search_failed = true;
                self.rebuild_terminal_view();
                return Err(EditError::Limit);
            }
            self.history_pending = Some(key);
            self.rebuild_terminal_view();
        } else {
            self.accept_terminal_search(search::Search::new(index.plain(),query,generation)?);
        }
        Ok(())
    }
    fn accept_terminal_search(&mut self, result: search::Search) {
        let target = result.current().map(|m| (m.line-1)/PAGE_SIZE*PAGE_SIZE);
        self.terminal_search = Some(result);
        if let Some(start) = target.filter(|&start| start != self.display.start) {
            self.update_display(Panel::Terminal,start,false);
        } else { self.rebuild_terminal_view(); }
    }
    pub fn terminal_key(&mut self, token: TerminalToken, key: Key<'_>) -> bool {
        if self.terminal_token() != Some(token) { return false; }
        match key {
            Key::Insert(value) | Key::Paste(value) => {
                if value.chars().any(char::is_control) || self.terminal_draft.len().saturating_add(value.len()) > MAX_QUERY_BYTES { return false; }
                self.terminal_draft.push_str(value);
                self.clear_terminal_search();
                self.rebuild_terminal_view();
            }
            Key::Backspace => {
                if self.terminal_draft.is_empty() { return false; }
                let start = unicode::previous(&self.terminal_draft,self.terminal_draft.len());
                self.terminal_draft.truncate(start);
                self.clear_terminal_search();
                self.rebuild_terminal_view();
            }
            Key::Enter => {
                let query = self.terminal_draft.clone();
                if query.is_empty() { self.clear_terminal_search(); self.rebuild_terminal_view(); }
                else { let _ = self.terminal_find(token,&query); }
            }
            Key::Escape => { self.terminal_draft.clear(); self.clear_terminal_search(); self.rebuild_terminal_view(); }
            _ => return false,
        }
        true
    }
    fn apply_terminal(&mut self, token: TerminalToken, revision:u64, command: TerminalCommand) -> bool {
        if self.terminal_action(command) != Some(Action::Terminal { token,revision,command }) { return false; }
        if matches!(command,TerminalCommand::ClearSelection|TerminalCommand::ToggleRange|TerminalCommand::SelectPage|TerminalCommand::Row{..}){
            let Some(next)=self.terminal_selection_revision.checked_add(1)else{return false;};
            self.terminal_selection_revision=next;
        }
        let target = match command {
            TerminalCommand::First => Some(0),
            TerminalCommand::Last => self.terminal_index.as_deref().map(TerminalIndex::last_start),
            TerminalCommand::ClearSelection => { self.terminal_selection = None; None }
            TerminalCommand::ToggleRange => { self.terminal_extend = !self.terminal_extend; None }
            TerminalCommand::SelectPage => {
                self.terminal_selection=self.display.rows.first().zip(self.display.rows.last()).map(|(a,b)|(a.index,b.index));
                None
            }
            TerminalCommand::ClearSearch => { self.clear_terminal_search(); self.terminal_draft.clear(); None }
            TerminalCommand::Step { forward,.. } => self.terminal_search.as_mut().and_then(|s| s.step(forward))
                .map(|m| (m.line-1)/PAGE_SIZE*PAGE_SIZE),
            TerminalCommand::Row { index,.. } => {
                let anchor = if self.terminal_extend { self.terminal_selection.map_or(index,|(a,_)| a) } else { index };
                self.terminal_selection = Some((anchor,index)); None
            }
        };
        if let Some(start) = target.filter(|&start| start != self.display.start) {
            self.update_display(Panel::Terminal,start,false);
        } else { self.rebuild_terminal_view(); }
        true
    }
    fn rebuild_diff_view(&mut self) {
        self.diff_view = None;
        if self.display.panel == Panel::Changes && !self.display.loading && self.display.error.is_none()
            && (self.diff_mode == DiffMode::SideBySide || self.diff_context_collapsed) {
            let mut view = self.display.clone();
            let rows = if self.diff_context_collapsed {
                diff_review::fold_context(&self.display.rows, self.locale())
            } else {
                self.display.rows.as_ref().clone()
            };
            view.rows = std::sync::Arc::new(if self.diff_mode == DiffMode::SideBySide {
                diff_review::project(&rows)
            } else { rows });
            self.diff_view = Some(view);
        }
    }

    pub fn layout_prefs(&self) -> LayoutPrefs { self.layout }
    pub fn layout_tools_visible(&self) -> bool { self.layout_tools }
    pub fn layout_plan(&self) -> LayoutPlan {
        self.layout.plan(self.viewport_width, self.split_axis().filter(|_| self.split_page.is_some()))
    }
    pub fn layout_status(&self) -> String {
        format!("{} {} · {} {} · {} {}%", self.text(Text::Navigation), self.layout.nav_width,
            self.text(Text::Context), self.layout.context_width, self.text(Text::PrimaryPane), self.layout.primary_share)
    }
    pub fn layout_action(&self, command: LayoutCommand) -> Option<Action> {
        if command == LayoutCommand::ToggleTools { return Some(Action::Layout(command)); }
        if matches!(command, LayoutCommand::PrimarySmaller | LayoutCommand::PrimaryLarger)
            && self.split_axis().is_none() { return None; }
        (self.layout.adjusted(command) != self.layout).then_some(Action::Layout(command))
    }
    fn apply_layout(&mut self, command: LayoutCommand) -> bool {
        if self.layout_action(command).is_none() { return false; }
        if command == LayoutCommand::ToggleTools { self.layout_tools = !self.layout_tools; }
        else { self.layout = self.layout.adjusted(command); }
        self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
        true
    }
    /// Ignore transient zero/invalid geometry. Resize only presentation state,
    /// never read pages or change buffers. Window bounds are saved explicitly.
    pub fn observe_viewport(&mut self, width: f64, height: f64) -> bool {
        let Some((actual, size)) = WindowSize::observed(width, height) else { return false; };
        let changed = self.viewport_width != actual || self.window_size != Some(size);
        self.viewport_width = actual;
        self.window_size = Some(size);
        changed
    }
    pub fn window_size(&self) -> Option<WindowSize> { self.window_size }
    pub fn window_count(&self) -> usize { self.windows.count() }
    pub fn window_notice(&self) -> &'static str { self.window_notice.map_or("", |key| self.text(key)) }
    pub fn can_new_window(&self) -> bool { self.window_count() < MAX_WINDOWS }
    /// Create an isolated model only on explicit UI request. No dirty content
    /// or checkpoint writer follows the new window.
    pub fn fork_window(&self) -> io::Result<Self> {
        let lease = self.windows.acquire().ok_or_else(|| io::Error::other("window budget exhausted"))?;
        let mut child = Self::new(self.root.clone())?;
        child.windows = lease;
        child.preferences = self.preferences;
        child.layout = self.layout;
        child.chat_mode = self.chat_mode;
        child.enable_background_reads();
        Ok(child)
    }
    fn close_snapshot(&self, scope: CloseScope) -> Option<CloseSnapshot> {
        let window = scope == CloseScope::Window;
        if !window && self.display.panel != Panel::Source { return None; }
        let tabs = self.tabs.revisions();
        let active = self.tabs.get(self.source).map(|t| t.id);
        let exists = |id| tabs.iter().any(|(token,_)| token.tab == id);
        match scope {
            CloseScope::Tab(id) | CloseScope::Others(id) | CloseScope::Discard(id) if !exists(id) => return None,
            CloseScope::Discard(id) if active != Some(id) || self.display.loading => return None,
            _ => {}
        }
        let matches = |token: &SourceToken| match scope {
            CloseScope::Tab(id) | CloseScope::Discard(id) => token.tab == id,
            CloseScope::Others(id) => token.tab != id,
            CloseScope::AllTabs | CloseScope::Window => true,
        };
        let targets = tabs.iter().filter(|(token,_)| matches(token)).map(|(token,_)| *token).collect::<Vec<_>>();
        let dirty = tabs.iter().filter(|(token,dirty)| *dirty && matches(token)).count();
        if !window && (targets.is_empty() || (matches!(scope, CloseScope::Discard(_)) && dirty == 0)) { return None; }
        Some(CloseSnapshot { panel:self.display.panel, active, tabs, targets, dirty,
            composer:window.then(|| (self.composer.revision(), self.composer.has_draft())),
            studio:window.then(|| (self.studio.revision, self.studio.any_dirty())) })
    }
    pub fn close_request_action(&self, scope: CloseScope) -> Option<Action> {
        self.close_snapshot(scope)?;
        Some(Action::RequestClose(scope))
    }
    fn begin_close(&mut self, scope: CloseScope) -> bool {
        let Some(snapshot) = self.close_snapshot(scope) else { return false; };
        if self.close_review.as_ref().is_some_and(|r| r.scope == scope && r.snapshot == snapshot) { return true; }
        let Some(id) = self.close_revision.checked_add(1) else { self.close_review = None; return false; };
        self.close_revision = id;
        self.close_review = Some(CloseReview { id, scope, snapshot });
        true
    }
    /// Native adapters call this for the app close control and (when supported)
    /// the OS close callback. Repeated close requests never imply confirmation.
    pub fn request_window_close(&mut self) -> bool {
        self.pointer_end();
        self.composition_cancel();
        let Some(snapshot) = self.close_snapshot(CloseScope::Window) else { return false; };
        if snapshot.dirty == 0 && !snapshot.composer.is_some_and(|(_,dirty)| dirty)
            && !snapshot.studio.is_some_and(|(_,dirty)| dirty) {
            self.close_review = None;
            return true;
        }
        let _ = self.begin_close(CloseScope::Window);
        false
    }
    pub fn close_review_scope(&self) -> Option<CloseScope> { self.close_review.as_ref().map(|r| r.scope) }
    pub fn close_review_controls(&self) -> Vec<ControlSpec> {
        if self.close_review.is_none() { return Vec::new(); }
        vec![
            ("close-cancel",Text::CloseCancel,self.close_cancel_action(),false).into(),
            ("close-confirm",Text::CloseConfirm,self.close_confirm_action(),false).into(),
        ]
    }
    pub fn close_cancel_action(&self) -> Option<Action> {
        Some(Action::CancelClose(self.close_review.as_ref()?.id))
    }
    pub fn close_confirm_action(&self) -> Option<Action> {
        let review = self.close_review.as_ref()?;
        (self.close_snapshot(review.scope).as_ref() == Some(&review.snapshot)).then_some(Action::ConfirmClose(review.id))
    }
    pub fn close_review_summary(&self) -> String {
        let Some(r) = self.close_review.as_ref() else { return String::new(); };
        if self.close_confirm_action().is_none() { return self.text(Text::CloseReviewStale).into(); }
        let label = match r.scope {
            CloseScope::Tab(_) => Text::CloseTab,
            CloseScope::Others(_) => Text::CloseOthers,
            CloseScope::AllTabs => Text::CloseAllTabs,
            CloseScope::Discard(_) => Text::Discard,
            CloseScope::Window => Text::CloseWindow,
        };
        let mut summary = format!("{} · {}: {} · {}: {}", self.text(label),self.text(Text::CloseAffected),
            r.snapshot.targets.len(),self.text(Text::CloseDirty),r.snapshot.dirty);
        if r.snapshot.composer.is_some_and(|(_,dirty)| dirty) { summary.push_str(&format!(" · {}",self.text(Text::CloseChatDraft))); }
        if r.snapshot.studio.is_some_and(|(_,dirty)| dirty) { summary.push_str(&format!(" · {}",self.text(Text::CloseSkillDrafts))); }
        if r.snapshot.dirty > 0 || r.snapshot.composer.is_some_and(|(_,dirty)| dirty)
            || r.snapshot.studio.is_some_and(|(_,dirty)| dirty) {
            summary.push_str(&format!(" · {}",self.text(Text::CloseLoss)));
        }
        summary
    }
    pub fn close_review_tabs(&self) -> Vec<String> {
        let Some(r) = self.close_review.as_ref() else { return Vec::new(); };
        if self.close_confirm_action().is_none() { return Vec::new(); }
        self.tabs().into_iter().filter(|tab| r.snapshot.targets.iter().any(|t| t.tab == tab.id))
            .map(|tab| format!("{}{}", tab.name, if tab.dirty { " *" } else { "" })).collect()
    }
    /// Consumes exactly one currently valid review. The native adapter owns
    /// the actual window effect; no contents are discarded in this method.
    pub fn confirm_window_close(&mut self, id: u64) -> bool {
        if self.close_review_scope() != Some(CloseScope::Window)
            || self.close_confirm_action() != Some(Action::ConfirmClose(id)) { return false; }
        self.close_review = None;
        true
    }
    fn confirm_tab_close(&mut self, id: u64) -> bool {
        if self.close_review_scope() == Some(CloseScope::Window)
            || self.close_confirm_action() != Some(Action::ConfirmClose(id)) { return false; }
        let Some(review) = self.close_review.take() else { return false; };
        if let CloseScope::Discard(id) = review.scope {
            let Some(token) = review.snapshot.targets.first() else { return false; };
            let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
            if tab.id != id || tab.edit(token.revision, EditCommand::Discard) != Ok(true) { return false; }
            self.notice = None;
            self.update_display(Panel::Source,0,false);
            return true;
        }
        let Ok(next) = self.tabs.close_reviewed(&review.snapshot.targets,self.source) else { return false; };
        self.notice = None;
        if let Some(source) = next {
            self.source = source;
            let start = self.tabs.get(source).map_or(0, |t| t.start);
            self.update_display(Panel::Source,start,false);
        } else {
            self.source = Source::Large;
            self.update_display(Panel::Explorer,self.explorer_return_start(),false);
        }
        true
    }
    pub fn report_window_failure(&mut self) { self.window_notice = Some(Text::WindowFailed); }
    pub fn clear_window_notice(&mut self) { self.window_notice = None; }
    pub fn session_enabled(&self) -> bool { self.session.is_some() }
    pub fn session_status(&self) -> &'static str { self.text(self.session_status) }
    fn session_page(&self, source: Source, start: usize) -> usize {
        self.tabs.get(source).and_then(|tab| tab.lines())
            .map_or(0, |count| start.min(count.saturating_sub(1)/PAGE_SIZE*PAGE_SIZE))
    }
    fn session_snapshot(&self) -> Session {
        let tabs = self.tabs().into_iter().filter_map(|view| {
            let source = self.tabs.source_for(view.id)?;
            let tab = self.tabs.get(source)?;
            Some(TabState { source, start: self.session_page(source, tab.start) })
        }).collect::<Vec<_>>();
        let active = self.tabs.get(self.source).map(|t| t.source);
        let split = self.split.as_ref().and_then(|s| {
            let source = self.tabs.source_for(s.tab)?;
            Some(SplitState { source, axis: s.axis, start: self.session_page(source, s.start) })
        });
        let panel = if self.display.panel == Panel::Source && active.is_none() { Panel::Explorer }
            else if matches!(self.display.panel,Panel::Settings|Panel::Studio|Panel::Context|Panel::Visual|Panel::Agents|Panel::Library|Panel::Audit|Panel::Models|Panel::Jobs|Panel::Cluster|Panel::Performance|Panel::Security|Panel::Providers|Panel::Browser) { Panel::Overview }
            else { self.display.panel };
        Session { preferences: self.preferences, layout: self.layout, window: self.window_size, chat_mode: self.chat_mode, panel,
            expanded: self.expanded.iter().enumerate().filter_map(|(i, &open)| open.then_some(i)).collect(),
            explorer_start: self.explorer_start, tabs, active, split }
    }
    fn save_session(&mut self) -> bool {
        let Some(store) = self.session.as_ref() else { return false; };
        self.session_status = if self.studio.any_dirty() { Text::StudioCheckpointBlocked }
            else if self.composer.has_draft() { Text::ComposeSessionBlocked }
            else if self.tabs().iter().any(|tab| tab.dirty) { Text::SessionDirty }
            else if self.display.loading || self.display.error.is_some()
                || self.split_page.as_ref().is_some_and(|p| p.loading || p.error.is_some()) { Text::SessionBusy }
            else {
                match store.save(&self.session_snapshot()) {
                    Ok(true) => Text::SessionSaved,
                    Ok(false) => Text::SessionFull,
                    Err(_) => Text::SessionFailed,
                }
            };
        self.settings.clear_checkpoints();
        self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
        true
    }
    /// Startup only: validate the bounded checkpoint before applying anything.
    /// Reopen existing clean fixture tabs using numeric identities, not paths.
    fn attach_session(&mut self,dir:&Path)->io::Result<()>{
        self.attach_session_slot(dir,None)
    }
    fn attach_session_slot(&mut self, dir: &Path,slot:Option<u8>) -> io::Result<()> {
        if self.session.is_some() || !self.tabs().is_empty() || self.display.panel != Panel::Overview {
            return Err(invalid("session can only attach to a fresh model"));
        }
        let store = SessionStore::new(dir, &self.root)?;
        let state=match slot{Some(slot)=>Some(store.load_slot(slot)?),None=>store.load()?};
        self.session = Some(store);
        self.session_status = Text::SessionReady;
        let Some(state) = state else { return Ok(()); };
        self.preferences = state.preferences;
        self.layout = state.layout;
        self.window_size = state.window;
        if let Some(size) = state.window { self.viewport_width = size.width; }
        self.chat_mode = state.chat_mode;
        for folder in state.expanded { self.expanded[folder] = true; }
        let tree_count = FOLDER_COUNT + self.expanded.iter().filter(|&&open| open).count()*FILES_PER_FOLDER;
        self.explorer_start = state.explorer_start.min((tree_count-1)/PAGE_SIZE*PAGE_SIZE);
        let mut partial = self.explorer_start!=state.explorer_start;
        for entry in state.tabs {
            if read_source_fixture(&self.root, entry.source).ok()
                .and_then(|loaded| self.tabs.open(entry.source, loaded).ok()).is_none() {
                partial = true;
                continue;
            }
            let start = self.session_page(entry.source, entry.start);
            if let Some(tab) = self.tabs.get_mut(entry.source) { tab.start = start; }
            partial |= start != entry.start;
        }
        let active = state.active.filter(|&src| self.tabs.get(src).is_some());
        if active != state.active { partial = true; }
        self.source = active.or_else(|| self.tabs().first().and_then(|t| self.tabs.source_for(t.id)))
            .unwrap_or(Source::Large);
        if let Some(split) = state.split {
            if let Some(tab) = self.tabs.get(split.source) {
                let start = self.session_page(split.source, split.start);
                partial |= start != split.start;
                self.split_generation = 1;
                self.split = Some(Split { axis: split.axis, tab: tab.id, start, generation: 1,
                    observed_revision: tab.revision });
            } else { partial = true; }
        }
        let panel = if state.panel == Panel::Source && self.tabs.get(self.source).is_none() {
            partial = true; Panel::Explorer
        } else { state.panel };
        let start = match panel {
            Panel::Explorer => self.explorer_start,
            Panel::Source => self.tabs.get(self.source).map_or(0, |t| t.start),
            _ => 0,
        };
        self.session_status = if partial { Text::SessionPartial } else { Text::SessionRestored };
        self.update_display(panel, start, false);
        Ok(())
    }
    /// Native adapters opt in before the first navigation; synchronous tests
    /// and existing consumers retain the same dispatch semantics by default.
    pub fn enable_background_reads(&mut self) { self.background_reads = true; }
    pub fn read_ready(&self) -> bool { self.reads.ready() }
    pub fn take_read(&mut self) -> Option<ReadRequest> { self.reads.take() }
    fn cancel_history_search(&mut self) {
        if self.history_pending.take().is_some() { self.reads.cancel(); }
    }
    fn complete_history(&mut self, key: HistoryKey, outcome: HistoryResult) -> bool {
        if self.history_pending != Some(key) { return false; }
        self.history_pending = None;
        match (key, outcome) {
            (HistoryKey::Chat(token, revision), HistoryResult::Chat(result))
                if self.chat_token() == Some(token) && self.chat_review_generation == revision => {
                self.accept_chat_review(result);
            }
            (HistoryKey::Terminal(token, revision), HistoryResult::Terminal(result))
                if self.terminal_token() == Some(token) && self.terminal_search_generation == revision => {
                match result {
                    Ok(search) => self.accept_terminal_search(search),
                    Err(_) => { self.terminal_search_failed = true; self.rebuild_terminal_view(); }
                }
            }
            // Clear pending state even if the request no longer fits.
            _ => {}
        }
        true
    }
    pub fn complete_read(&mut self, mut result: ReadCompletion) -> bool {
        if !self.reads.complete(&result) { return false; }
        if let Some((key, outcome)) = result.history.take() { return self.complete_history(key, outcome); }
        if let ReadStore::Source(work, index) = &result.store {
            return self.complete_source(*work, result.display, result.loaded, index.clone());
        }
        if !self.display.loading || self.display.panel != result.display.panel
            || self.display.start != result.display.start { return false; }
        let success = result.display.error.is_none();
        if success {
            match result.store {
                ReadStore::Chat(index) => self.chat = index,
                ReadStore::Changes(diff) => self.diff = diff,
                ReadStore::Terminal(_,index) => self.terminal_index = index,
                ReadStore::Explorer(_) | ReadStore::ExplorerSearch(_) => {},
                ReadStore::Source(..) | ReadStore::History(..) => return false,
            }
        }
        self.display = result.display;
        if self.display.panel == Panel::Terminal && self.display.error.is_some(){self.clear_terminal_state();}
        if self.display.panel == Panel::Chat && self.display.error.is_some() { self.chat_selection.reset();self.clear_chat_review(); }
        self.rebuild_diff_view();
        self.rebuild_terminal_view();
        true
    }
    /// Allows the native adapter to recover if spawning a worker fails.
    pub fn read_start_failed(&mut self, generation: u64) -> bool {
        if !self.reads.finish(generation) { return false; }
        if let Some(key) = self.history_pending.take() {
            match key {
                HistoryKey::Chat(..) => self.chat_review_failed = true,
                HistoryKey::Terminal(..) => { self.terminal_search_failed = true; self.rebuild_terminal_view(); }
            }
            return true;
        }
        let page = if self.display.loading { &mut self.display }
            else if let Some(page) = self.split_page.as_mut().filter(|p| p.loading) { page }
            else { return false; };
        page.loading = false;
        page.error = Some(io::ErrorKind::Other.to_string());
        let panel=page.panel;
        if panel==Panel::Terminal{self.clear_terminal_state();}
        if panel==Panel::Chat{self.chat_selection.reset();self.clear_chat_review();}
        true
    }
    fn loading_source(source: Source, start: usize) -> Display {
        let mut page = Display::empty(Panel::Source, start);
        page.source_name = Some(source.name());
        page.loading = true;
        page
    }
    // Two indexes at most, shared with the single running worker by Arc.
    // Move the most recently accepted source to the back of the cache.
    fn remember_source_index(&mut self, source: Source, index: std::sync::Arc<SourceIndex>) {
        self.source_indexes.retain(|(key, _)| *key != source);
        if self.source_indexes.len() == 2 { self.source_indexes.remove(0); }
        self.source_indexes.push((source, index));
    }
    fn enqueue_source(&mut self, work: SourceWork, start: usize, mut page: Display) -> Display {
        let index = if matches!(work, SourceWork::Page { .. }) {
            self.source_indexes.iter().find(|(source, _)| *source == work.source())
                .map(|(_, index)| std::sync::Arc::clone(index))
        } else { None };
        if let Err(error) = self.reads.enqueue(self.root.clone(), start, ReadStore::Source(work, index)) {
            page.loading = false;
            page.error = Some(error.kind().to_string());
        }
        page
    }
    fn update_source_background(&mut self, start: usize, refresh: bool) {
        self.reads.cancel();
        self.chat = None;
        self.diff = None;
        self.terminal_index = None;
        self.clear_terminal_state();
        if refresh { self.source_indexes.clear(); }
        let source = self.source;
        let tab = self.tabs.get(source);
        let work = if refresh || tab.is_none() {
            Some(SourceWork::Load { source, expected: tab.map(|t| t.token()) })
        } else if let Some(tab) = tab.filter(|t| matches!(&t.content, Content::Paged)) {
            Some(SourceWork::Page { source, token: tab.token(), split: None })
        } else { None };
        if let Some(work) = work {
            self.split_page = None;
            self.display = self.enqueue_source(work, start, Self::loading_source(source, start));
            return;
        }
        // Only in-memory/unsupported tabs can reach this branch.
        self.display = self.source_page(source, start, true)
            .unwrap_or_else(|e| source_error(source, start, e));
        if let Some(tab) = self.tabs.get_mut(source) { tab.start = self.display.start; }
        self.rebuild_split();
    }
    fn complete_source(&mut self, work: SourceWork, page: Display,
        loaded: Option<io::Result<Loaded>>, index: Option<std::sync::Arc<SourceIndex>>) -> bool {
        if self.display.panel != Panel::Source { return false; }
        match work {
            SourceWork::Page { source, token, split: Some(generation) } => {
                let Some(split) = self.split.as_ref() else { return false; };
                if self.display.loading || split.generation != generation || split.tab != token.tab
                    || split.start != page.start
                    || self.tabs.get(source).map(|t| t.token()) != Some(token)
                    || !self.split_page.as_ref().is_some_and(|p| p.loading) { return false; }
                if page.error.is_none() {
                    if let Some(index) = index { self.remember_source_index(source, index); }
                }
                self.split_page = Some(page);
                return true;
            }
            SourceWork::Page { source, token, split: None } => {
                if !self.display.loading || self.source != source || self.display.start != page.start
                    || self.tabs.get(source).map(|t| t.token()) != Some(token) { return false; }
                if let Some(tab) = self.tabs.get_mut(source) { tab.start = page.start; }
                self.display = page;
            }
            SourceWork::Load { source, expected } => {
                if !self.display.loading || self.source != source
                    || self.tabs.get(source).map(|t| t.token()) != expected { return false; }
                let Some(observed) = loaded else { return false; };
                let ready = if let Some(tab) = self.tabs.get_mut(source) {
                    // Dirty buffers retain their edits even if the file disappears
                    // or is replaced with an unsupported/large file.
                    tab.refresh(observed)
                } else {
                    observed.and_then(|data| self.tabs.open(source, data)
                        .map_err(|_| io::Error::other("tab limit")))
                };
                let start = self.tabs.get(source).map_or(0, |t| t.start);
                self.display = match ready {
                    Err(error) => source_error(source, start, error),
                    Ok(()) if self.tabs.get(source).is_some_and(|t| matches!(&t.content, Content::Paged)) => page,
                    Ok(()) => self.source_page(source, start, true)
                        .unwrap_or_else(|e| source_error(source, start, e)),
                };
                if let Some(tab) = self.tabs.get_mut(source) { tab.start = self.display.start; }
            }
        }
        if self.display.error.is_none()
            && self.tabs.get(work.source()).is_some_and(|t| matches!(&t.content, Content::Paged)) {
            if let Some(index) = index { self.remember_source_index(work.source(), index); }
        }
        self.rebuild_split();
        true
    }
    fn queue_read(&mut self, panel: Panel, mut start: usize, refresh: bool) {
        let reset_chat = panel == Panel::Chat && (refresh || self.chat.is_none());
        let reset_diff = panel == Panel::Changes && (refresh || self.diff.is_none());
        let reset_terminal = panel == Panel::Terminal && (refresh || self.terminal_index.is_none());
        if (reset_chat && self.chat_generation == u64::MAX) || (reset_diff && self.diff_generation == u64::MAX)
            || (reset_terminal && self.terminal_generation == u64::MAX) {
            self.reads.cancel();
            self.chat = None;
            self.diff = None;
            self.terminal_index = None;
            self.display = Display::empty(panel, 0);
            self.display.error = Some(io::ErrorKind::Other.to_string());
            self.rebuild_split();
            return;
        }
        let store = match panel {
            Panel::Chat => {
                if refresh || self.chat.is_none() {
                    start = 0;
                    self.chat = None;
                    self.chat_generation += 1;
                }
                ReadStore::Chat(self.chat.take())
            }
            Panel::Changes => {
                if refresh || self.diff.is_none() {
                    start = 0;
                    self.diff = None;
                    self.diff_generation += 1;
                }
                ReadStore::Changes(self.diff.take())
            }
            Panel::Terminal => {
                if reset_terminal {
                    start = 0; self.terminal_index = None;
                    self.terminal_generation += 1;
                    self.clear_terminal_state();
                }
                ReadStore::Terminal(self.terminal_recording,self.terminal_index.take())
            }
            Panel::Explorer => self.explorer_plan.as_ref().map_or(ReadStore::Explorer(self.expanded),|plan|ReadStore::ExplorerSearch(Arc::clone(plan))),
            _ => return,
        };
        if panel != Panel::Chat { self.chat = None; }
        if panel != Panel::Changes { self.diff = None; }
        if panel != Panel::Terminal { self.terminal_index = None; }
        self.display = Display::empty(panel, start);
        match self.reads.enqueue(self.root.clone(), start, store) {
            Ok(()) => self.display.loading = true,
            Err(error) => {
                self.display.error = Some(error.kind().to_string());
                if panel==Panel::Terminal{self.clear_terminal_state();}
                if panel==Panel::Chat{self.chat_selection.reset();self.clear_chat_review();}
            }
        }
        self.rebuild_split();
    }
    pub fn audit_action(&self,command:AuditCommand)->Option<Action>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        self.audit.allowed(command,self.locale()).then_some(Action::Audit{revision:self.audit.revision,command})
    }
    pub fn audit_token(&self)->Option<AuditToken>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        self.audit.token()
    }
    pub fn audit_query(&self)->&str{self.audit.query()}
    pub fn audit_key(&mut self,token:AuditToken,key:Key<'_>)->bool{
        if self.audit_token()!=Some(token) || !self.audit.key(token,key){return false;}
        self.rebuild_audit();true
    }
    pub fn audit_copy_token(&self)->Option<AuditToken>{
        if self.display.panel!=Panel::Audit || self.display.loading || self.display.error.is_some(){return None;}
        let token=AuditToken{revision:self.audit.revision};
        self.audit.export(token,self.locale()).map(|_|token)
    }
    pub fn audit_export(&self,token:AuditToken)->Option<String>{
        if self.audit_copy_token()!=Some(token){return None;}
        self.audit.export(token,self.locale())
    }
    pub fn audit_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)>{
        if self.display.panel!=Panel::Audit{return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.audit_action(command),selected));
        if self.audit.detail.is_some(){add("audit-back",Text::SettingsBack,AuditCommand::Back,false);}
        else{
            add("audit-all-runs",Text::AuditAllRuns,AuditCommand::Run(None),self.audit.run.is_none());
            for run in [AuditRun::Review,AuditRun::Checks]{add(run.id(),run.label(),AuditCommand::Run(Some(run)),self.audit.run==Some(run));}
            add("audit-all-kinds",Text::AuditAllKinds,AuditCommand::Kind(None),self.audit.kind.is_none());
            for kind in AuditKind::ALL{add(kind.id(),kind.label(),AuditCommand::Kind(Some(kind)),self.audit.kind==Some(kind));}
            add("audit-attention",Text::AgentAttention,AuditCommand::Attention,self.audit.attention);
            add("audit-reverse",Text::AuditReverse,AuditCommand::Reverse,self.audit.reverse);
            add("audit-prev",Text::Previous,AuditCommand::Previous,false);
            add("audit-next",Text::Next,AuditCommand::Next,false);
            add("audit-clear",Text::ClearFind,AuditCommand::ClearQuery,false);
        }
        controls
    }
    fn rebuild_audit(&mut self){
        if self.display.panel!=Panel::Audit{return;}
        let rows=self.audit.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.text,
            action:line.command.and_then(|command|self.audit_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_audit_change(&mut self){
        if self.display.panel==Panel::Audit{self.audit.locale_changed();self.rebuild_audit();}
    }
    // The active-panel toolbar is derived from exactly one existing producer.
    // Specialized editors, queries and clipboard actions stay in their adapters.
    fn panel_control_source(panel:Panel)->Option<fn(&Model)->Vec<RawPanelControl>>{
        Some(match panel{
            Panel::Studio=>Self::studio_controls,
            Panel::Context=>Self::context_controls,
            Panel::Visual=>Self::visual_controls,
            Panel::Agents=>Self::agent_controls,
            Panel::Library=>Self::library_controls,
            Panel::Audit=>Self::audit_controls,
            Panel::Models=>Self::model_controls,
            Panel::Jobs=>Self::job_controls,
            Panel::Cluster=>Self::cluster_controls,
            Panel::Performance=>Self::performance_controls,
            Panel::Security=>Self::security_controls,
            Panel::Providers=>Self::provider_controls,
            Panel::Browser=>Self::browser_controls,
            _=>return None,
        })
    }
    pub fn has_active_panel_controls(&self)->bool{Self::panel_control_source(self.display.panel).is_some()}
    pub fn active_panel_controls(&self)->Vec<ControlSpec>{
        Self::panel_control_source(self.display.panel).map(|source|source(self).into_iter().map(ControlSpec::from).collect()).unwrap_or_default()
    }
    pub fn navigation_group(&self)->NavGroup {NavGroup::for_panel(self.display.panel)}
    pub fn navigation_groups(&self)->Vec<(NavGroup,bool)> {NavGroup::ALL.into_iter().map(|g|(g,g==self.navigation_group())).collect()}
    pub fn navigation_panels(&self)->Vec<(Panel,bool)> {self.navigation_group().panels().iter().map(|&p|(p,p==self.display.panel)).collect()}
    pub fn library_navigation_active(&self)->bool {self.display.panel==Panel::Library&&self.library.view==LibraryView::Navigation&&self.library.detail.is_none()}
    pub fn library_enter_action(&self,token:LibraryToken)->Option<Action>{
        if self.library_token()!=Some(token)||!self.library_navigation_active(){return None;}
        let panel=self.library.selected_panel(self.locale()).or_else(||self.library.unique_panel(self.locale()))?;
        self.library_action(LibraryCommand::Open(panel))
    }
    pub fn library_return_action(&self)->Option<Action>{
        if !self.library_navigation_active()||self.navigation_origin.is_none(){return None;}
        let token=self.library_token()?;
        Some(Action::ReturnNavigation{revision:token.revision})
    }
    pub fn library_escape_action(&self,token:LibraryToken)->Option<Action>{
        if self.library_token()!=Some(token)||!self.library.query().is_empty()
            ||self.library.selected_panel(self.locale()).is_some(){return None;}
        self.library_return_action()
    }
    pub fn library_focus_row(&self)->Option<usize>{
        if !self.library_navigation_active(){return None;}
        let panel=self.library.selected_panel(self.locale())?;
        let action=self.library_action(LibraryCommand::Open(panel))?;
        self.display.rows.iter().position(|r|r.action==Some(action))
    }
    pub fn library_action(&self,command:LibraryCommand)->Option<Action> {
        if self.display.panel!=Panel::Library || self.display.loading || self.display.error.is_some(){return None;}
        self.library.allowed(command,self.locale()).then_some(Action::Library{revision:self.library.revision,command})
    }
    pub fn library_token(&self)->Option<LibraryToken> {
        if self.display.panel!=Panel::Library || self.display.loading || self.display.error.is_some(){return None;}
        self.library.token()
    }
    pub fn library_query(&self)->&str {self.library.query()}
    pub fn library_key(&mut self,token:LibraryToken,key:Key<'_>)->bool {
        if self.library_token()!=Some(token) || !self.library.key(token,key){return false;}
        self.rebuild_library();true
    }
    pub fn library_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Library{return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.library_action(command),selected));
        for view in LibraryView::ALL {add(view.id(),view.label(),LibraryCommand::View(view),self.library.view==view);}
        if let Some(detail)=self.library.detail {
            add("library-back",Text::SettingsBack,LibraryCommand::Back,false);
            add("library-favorite",Text::LibraryFavorite,LibraryCommand::Favorite,self.library.favorite(detail));
        } else {
            add("library-clear",Text::ClearFind,LibraryCommand::ClearQuery,false);
            if self.library.view!=LibraryView::Navigation {
                for filter in LibraryFilter::ALL {
                    if filter==LibraryFilter::Archived && self.library.view!=LibraryView::History {continue;}
                    add(filter.id(),filter.label(),LibraryCommand::Filter(filter),self.library.filter==filter);
                }
            }
            if self.library.view==LibraryView::History {
                add("library-all-projects",Text::LibraryAllProjects,LibraryCommand::ProjectScope(None),self.library.scope.is_none());
                for project in Project::ALL {add(project.id(),project.label(),LibraryCommand::ProjectScope(Some(project)),self.library.scope==Some(project));}
            }
        }
        if let Some(action)=self.library_return_action(){controls.push(("library-return",Text::NavReturn,Some(action),false));}
        controls
    }
    fn rebuild_library(&mut self) {
        if self.display.panel!=Panel::Library{return;}
        let rows=self.library.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.text,
            action:line.command.and_then(|command|self.library_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_library_change(&mut self) {
        if self.display.panel==Panel::Library {let _=self.library.advance();self.rebuild_library();}
    }
    pub fn browser_action(&self,command:BrowserCommand)->Option<Action> {
        if self.display.panel!=Panel::Browser || self.display.loading || self.display.error.is_some(){return None;}
        self.browser.allowed(command).then_some(Action::Browser{revision:self.browser.revision,command})
    }
    pub fn browser_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Browser{return Vec::new();}
        self.browser.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.browser_action(command),selected)).collect()
    }
    fn rebuild_browser(&mut self) {
        if self.display.panel!=Panel::Browser{return;}
        let rows=self.browser.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.browser_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_browser_change(&mut self) {
        if self.display.panel==Panel::Browser {self.browser.enter();self.rebuild_browser();}
    }
    pub fn provider_action(&self,command:ProviderCommand)->Option<Action> {
        if self.display.panel!=Panel::Providers || self.display.loading || self.display.error.is_some(){return None;}
        self.providers.allowed(command).then_some(Action::Providers{revision:self.providers.revision,command})
    }
    pub fn provider_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Providers{return Vec::new();}
        self.providers.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.provider_action(command),selected)).collect()
    }
    fn rebuild_providers(&mut self) {
        if self.display.panel!=Panel::Providers{return;}
        let rows=self.providers.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.provider_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_providers_change(&mut self) {
        if self.display.panel==Panel::Providers {self.providers.enter();self.rebuild_providers();}
    }
    pub fn security_action(&self,command:SecurityCommand)->Option<Action> {
        if self.display.panel!=Panel::Security || self.display.loading || self.display.error.is_some(){return None;}
        self.security.allowed(command).then_some(Action::Security{revision:self.security.revision,command})
    }
    pub fn security_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Security{return Vec::new();}
        self.security.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.security_action(command),selected)).collect()
    }
    fn rebuild_security(&mut self) {
        if self.display.panel!=Panel::Security{return;}
        let rows=self.security.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.security_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_security_change(&mut self) {
        if self.display.panel==Panel::Security {self.security.enter();self.rebuild_security();}
    }
    pub fn performance_action(&self,command:PerformanceCommand)->Option<Action> {
        if self.display.panel!=Panel::Performance || self.display.loading || self.display.error.is_some(){return None;}
        self.performance.allowed(command).then_some(Action::Performance{revision:self.performance.revision,command})
    }
    pub fn performance_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Performance{return Vec::new();}
        self.performance.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.performance_action(command),selected)).collect()
    }
    fn rebuild_performance(&mut self) {
        if self.display.panel!=Panel::Performance{return;}
        let rows=self.performance.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.performance_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_performance_change(&mut self) {
        if self.display.panel==Panel::Performance {self.performance.enter();self.rebuild_performance();}
    }
    pub fn cluster_action(&self,command:ClusterCommand)->Option<Action> {
        if self.display.panel!=Panel::Cluster || self.display.loading || self.display.error.is_some(){return None;}
        self.cluster.allowed(command).then_some(Action::Cluster{revision:self.cluster.revision,command})
    }
    pub fn cluster_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Cluster{return Vec::new();}
        self.cluster.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.cluster_action(command),selected)).collect()
    }
    fn rebuild_cluster(&mut self) {
        if self.display.panel!=Panel::Cluster{return;}
        let rows=self.cluster.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.cluster_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_cluster_change(&mut self) {
        if self.display.panel==Panel::Cluster {self.cluster.enter();self.rebuild_cluster();}
    }
    pub fn job_action(&self,command:JobCommand)->Option<Action> {
        if self.display.panel!=Panel::Jobs || self.display.loading || self.display.error.is_some(){return None;}
        self.jobs.allowed(command).then_some(Action::Jobs{revision:self.jobs.revision,command})
    }
    pub fn job_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Jobs{return Vec::new();}
        self.jobs.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.job_action(command),selected)).collect()
    }
    fn rebuild_jobs(&mut self) {
        if self.display.panel!=Panel::Jobs{return;}
        let rows=self.jobs.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.job_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_jobs_change(&mut self) {
        if self.display.panel==Panel::Jobs {self.jobs.enter();self.rebuild_jobs();}
    }
    pub fn model_action(&self,command:ModelCommand)->Option<Action> {
        if self.display.panel!=Panel::Models || self.display.loading || self.display.error.is_some(){return None;}
        self.models.allowed(command).then_some(Action::Models{revision:self.models.revision,command})
    }
    pub fn model_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Models{return Vec::new();}
        self.models.controls().into_iter().map(|(id,label,command,selected)|(id,label,self.model_action(command),selected)).collect()
    }
    fn rebuild_models(&mut self) {
        if self.display.panel!=Panel::Models{return;}
        let rows=self.models.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row{index,text:line.0,action:line.1.and_then(|command|self.model_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_models_change(&mut self) {
        if self.display.panel==Panel::Models {self.models.enter();self.rebuild_models();}
    }
    pub fn agent_action(&self,command:AgentCommand)->Option<Action> {
        if self.display.panel!=Panel::Agents || self.display.loading || self.display.error.is_some(){return None;}
        self.agents.allowed(command).then_some(Action::Agents{revision:self.agents.revision,command})
    }
    pub fn agent_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Agents {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.agent_action(command),selected));
        for view in AgentView::ALL {add(view.id(),view.label(),AgentCommand::View(view),self.agents.view==view);}
        match self.agents.view {
            AgentView::Tasks if self.agents.detail.is_none()=>{
                for filter in AgentFilter::ALL {add(filter.id(),filter.label(),AgentCommand::Filter(filter),self.agents.filter==filter);}
                add("agent-expand",Text::AgentExpand,AgentCommand::ExpandAll,false);
                add("agent-collapse",Text::AgentCollapse,AgentCommand::CollapseAll,false);
            }
            AgentView::Tasks=>add("agent-back",Text::SettingsBack,AgentCommand::Back,false),
            AgentView::Approvals if !self.agents.reviewed()=>add("agent-confirm-review",Text::AgentConfirmReview,AgentCommand::ConfirmReview,false),
            _=>{}
        }
        controls
    }
    fn rebuild_agents(&mut self) {
        if self.display.panel!=Panel::Agents {return;}
        let rows=self.agents.lines(self.locale()).into_iter().enumerate().map(|(index,line)|Row {index,text:line.text,
            action:line.command.and_then(|command|self.agent_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_agents_change(&mut self) {
        if self.display.panel==Panel::Agents {let _=self.agents.advance();self.rebuild_agents();}
    }
    pub fn open_visual_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.visual.revision!=u64::MAX).then_some(Action::OpenVisual(token))
    }
    pub fn visual_action(&self,command:VisualCommand)->Option<Action> {
        if self.display.panel!=Panel::Visual || self.display.loading || self.display.error.is_some() {return None;}
        self.visual.allowed(command).then_some(Action::Visual {revision:self.visual.revision,command})
    }
    pub fn visual_lines(&self)->&[VisualLine] {if self.display.panel==Panel::Visual {&self.visual_lines}else{&[]}}
    pub fn visual_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Visual {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected|controls.push((id,label,self.visual_action(command),selected));
        for sample in VisualSample::ALL {add(sample.id(),sample.label(),VisualCommand::Sample(sample),self.visual.sample==sample);}
        add("visual-fallback",Text::VisualFallback,VisualCommand::Fallback,self.visual.fallback);
        if self.visual.sample==VisualSample::Data && !self.visual.fallback {
            add("visual-table",Text::VisualTable,VisualCommand::Table,self.visual.table);
            for (id,sort) in [("visual-original",VisualSort::Original),("visual-ascending",VisualSort::Ascending),("visual-descending",VisualSort::Descending)] {
                add(id,sort.label(),VisualCommand::Sort(sort),self.visual.sort==sort);
            }
        }
        if self.visual.sample==VisualSample::Question && self.visual.question==QuestionState::Pending && !self.visual.fallback {
            add("visual-submit",Text::VisualSubmit,VisualCommand::Submit,false);
            add("visual-cancel",Text::ComposeCancel,VisualCommand::Cancel,false);
        }
        controls
    }
    fn rebuild_visual(&mut self) {
        if self.display.panel!=Panel::Visual {return;}
        let lines=self.visual.lines(self.locale());
        let rows=lines.iter().enumerate().map(|(index,line)|Row {index,text:line.text(),
            action:line.command.and_then(|command|self.visual_action(command)),diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None}).collect();
        self.visual_lines=lines;
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_visual_change(&mut self) {
        if self.display.panel==Panel::Visual {let _=self.visual.advance();self.rebuild_visual();}
    }
    pub fn open_context_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.context_generation!=u64::MAX).then_some(Action::OpenContext(token))
    }
    pub fn context_token(&self)->Option<ContextToken> {
        if self.display.panel!=Panel::Context || self.display.loading || self.display.error.is_some() || self.context_generation==u64::MAX {return None;}
        Some(ContextToken {generation:self.context_generation,revision:self.composer.revision()})
    }
    pub fn context_action(&self,command:ContextCommand)->Option<Action> {
        let token=self.context_token()?;
        self.composer.context_can(command).then_some(Action::Context {token,command})
    }
    pub fn context_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Context {return Vec::new();}
        let mut result=Vec::new();
        let mut add=|id,label,command,selected|result.push((id,label,self.context_action(command),selected));
        for (id,pin_id,item,pin_label) in [
            ("context-source","context-pin-source",ContextRef::Source,Text::ContextPinSource),
            ("context-changes","context-pin-changes",ContextRef::Changes,Text::ContextPinChanges),
            ("context-terminal","context-pin-terminal",ContextRef::Terminal,Text::ContextPinTerminal),
        ] {
            add(id,item.label(),ContextCommand::ToggleReference(item),self.composer.has_context(item));
            add(pin_id,pin_label,ContextCommand::TogglePin(item),self.composer.context_pinned(item));
        }
        for policy in CompactPolicy::ALL {add(policy.id(),policy.label(),ContextCommand::Policy(policy),self.composer.context_policy()==policy);}
        for (id,label,command) in [
            ("context-preview",Text::ContextPreview,ContextCommand::Preview),("context-apply",Text::ContextApply,ContextCommand::Apply),
            ("context-cancel",Text::ComposeCancel,ContextCommand::Cancel),("context-undo",Text::ContextUndo,ContextCommand::Undo),
        ] {
            if self.context_action(command).is_some() {add(id,label,command,false);}
        }
        result
    }
    pub fn context_summary(&self)->String {
        format!("{}: {} {} · {}: {} · {}: {}",self.text(Text::ComposeTitle),self.composer.body_text().len(),self.text(Text::Bytes),
            self.text(Text::ContextReferences),self.composer.context_count(),self.text(Text::ContextTokens),self.text(Text::ContextUnknown))
    }
    fn rebuild_context(&mut self) {
        if self.display.panel!=Panel::Context {return;}
        let mut rows=Vec::new();
        let mut add=|text:String|rows.push(Row {index:rows.len(),text,action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
        add(self.text(Text::ContextNotice).into());
        add(format!("{}: {}",self.text(Text::ComposeRoute),self.text(self.composer.route().label())));
        add(self.context_summary());
        add(format!("{} · {}",self.text(Text::ContextProtected),self.text(Text::ContextUnknown)));
        add(format!("{} · {}",self.text(Text::ContextHistory),self.text(Text::ContextUnknown)));
        for item in ContextRef::ALL {
            let state=if self.composer.context_pinned(item){Text::ContextPinned}else if self.composer.has_context(item){Text::ContextIncluded}else{Text::ContextExcluded};
            add(format!("{} · {} · {}: {}",self.text(item.label()),self.text(state),self.text(Text::ContextTokens),self.text(Text::ContextUnknown)));
        }
        add(self.toolset_status());
        add(format!("{} · {}: {}",self.text(Text::ContextMemory),self.text(Text::ContextTokens),self.text(Text::ContextUnknown)));
        add(format!("{} / {} / {}: {}",self.text(Text::ContextWindow),self.text(Text::ContextReserve),self.text(Text::ContextUsage),self.text(Text::ContextUnknown)));
        add(format!("{}: {} · {}: {}",self.text(Text::ContextRequestedPolicy),self.text(self.composer.context_policy().label()),self.text(Text::ContextAppliedPolicy),self.text(Text::ContextUnknown)));
        add(self.text(Text::ContextThresholdWarning).into());
        if let Some(remove)=self.composer.context_preview() {
            add(format!("{}: {} → {}",self.text(Text::ContextReferences),self.composer.context_count(),self.composer.context_count()-remove.count_ones()));
            for item in ContextRef::ALL {if remove & item.bit()!=0 {add(format!("{}: {}",self.text(Text::ContextWillExclude),self.text(item.label())));}}
            add(self.text(Text::ContextPreviewWarning).into());
        } else {
            add(format!("{}: {}",self.text(Text::ContextEligible),self.composer.context_eligible().count_ones()));
        }
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_context_change(&mut self) {
        if self.display.panel==Panel::Context {
            self.composer.dismiss_context_preview();
            self.context_generation=self.context_generation.saturating_add(1);
            self.rebuild_context();
        }
    }
    pub fn open_toolset_action(&self)->Option<Action> {
        let token=self.composer_token()?;
        (!self.composer.confirming() && self.studio.revision<u64::MAX-1).then_some(Action::OpenToolset(token))
    }
    pub fn studio_section(&self)->StudioSection {self.studio.section}
    pub fn studio_detail(&self)->Option<StudioItem> {self.studio.detail}
    pub fn studio_action(&self,command:StudioCommand)->Option<Action> {
        if self.display.panel!=Panel::Studio || self.display.loading || self.display.error.is_some() {return None;}
        self.studio.allowed(command,&self.composer).then_some(Action::Studio {revision:self.studio.revision,command})
    }
    fn apply_studio(&mut self,revision:u64,command:StudioCommand)->bool {
        if self.studio_action(command)!=Some(Action::Studio {revision,command}) {return false;}
        if !self.studio.apply(command,&mut self.composer) {return false;}
        self.rebuild_studio();true
    }
    pub fn studio_token(&self)->Option<StudioToken> {
        if self.display.panel!=Panel::Studio || self.display.loading || self.display.error.is_some() {return None;}
        self.studio.edit_token()
    }
    pub fn studio_excerpt(&self)->String {self.studio.body_excerpt()}
    pub fn studio_selected_text(&self,token:StudioToken)->Option<String> {
        if self.studio_token()!=Some(token) {return None;}
        self.studio.selected_text(token)
    }
    pub fn studio_portable(&self,token:StudioToken)->Option<String> {
        if self.studio_token()!=Some(token) {return None;}
        self.studio.portable(token)
    }
    pub fn studio_key(&mut self,token:StudioToken,key:Key<'_>)->bool {
        if self.studio_token()!=Some(token) || !self.studio.key(token,key) {return false;}
        self.rebuild_studio();true
    }
    pub fn requested_exposure(&self,item:StudioItem)->Exposure {self.composer.exposure(item)}
    pub fn toolset_status(&self)->String {self.composer.toolset_status(self.locale())}
    pub fn studio_controls(&self)->Vec<(&'static str,Text,Option<Action>,bool)> {
        if self.display.panel!=Panel::Studio {return Vec::new();}
        let mut controls=Vec::new();
        let mut add=|id,label,command,selected| controls.push((id,label,self.studio_action(command),selected));
        for section in StudioSection::ALL {
            add(section.id(),section.label(),StudioCommand::Section(section),self.studio.section==section);
        }
        if let Some(item)=self.studio.detail {
            add("studio-back",Text::SettingsBack,StudioCommand::Back,false);
            if self.studio.section==StudioSection::Toolset {
                for (id,mode) in [("studio-off",Exposure::Off),("studio-lazy",Exposure::OnDemand),("studio-always",Exposure::Always)] {
                    add(id,mode.label(item),StudioCommand::Mode(item,mode),self.requested_exposure(item)==mode);
                }
            }
            if self.studio.reverting {
                add("studio-revert-confirm",Text::StudioConfirmRevert,StudioCommand::ConfirmRevert,false);
                add("studio-revert-cancel",Text::ComposeCancel,StudioCommand::CancelRevert,false);
            } else if self.studio.section==StudioSection::Skills && self.studio.dirty(item) {
                add("studio-revert",Text::StudioRevert,StudioCommand::RequestRevert,false);
            }
        } else {
            for &item in self.studio.section.items() {add(item.id(),item.label(),StudioCommand::Inspect(item),false);}
        }
        controls
    }
    fn rebuild_studio(&mut self) {
        if self.display.panel!=Panel::Studio {return;}
        let mut rows=Vec::new();
        let mut add=|text:String|rows.push(Row {index:rows.len(),text,action:None,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None});
        add(self.text(Text::StudioNotice).into());
        if let Some(item)=self.studio.detail {
            add(format!("{} · {}",self.text(item.label()),self.text(if item.is_skill(){Text::StudioFixture}else{Text::SettingsNotConnected})));
            add(self.text(item.detail()).into());
            if item.is_skill() && self.studio.section==StudioSection::Skills {
                add(format!("SKILL.md · {} · {}",item.id(),self.text(if self.studio.dirty(item){Text::Modified}else{Text::Unmodified})));
                add(self.text(if self.studio.reverting {Text::StudioRevertQuestion}else{Text::StudioBodyOnly}).into());
            }
            if self.studio.section==StudioSection::Toolset {
                add(format!("{}: {}",self.text(Text::StudioRequested),self.text(self.requested_exposure(item).label(item))));
                add(self.text(Text::StudioNoEffective).into());
            }
        } else {
            for &item in self.studio.section.items() {
                let status=if self.studio.section==StudioSection::Toolset {self.requested_exposure(item).label(item)}
                    else if item.is_skill(){if self.studio.dirty(item){Text::Modified}else{Text::StudioFixture}}
                    else {Text::SettingsNotConnected};
                add(format!("{} · {}",self.text(item.label()),self.text(status)));
            }
        }
        add(self.toolset_status());
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_studio_change(&mut self) {
        if self.display.panel==Panel::Studio {let _=self.studio.advance();self.rebuild_studio();}
    }
    pub fn settings_section(&self) -> SettingsSection { self.settings.section }
    pub fn settings_detail(&self) -> Option<CatalogEntry> { self.settings.detail }
    pub fn settings_action(&self, command: SettingsCommand) -> Option<Action> {
        if self.display.panel!=Panel::Settings || self.display.loading || self.display.error.is_some()
            || self.settings.revision==u64::MAX { return None; }
        let appearance=self.settings.section==SettingsSection::Appearance && self.settings.detail.is_none();
        let sessions=self.settings.section==SettingsSection::Sessions;
        let enabled=match command {
            SettingsCommand::ChatMode(mode)=>appearance&&self.chat_mode!=mode,
            SettingsCommand::ResetAppearance=>appearance&&(self.preferences!=Preferences::default()||self.layout!=LayoutPrefs::default()||self.chat_mode!=ChatMode::default()),
            SettingsCommand::ScanSessions=>sessions&&self.session.is_some(),
            SettingsCommand::PreviewSession(slot)=>sessions&&self.settings.checkpoint_preview.is_none()&&
                self.settings.checkpoints.as_ref().is_some_and(|entries|entries.iter().any(|e|e.slot==slot&&e.state.is_some())),
            SettingsCommand::Theme(theme)=>appearance && self.preferences.theme!=theme,
            SettingsCommand::Locale(locale)=>appearance && self.preferences.locale!=locale,
            SettingsCommand::Layout(command)=>appearance && matches!(command,LayoutCommand::ToggleNavigation|LayoutCommand::ToggleContext|
                LayoutCommand::NavNarrower|LayoutCommand::NavWider|LayoutCommand::ContextNarrower|LayoutCommand::ContextWider|LayoutCommand::PrimarySmaller|LayoutCommand::PrimaryLarger|LayoutCommand::Reset)
                && self.layout.adjusted(command)!=self.layout,
            _=>self.settings.navigation_allowed(command),
        };
        enabled.then_some(Action::Settings { revision:self.settings.revision,command })
    }
    fn apply_settings(&mut self, revision: u64, command: SettingsCommand) -> bool {
        if self.settings_action(command)!=Some(Action::Settings { revision,command }) { return false; }
        match command {
            SettingsCommand::ChatMode(mode)=>{if !self.settings.advance(){return false;}self.chat_mode=mode;}
            SettingsCommand::ResetAppearance=>{
                if !self.settings.advance(){return false;}
                self.preferences=Preferences::default();self.layout=LayoutPrefs::default();self.chat_mode=ChatMode::default();
            }
            SettingsCommand::ScanSessions=>{
                if !self.settings.advance(){return false;}
                let Some(store)=self.session.as_ref()else{return false;};
                self.settings.clear_checkpoints();
                match store.catalog(){
                    Ok(entries)=>self.settings.checkpoints=Some(entries),
                    Err(_)=>self.settings.checkpoint_failed=true,
                }
            }
            SettingsCommand::PreviewSession(slot)=>{
                if !self.settings.advance(){return false;}
                self.settings.checkpoint_preview=Some(slot);
            }
            SettingsCommand::Theme(theme)=>{ if !self.settings.advance() { return false; } self.preferences.theme=theme; }
            SettingsCommand::Locale(locale)=>{ if !self.settings.advance() { return false; } self.preferences.locale=locale; }
            SettingsCommand::Layout(command)=>{ if !self.settings.advance() { return false; } self.layout=self.layout.adjusted(command); }
            _=>if !self.settings.navigate(command) { return false; },
        }
        self.rebuild_settings();
        true
    }
    pub fn settings_sections(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Settings{return Vec::new();}
        SettingsSection::ALL.into_iter().map(|section|ControlSpec{
            id:section.id(),label:section.label(),action:self.settings_action(SettingsCommand::Section(section)),
            selected:self.settings.section==section
        }).collect()
    }
    pub fn settings_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Settings{return Vec::new();}
        let mut raw:Vec<RawPanelControl>=Vec::new();
        if self.settings.section==SettingsSection::Appearance{
            for (id,label,command,selected) in [
                ("settings-light",Text::Light,SettingsCommand::Theme(Theme::Light),self.preferences.theme==Theme::Light),
                ("settings-dark",Text::Dark,SettingsCommand::Theme(Theme::Dark),self.preferences.theme==Theme::Dark),
                ("settings-en",Text::English,SettingsCommand::Locale(Locale::En),self.locale()==Locale::En),
                ("settings-es",Text::Spanish,SettingsCommand::Locale(Locale::Es),self.locale()==Locale::Es),
                ("settings-rendered",Text::ChatRendered,SettingsCommand::ChatMode(ChatMode::Rendered),self.chat_mode==ChatMode::Rendered),
                ("settings-source",Text::ChatSource,SettingsCommand::ChatMode(ChatMode::Source),self.chat_mode==ChatMode::Source),
            ]{raw.push((id,label,self.settings_action(command),selected));}
            for (id,label,command) in LAYOUT_CONTROLS{
                raw.push((id,label,self.settings_action(SettingsCommand::Layout(command)),false));
            }
            raw.push(("settings-reset-appearance",Text::SettingsResetAppearance,self.settings_action(SettingsCommand::ResetAppearance),false));
        }else if self.settings.section==SettingsSection::Sessions{
            raw.push(("settings-scan-checkpoints",Text::SessionScan,self.settings_action(SettingsCommand::ScanSessions),false));
        }
        if let Some(action)=self.settings_action(SettingsCommand::Back){raw.push(("settings-back",Text::SettingsBack,Some(action),false));}
        raw.into_iter().map(ControlSpec::from).collect()
    }
    fn rebuild_settings(&mut self) {
        if self.display.panel!=Panel::Settings { return; }
        let mut rows=Vec::new();
        let mut add=|text:String,action:Option<Action>| {
            rows.push(Row { index:rows.len(),text,action,diff:None,diff_pair:None,terminal:None,chat:None,code:None,fold_action:None });
        };
        let section=self.settings.section;
        if let Some(entry)=self.settings.detail {
            add(format!("{} · {}",self.text(entry.title()),self.text(entry.status().label())),None);
            add(self.text(entry.detail()).into(),None);
            add(format!("{}: {}",self.text(Text::SettingsGate),entry.gate()),None);
            add(self.text(Text::SettingsNoAuthority).into(),None);
        } else if section==SettingsSection::Sessions{
            add(self.text(Text::SessionHistoryNotice).into(),None);
            add(self.session_status().into(),None);
            if self.session.is_none(){add(self.text(Text::SessionDisabled).into(),None);}
            else if self.settings.checkpoint_failed{add(self.text(Text::SessionScanFailed).into(),None);}
            else if let Some(entries)=self.settings.checkpoints.as_ref(){
                if let Some(slot)=self.settings.checkpoint_preview{
                    if let Some(state)=entries.iter().find(|e|e.slot==slot).and_then(|e|e.state.as_ref()){
                        add(format!("{} {slot:02}",self.text(Text::SessionSlot)),None);
                        add(format!("{}: {}",self.text(Text::SettingsTheme),self.text(if state.preferences.theme==Theme::Dark{Text::Dark}else{Text::Light})),None);
                        add(format!("{}: {}",self.text(Text::SettingsLanguage),self.text(if state.preferences.locale==Locale::Es{Text::Spanish}else{Text::English})),None);
                        add(format!("{} · {}",self.locale().panel(state.panel),self.text(if state.chat_mode==ChatMode::Source{Text::ChatSource}else{Text::ChatRendered})),None);
                        add(format!("{}: {} · {}: {}",self.text(Text::SessionTabs),state.tabs.len(),self.text(Text::ExplorerFolders),state.expanded.len()),None);
                        if let Some(w)=state.window{add(format!("{} × {}",w.width,w.height),None);}
                        add(format!("--session-slot {slot}"),None);
                    }
                }else if entries.is_empty(){add(self.text(Text::SessionNoCheckpoints).into(),None);}
                else{
                    for entry in entries{
                        let text=match &entry.state{
                            Some(state)=>format!("{} {:02} · {} · {}: {}",self.text(Text::SessionSlot),entry.slot,self.locale().panel(state.panel),self.text(Text::SessionTabs),state.tabs.len()),
                            None=>format!("{} {:02} · {}",self.text(Text::SessionSlot),entry.slot,self.text(Text::SessionInvalid)),
                        };
                        add(text,self.settings_action(SettingsCommand::PreviewSession(entry.slot)));
                    }
                }
            }else{add(self.text(Text::SessionScanHint).into(),None);}
        } else if section==SettingsSection::Appearance {
            add(format!("{}: {}",self.text(Text::SettingsTheme),self.text(if self.preferences.theme==Theme::Light {Text::Light} else {Text::Dark})),None);
            add(format!("{}: {}",self.text(Text::SettingsLanguage),self.text(if self.preferences.locale==Locale::En {Text::English} else {Text::Spanish})),None);
            add(self.layout_status(),None);
            add(self.text(Text::SettingsAppearanceDetail).into(),None);
            add(self.session_status().into(),None);
        } else {
            add(self.text(Text::SettingsCatalogNotice).into(),None);
            for &entry in section.entries() {
                let action=self.settings_action(SettingsCommand::Inspect(entry));
                add(format!("{} · {}",self.text(entry.title()),self.text(entry.status().label())),action);
            }
        }
        self.display.rows=std::sync::Arc::new(rows);
    }
    fn observe_settings_change(&mut self) {
        if self.display.panel==Panel::Settings {
            let _=self.settings.advance();
            self.rebuild_settings();
        }
    }
    pub fn chat_mode(&self) -> ChatMode { self.chat_mode }
    pub fn composer_token(&self) -> Option<ComposerToken> {
        self.chat_token()?;
        Some(ComposerToken { chat_generation:self.chat_generation,revision:self.composer.revision() })
    }
    pub fn compose_route(&self) -> Route { self.composer.route() }
    pub fn compose_has_context(&self, item: ContextRef) -> bool { self.composer.has_context(item) }
    pub fn compose_prepared(&self) -> bool { self.composer.prepared() }
    pub fn compose_confirming(&self) -> bool { self.composer.confirming() }
    pub fn compose_excerpt(&self) -> String { self.composer.excerpt() }
    pub fn compose_status(&self) -> String { self.composer.status(self.locale()) }
    pub fn compose_selected_text(&self, token: ComposerToken) -> Option<String> {
        if self.composer_token()!=Some(token) { return None; }
        self.composer.selected_text().map(str::to_owned)
    }
    pub fn compose_action(&self, command: ComposeCommand) -> Option<Action> {
        let token=self.composer_token()?;
        self.composer.enabled(command).then_some(Action::Compose { token,command })
    }
    pub fn compose_key(&mut self, token: ComposerToken, key: Key<'_>) -> bool {
        if self.composer_token()!=Some(token) { return false; }
        self.composer.key(key)
    }
    fn apply_compose(&mut self, token: ComposerToken, command: ComposeCommand) -> bool {
        if self.compose_action(command)!=Some(Action::Compose { token,command }) { return false; }
        self.composer.apply(command)
    }
    pub fn chat_token(&self) -> Option<ChatToken> {
        if self.display.panel != Panel::Chat || self.display.loading || self.display.error.is_some() { return None; }
        self.chat.as_ref()?;
        Some(ChatToken { generation:self.chat_generation,start:self.display.start })
    }
    fn invalidate_chat_search(&mut self) {
        if matches!(self.history_pending, Some(HistoryKey::Chat(..))) { self.cancel_history_search(); }
        self.chat_review = None;
        self.chat_review_failed = false;
    }
    fn clear_chat_review(&mut self) {
        self.invalidate_chat_search();
        self.chat_scope = ChatScope::All;
        self.chat_draft.clear();
    }
    pub fn chat_scope(&self) -> ChatScope { self.chat_scope }
    pub fn chat_draft(&self) -> &str { &self.chat_draft }
    pub fn chat_review_status(&self) -> String {
        if matches!(self.history_pending, Some(HistoryKey::Chat(..))) { return self.text(Text::HistorySearching).into(); }
        if self.chat_review_failed { return self.text(Text::ChatSearchFailed).into(); }
        self.chat_review.as_ref().map_or_else(String::new,|r| r.status(self.locale()))
    }
    pub fn chat_match_marker(&self, index: usize) -> &'static str {
        if self.chat_token().is_none() { return ""; }
        self.chat_review.as_ref().map_or("",|r| {
            if r.current()==Some(index) { "▸ " }
            else if r.ids.binary_search(&index).is_ok() { "• " } else { "" }
        })
    }
    pub fn chat_focus_row(&self) -> Option<usize> {
        self.chat_token()?;
        let id = self.chat_review.as_ref()?.current()?;
        self.display.rows.iter().position(|row| row.index==id)
    }
    pub fn chat_review_action(&self, command: ChatCommand) -> Option<Action> {
        let token = self.chat_token()?;
        let enabled = match command {
            ChatCommand::Scope(scope) => scope != self.chat_scope,
            ChatCommand::Clear => self.chat_review.is_some() || self.chat_review_failed ||
                matches!(self.history_pending, Some(HistoryKey::Chat(..))) || !self.chat_draft.is_empty() || self.chat_scope != ChatScope::All,
            ChatCommand::Step { generation,selected,.. } => self.chat_review.as_ref().is_some_and(|r|
                r.generation==generation && r.selected==selected && r.ids.len()>1),
        };
        enabled.then_some(Action::ChatReview { token,command })
    }
    pub fn chat_review_step(&self, forward: bool) -> Option<Action> {
        let r = self.chat_review.as_ref()?;
        self.chat_review_action(ChatCommand::Step { generation:r.generation,selected:r.selected,forward })
    }
    fn apply_chat_review(&mut self, token: ChatToken, command: ChatCommand) -> bool {
        if self.chat_review_action(command) != Some(Action::ChatReview { token,command }) { return false; }
        match command {
            ChatCommand::Scope(scope) => {
                self.chat_scope = scope;
                self.invalidate_chat_search();
            }
            ChatCommand::Clear => self.clear_chat_review(),
            ChatCommand::Step { forward,.. } => {
                if let Some(id) = self.chat_review.as_mut().and_then(|r| r.step(forward)) {
                    let start = id/PAGE_SIZE*PAGE_SIZE;
                    if start != self.display.start { self.update_display(Panel::Chat,start,false); }
                }
            }
        }
        true
    }
    pub fn chat_key(&mut self, token: ChatToken, key: Key<'_>) -> bool {
        if self.chat_token() != Some(token) { return false; }
        match key {
            Key::Insert(value) | Key::Paste(value) => {
                if value.chars().any(char::is_control) || self.chat_draft.len().saturating_add(value.len()) > MAX_QUERY_BYTES { return false; }
                self.chat_draft.push_str(value);
                self.invalidate_chat_search();
            }
            Key::Backspace => {
                if self.chat_draft.is_empty() { return false; }
                let start = unicode::previous(&self.chat_draft,self.chat_draft.len());
                self.chat_draft.truncate(start);
                self.invalidate_chat_search();
            }
            Key::Escape => self.clear_chat_review(),
            Key::Enter => {
                self.invalidate_chat_search();
                if self.chat_draft.is_empty() && self.chat_scope == ChatScope::All { return true; }
                let Some(generation) = self.chat_review_generation.checked_add(1) else {
                    self.chat_review_failed = true; return true;
                };
                self.chat_review_generation = generation;
                let Some(index) = self.chat.as_ref().cloned() else { return false; };
                if self.background_reads {
                    let key = HistoryKey::Chat(token, generation);
                    let work = HistoryWork::Chat { token, revision: generation, index,
                        query: self.chat_draft.clone(), scope: self.chat_scope };
                    if self.reads.enqueue(self.root.clone(), token.start, ReadStore::History(work)).is_ok() {
                        self.history_pending = Some(key);
                    } else { self.chat_review_failed = true; }
                } else {
                    let result = ChatReview::scan(&index,&self.chat_draft,self.chat_scope,generation);
                    self.accept_chat_review(result);
                }
            }
            _ => return false,
        }
        true
    }
    fn accept_chat_review(&mut self, result: io::Result<ChatReview>) {
        match result {
            Ok(review) => {
                let target = review.current().map(|id| id/PAGE_SIZE*PAGE_SIZE);
                self.chat_review = Some(review);
                if let Some(start) = target.filter(|&s| s != self.display.start) {
                    self.update_display(Panel::Chat,start,false);
                }
            }
            Err(_) => self.chat_review_failed = true,
        }
    }
    /// Clipboard payload only for a currently visible, unchanged fixture row.
    /// No clipboard access or effects in the shared model.
    pub fn chat_selection_action(&self,command:ChatSelectionCommand)->Option<Action>{
        let token=self.chat_selection.token(self.chat_token()?)?;
        self.chat_selection.allows(command,&self.display.rows)
            .then_some(Action::ChatSelect{token,command})
    }
    pub fn chat_pick(&self,index:usize)->Option<ControlSpec>{
        let selected=self.chat_selection.contains(index);
        let action=self.chat_selection_action(ChatSelectionCommand::Toggle{index,selected})?;
        Some(ControlSpec{id:"chat-pick",label:if selected{Text::ChatDeselectMessage}else{Text::ChatSelectMessage},
            action:Some(action),selected})
    }
    pub fn chat_selection_status(&self)->String{
        if self.chat_token().is_none(){return String::new();}
        format!("{}: {}",self.text(Text::ChatSelected),self.chat_selection.count())
    }
    pub fn chat_selection_copy_token(&self)->Option<ChatSelectionToken>{
        if self.chat_selection.count()==0{return None;}
        self.chat_selection.token(self.chat_token()?)
    }
    pub fn chat_copy_selected(&self,token:ChatSelectionToken)->Option<String>{
        if self.chat_selection_copy_token()!=Some(token){return None;}
        self.chat_selection.jsonl(&self.display.rows)
    }
    pub fn chat_code_token(&self,index:usize,block:usize)->Option<ChatCodeToken>{
        if self.chat_mode!=ChatMode::Rendered{return None;}
        let page=self.chat_token()?;
        let message=self.display.rows.iter().find(|r|r.index==index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(block)?.code_text()?;
        Some(ChatCodeToken{page,index,block})
    }
    /// Copy the literal displayed code body only. Markdown parsing normalizes
    /// CRLF to LF; the original message copy remains exact and independent.
    pub fn chat_copy_code(&self,token:ChatCodeToken)->Option<String>{
        if self.chat_code_token(token.index,token.block)!=Some(token){return None;}
        let message=self.display.rows.iter().find(|r|r.index==token.index)?.chat.as_ref()?;
        let Markdown::Rendered(blocks)=&message.markdown else{return None;};
        blocks.get(token.block)?.code_text().map(str::to_owned)
    }
    pub fn chat_copy_at(&self,token:ChatToken,index:usize,expected:&str)->Option<String>{
        if self.chat_token()!=Some(token){return None;}
        self.chat_copy(index,expected)
    }
    pub fn chat_copy(&self, index: usize, expected: &str) -> Option<String> {
        if self.display.panel != Panel::Chat || self.display.loading || self.display.error.is_some() {
            return None;
        }
        let message = self.display.rows.iter().find(|row| row.index == index)?.chat.as_ref()?;
        (message.source == expected).then(|| message.source.clone())
    }
    pub fn chat_status(&self) -> String {
        if self.display.panel != Panel::Chat || self.display.error.is_some() { return String::new(); }
        self.chat.as_ref().map_or_else(String::new, |c| format!("{}: {}", self.text(Text::ChatTotal), c.count()))
    }
    pub fn chat_edge_action(&self, last: bool) -> Option<Action> {
        if self.display.panel != Panel::Chat || self.display.error.is_some() { return None; }
        let target = if last { self.chat.as_ref()?.last_start() } else { 0 };
        if target == self.display.start { return None; }
        Some(Action::ChatEdge { generation: self.chat_generation, start: self.display.start, last })
    }
    fn reload_chat(&mut self) -> io::Result<()> {
        self.chat = None;
        self.chat_generation = self.chat_generation.checked_add(1).ok_or_else(|| invalid("chat generation exhausted"))?;
        self.chat = Some(Arc::new(ChatIndex::build(regular_file(&self.root.join("messages.jsonl"), MAX_FILE_BYTES)?)?));
        Ok(())
    }
    pub fn diff_copy_token(&self) -> Option<DiffCopyToken> {
        if self.display.panel != Panel::Changes || self.display.loading || self.display.error.is_some() { return None; }
        self.diff.as_ref()?.copy_page(self.display.start)?;
        Some(DiffCopyToken { generation: self.diff_generation, start: self.display.start })
    }
    pub fn diff_copy_page(&self, token: DiffCopyToken) -> Option<String> {
        if self.diff_copy_token() != Some(token) { return None; }
        self.diff.as_ref()?.copy_page(token.start).map(str::to_owned)
    }
    pub fn diff_file_index(&self) -> Option<usize> {
        self.diff_copy_token()?;
        let diff = self.diff.as_ref()?;
        self.diff_focus
            .filter(|&row| row >= self.display.start && row < self.display.start.saturating_add(PAGE_SIZE))
            .and_then(|row| diff.file_at(row))
            .or_else(|| diff.file_at(self.display.start))
    }
    pub fn diff_hunk(&self)->Option<usize>{
        let token=self.diff_copy_token()?;
        let row=self.diff_focus.filter(|&row|row>=token.start&&row<token.start.saturating_add(PAGE_SIZE)).unwrap_or(token.start);
        self.diff.as_ref()?.hunk_for(row,token.start)
    }
    pub fn diff_section_token(&self,hunk:bool)->Option<DiffSectionToken>{
        let page=self.diff_copy_token()?;
        let scope=if hunk{DiffCopyScope::Hunk(self.diff_hunk()?)}else{DiffCopyScope::File(self.diff_file_index()?)};
        Some(DiffSectionToken{page,scope})
    }
    pub fn diff_copy_section(&self,token:DiffSectionToken)->Option<String>{
        if self.diff_section_token(matches!(token.scope,DiffCopyScope::Hunk(_)))!=Some(token){return None;}
        let diff=self.diff.as_ref()?;
        match token.scope{
            DiffCopyScope::File(index)=>diff.copy_file(index),
            DiffCopyScope::Hunk(start)=>diff.copy_hunk(start),
        }.map(str::to_owned)
    }
    pub fn diff_hunk_status(&self)->String{
        let Some((ordinal,count))=self.diff_hunk().and_then(|h|self.diff.as_ref()?.hunk_ordinal(h))else{return String::new();};
        format!("{} {ordinal}/{count}",self.text(Text::DiffHunk))
    }
    pub fn diff_file_count(&self) -> usize {
        if self.diff_copy_token().is_none() { 0 } else { self.diff.as_ref().map_or(0, |d| d.files.len()) }
    }
    pub fn diff_file_action(&self, to: usize) -> Option<Action> {
        let from = self.diff_file_index()?;
        if from == to || to >= self.diff_file_count() { return None; }
        Some(Action::FocusDiffFile { generation: self.diff_generation, start: self.display.start, from, to })
    }
    pub fn diff_file_step(&self, forward: bool) -> Option<Action> {
        let from = self.diff_file_index()?;
        self.diff_file_action(if forward { from.checked_add(1)? } else { from.checked_sub(1)? })
    }
    pub fn diff_file_status(&self) -> String {
        let Some(index) = self.diff_file_index() else { return String::new(); };
        let Some(file) = self.diff.as_ref().and_then(|d| d.files.get(index)) else { return String::new(); };
        format!("{} {}/{} · {} · +{} / −{} · {} {}", self.text(Text::DiffFiles), index+1,
            self.diff_file_count(), file.name(), file.summary.added, file.summary.removed,
            file.summary.hunks, self.text(Text::Hunks))
    }
    pub fn primary_focus_row(&self)->Option<usize>{
        match self.display.panel{
            Panel::Chat=>self.chat_focus_row(),
            Panel::Changes=>self.diff_focus_row(),
            Panel::Terminal=>self.terminal_focus_row(),
            Panel::Library=>self.library_focus_row(),
            Panel::Source=>{
                self.source_token()?;
                // Explicit goto/find sets selected_line. Otherwise do not
                // force scroll merely because ordinary typing moves a caret.
                let line=self.tabs.get(self.source)?.selected_line?.checked_sub(1)?;
                self.display.rows.iter().position(|r|r.index==line)
            }
            _=>None,
        }
    }
    pub fn diff_focus_row(&self) -> Option<usize> {
        self.diff_copy_token()?;
        let anchor = self.diff_focus?;
        self.presentation_display().rows.iter().position(|r| r.index == anchor ||
            r.diff_pair.as_ref().is_some_and(|pair|
                pair.old.as_ref().is_some_and(|cell| cell.index == anchor) ||
                pair.new.as_ref().is_some_and(|cell| cell.index == anchor)))
    }
    pub fn diff_context_collapsed(&self) -> bool { self.diff_context_collapsed }
    pub fn diff_context_action(&self, collapsed: bool) -> Option<Action> {
        let token = self.diff_copy_token()?;
        (self.diff_context_collapsed != collapsed).then_some(Action::SetDiffContext {
            generation: token.generation, start: token.start, collapsed,
        })
    }
    pub fn diff_action(&self, command: DiffJump) -> Option<Action> {
        let token = self.diff_copy_token()?;
        let to = self.diff.as_ref()?.anchor(token.start, self.diff_focus, command)?;
        Some(Action::JumpDiff { generation: token.generation, start: token.start, from: self.diff_focus, to, command })
    }
    /// Same ordered, localized controls in both native candidates. Disabled
    /// controls are explicit and callbacks capture the presented action.
    pub fn chat_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Chat{return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("chat-rendered",Text::ChatRendered,(self.chat_mode!=ChatMode::Rendered).then_some(Action::SetChatMode(ChatMode::Rendered)),self.chat_mode==ChatMode::Rendered),
            ("chat-source",Text::ChatSource,(self.chat_mode!=ChatMode::Source).then_some(Action::SetChatMode(ChatMode::Source)),self.chat_mode==ChatMode::Source),
            ("chat-first",Text::ChatFirst,self.chat_edge_action(false),false),
            ("chat-last",Text::ChatLast,self.chat_edge_action(true),false),
            ("chat-all",Text::ChatAll,self.chat_review_action(ChatCommand::Scope(ChatScope::All)),self.chat_scope==ChatScope::All),
            ("chat-user",Text::ChatUser,self.chat_review_action(ChatCommand::Scope(ChatScope::User)),self.chat_scope==ChatScope::User),
            ("chat-assistant",Text::ChatAssistant,self.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)),self.chat_scope==ChatScope::Assistant),
            ("chat-prev-match",Text::PreviousMatch,self.chat_review_step(false),false),
            ("chat-next-match",Text::NextMatch,self.chat_review_step(true),false),
            ("chat-clear",Text::ClearFind,self.chat_review_action(ChatCommand::Clear),false),
            ("chat-select-page",Text::ChatSelectPage,self.chat_selection_action(ChatSelectionCommand::SelectPage),false),
            ("chat-clear-selection",Text::ChatClearSelection,self.chat_selection_action(ChatSelectionCommand::Clear),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn terminal_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Terminal{return Vec::new();}
        let recording=self.terminal_recording;
        let raw:Vec<RawPanelControl>=vec![
            ("terminal-main",Text::TerminalMain,(recording!=TerminalRecording::Main).then_some(Action::SetTerminalRecording(TerminalRecording::Main)),recording==TerminalRecording::Main),
            ("terminal-build",Text::TerminalBuild,(recording!=TerminalRecording::Build).then_some(Action::SetTerminalRecording(TerminalRecording::Build)),recording==TerminalRecording::Build),
            ("terminal-test",Text::TerminalTest,(recording!=TerminalRecording::Test).then_some(Action::SetTerminalRecording(TerminalRecording::Test)),recording==TerminalRecording::Test),
            ("terminal-first",Text::TerminalFirst,self.terminal_action(TerminalCommand::First),false),
            ("terminal-last",Text::TerminalLast,self.terminal_action(TerminalCommand::Last),false),
            ("terminal-range",Text::TerminalRange,self.terminal_action(TerminalCommand::ToggleRange),self.terminal_extend),
            ("terminal-select-page",Text::TerminalSelectPage,self.terminal_action(TerminalCommand::SelectPage),false),
            ("terminal-clear-range",Text::TerminalClearSelection,self.terminal_action(TerminalCommand::ClearSelection),false),
            ("terminal-prev-match",Text::PreviousMatch,self.terminal_step(false),false),
            ("terminal-next-match",Text::NextMatch,self.terminal_step(true),false),
            ("terminal-clear-search",Text::ClearFind,self.terminal_action(TerminalCommand::ClearSearch),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn diff_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Changes{return Vec::new();}
        let ready=self.diff_copy_token().is_some();
        let raw:Vec<RawPanelControl>=vec![
            ("diff-unified",Text::DiffUnified,(ready&&self.diff_mode!=DiffMode::Unified).then_some(Action::SetDiffMode(DiffMode::Unified)),self.diff_mode==DiffMode::Unified),
            ("diff-paired",Text::DiffSideBySide,(ready&&self.diff_mode!=DiffMode::SideBySide).then_some(Action::SetDiffMode(DiffMode::SideBySide)),self.diff_mode==DiffMode::SideBySide),
            ("diff-collapse",Text::DiffCollapseContext,self.diff_context_action(true),self.diff_context_collapsed),
            ("diff-expand",Text::DiffExpandContext,self.diff_context_action(false),false),
            ("diff-prev-file",Text::DiffPreviousFile,self.diff_file_step(false),false),
            ("diff-next-file",Text::DiffNextFile,self.diff_file_step(true),false),
            ("prev-block",Text::PrevBlock,self.diff_action(DiffJump::PreviousBlock),false),
            ("next-block",Text::NextBlock,self.diff_action(DiffJump::NextBlock),false),
            ("prev-hunk",Text::PrevHunk,self.diff_action(DiffJump::PreviousHunk),false),
            ("next-hunk",Text::NextHunk,self.diff_action(DiffJump::NextHunk),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn review_copy_controls(&self)->Vec<CopySpec>{
        match self.display.panel{
            Panel::Chat=>self.chat_selection_copy_token().map(|token|CopySpec{
                id:"chat-copy-selected",label:Text::ChatCopySelection,token:ReviewCopy::Chat(token)
            }).into_iter().collect(),
            Panel::Changes=>{
                let mut specs=self.diff_copy_token().map(|token|CopySpec{
                    id:"diff-copy-page",label:Text::DiffCopyPage,token:ReviewCopy::Diff(token)
                }).into_iter().collect::<Vec<_>>();
                for (id,label,hunk) in [("diff-copy-file",Text::DiffCopyFile,false),("diff-copy-hunk",Text::DiffCopyHunk,true)]{
                    if let Some(token)=self.diff_section_token(hunk){
                        specs.push(CopySpec{id,label,token:ReviewCopy::DiffSection(token)});
                    }
                }
                specs
            },
            Panel::Terminal=>[("terminal-copy-page",Text::TerminalCopyPage,false),
                ("terminal-copy-selection",Text::TerminalCopySelection,true)].into_iter().filter_map(|(id,label,selection)|
                    self.terminal_copy_token(selection).map(|token|CopySpec{id,label,token:ReviewCopy::Terminal(token)})).collect(),
            _=>Vec::new(),
        }
    }
    pub fn review_copy(&self,token:ReviewCopy)->Option<String>{
        match token{
            ReviewCopy::Diff(token)=>self.diff_copy_page(token),
            ReviewCopy::DiffSection(token)=>self.diff_copy_section(token),
            ReviewCopy::Terminal(token)=>self.terminal_copy(token),
            ReviewCopy::Chat(token)=>self.chat_copy_selected(token),
            ReviewCopy::ChatCode(token)=>self.chat_copy_code(token),
        }
    }
    pub fn diff_status(&self) -> String {
        if self.display.panel != Panel::Changes || self.display.error.is_some() { return String::new(); }
        self.diff.as_ref().map_or_else(String::new, |d| {
            let s = d.summary;
            format!("+{} / −{} · {} {} · {} {} · {} {}",
                s.added, s.removed, d.files.len(), self.text(Text::DiffFiles), s.hunks, self.text(Text::Hunks),
                s.blocks, self.text(Text::ChangeBlocks))
        })
    }
    fn reload_diff(&mut self) -> io::Result<()> {
        self.diff = None;
        self.diff_generation = self.diff_generation.checked_add(1).ok_or_else(|| invalid("diff generation exhausted"))?;
        let file = regular_file(&self.root.join("changes.diff"), MAX_FILE_BYTES)?;
        let mut text = String::new();
        file.take(MAX_FILE_BYTES + 1).read_to_string(&mut text)?;
        self.diff = Some(Diff::parse(text)?);
        Ok(())
    }
    pub fn preferences(&self) -> Preferences { self.preferences }
    pub fn locale(&self) -> Locale { self.preferences.locale }
    pub fn palette(&self) -> Palette { self.preferences.theme.palette() }
    pub fn text(&self, key: Text) -> &'static str { self.locale().text(key) }
    pub fn localized_notice(&self) -> String {
        self.notice.map_or_else(String::new, |notice| notice.render(self.locale()))
    }
    pub fn split_axis(&self) -> Option<SplitAxis> {
        if self.display.panel != Panel::Source { return None; }
        self.split.as_ref().map(|s| s.axis)
    }
    pub fn split_display(&self) -> Option<&Display> { self.split_page.as_ref() }
    pub fn split_axis_action(&self, axis: SplitAxis) -> Option<Action> {
        if self.display.panel != Panel::Source || self.display.error.is_some() || self.display.loading { return None; }
        self.tabs.get(self.source)?;
        (self.split_axis() != Some(axis)).then_some(Action::SetSplit(axis))
    }
    pub fn split_action(&self, command: SplitCommand) -> Option<Action> {
        if self.display.panel != Panel::Source || self.display.loading { return None; }
        let split = self.split.as_ref()?;
        let page = self.split_page.as_ref()?;
        let enabled = match command {
            SplitCommand::Previous => page.can_previous(),
            SplitCommand::Next => page.can_next(),
            SplitCommand::Close => true,
            SplitCommand::PinActive => self.tabs.get(self.source).is_some_and(|t|
                self.display.error.is_none() && (t.id != split.tab || self.display.start != split.start)),
            SplitCommand::Swap => !page.loading && page.error.is_none() && self.tabs.get(self.source).is_some()
                && self.display.error.is_none()
                && (self.tabs.get(self.source).is_some_and(|t| t.id != split.tab) || self.display.start != split.start),
        };
        enabled.then_some(Action::Split { generation: split.generation, command })
    }
    fn next_split_generation(&mut self) -> Option<u64> {
        self.split_generation = self.split_generation.checked_add(1)?;
        Some(self.split_generation)
    }
    fn set_split(&mut self, axis: SplitAxis) -> bool {
        if self.split_axis_action(axis).is_none() { return false; }
        let Some(tab) = self.tabs.get(self.source) else { return false; };
        let (id, revision) = (tab.id, tab.revision);
        let Some(generation) = self.next_split_generation() else { return false; };
        if let Some(split) = self.split.as_mut() {
            split.axis = axis;
            split.generation = generation;
        } else {
            self.split = Some(Split { axis, tab: id, start: self.display.start,
                generation, observed_revision: revision });
        }
        self.rebuild_split();
        true
    }
    fn apply_split(&mut self, generation: u64, command: SplitCommand) -> bool {
        if self.split_action(command) != Some(Action::Split { generation, command }) { return false; }
        let Some(next) = self.next_split_generation() else { return false; };
        if command == SplitCommand::Close {
            if self.background_reads { self.reads.cancel(); }
            self.split = None;
            self.split_page = None;
            return true;
        }
        let Some(split) = self.split.as_mut() else { return false; };
        split.generation = next;
        match command {
            SplitCommand::Previous => split.start = split.start.saturating_sub(PAGE_SIZE),
            SplitCommand::Next => split.start += PAGE_SIZE,
            SplitCommand::PinActive => {
                let Some(tab) = self.tabs.get(self.source) else { return false; };
                split.tab = tab.id;
                split.start = self.display.start;
                split.observed_revision = tab.revision;
            }
            SplitCommand::Swap => {
                let Some(source) = self.tabs.source_for(split.tab) else { return false; };
                let Some(active) = self.tabs.get(self.source) else { return false; };
                let target_start = split.start;
                split.tab = active.id;
                split.start = self.display.start;
                split.observed_revision = active.revision;
                self.source = source;
                self.update_display(Panel::Source, target_start, false);
                return true;
            }
            SplitCommand::Close => return false,
        }
        self.rebuild_split();
        true
    }
    fn rebuild_split(&mut self) {
        let previous = self.split_page.take();
        let Some(split) = self.split.as_ref() else { return; };
        let Some(source) = self.tabs.source_for(split.tab) else {
            // A clean tab was closed. Never retain a dangling reference.
            self.split = None;
            return;
        };
        if self.display.panel != Panel::Source || self.display.loading { return; }
        let Some(tab) = self.tabs.get(source) else { return; };
        let revision = tab.revision;
        let token = tab.token();
        let paged = matches!(&tab.content, Content::Paged);
        let unchanged = revision == split.observed_revision;
        let mut start = split.start;
        if revision != split.observed_revision {
            if let Some(count) = tab.lines() {
                start = start.min(count.saturating_sub(1) / PAGE_SIZE * PAGE_SIZE);
            } else { start = 0; }
        }
        // Invalidate queued UI events when any primary update rebuilds the preview.
        let Some(generation) = self.next_split_generation() else { self.split = None; return; };
        if let Some(split) = self.split.as_mut() {
            split.start = start;
            split.observed_revision = revision;
            split.generation = generation;
        }
        if self.background_reads {
            self.reads.cancel();
            if paged {
                // A primary in-memory edit need not reread an unrelated pinned
                // page. Explicit refresh/primary disk navigation clears this cache.
                if let Some(page) = previous.filter(|p| unchanged && !p.loading
                    && p.error.is_none() && p.start == start
                    && p.source_name.as_deref() == Some(source.name().as_str())) {
                    self.split_page = Some(page);
                    return;
                }
                let work = SourceWork::Page { source, token, split: Some(generation) };
                self.split_page = Some(self.enqueue_source(work, start, Self::loading_source(source, start)));
                return;
            }
        }
        self.split_page = Some(match self.source_page(source, start, false) {
            Ok(page) => page,
            Err(error) => {
                let mut page = Display::empty(Panel::Source, start);
                page.source_name = Some(source.name());
                page.error = Some(format!("{}", error.kind()));
                page
            }
        });
    }
    pub fn tabs(&self) -> Vec<TabView> { self.tabs.views(self.source) }
    pub fn tab_navigation_action(&self, forward:bool, reorder:bool) -> Option<Action> {
        if self.display.panel!=Panel::Source || self.display.loading { return None; }
        let id=self.tabs.get(self.source)?.id;
        let neighbor=self.tabs.adjacent(id,forward)?;
        Some(if reorder { Action::MoveTab{id,neighbor,forward} }
             else { Action::StepTab{from:id,to:neighbor,forward} })
    }
    pub fn tab_controls(&self) -> Vec<ControlSpec> {
        if self.display.panel!=Panel::Source || self.tabs.get(self.source).is_none() {return Vec::new();}
        let active=self.tabs.get(self.source).map(|t|t.id);
        vec![
            ("tab-prev",Text::TabPrevious,self.tab_navigation_action(false,false),false).into(),
            ("tab-next",Text::TabNext,self.tab_navigation_action(true,false),false).into(),
            ("tab-left",Text::TabMoveLeft,self.tab_navigation_action(false,true),false).into(),
            ("tab-right",Text::TabMoveRight,self.tab_navigation_action(true,true),false).into(),
            ("close-others",Text::CloseOthers,active.and_then(|id|self.close_request_action(CloseScope::Others(id))),false).into(),
            ("close-all-tabs",Text::CloseAllTabs,self.close_request_action(CloseScope::AllTabs),false).into(),
            ("reveal-source",Text::RevealSource,self.reveal_source_action(),false).into(),
        ]
    }
    pub fn editor_notice(&self) -> String { self.notice.map_or_else(String::new, |notice| notice.render(Locale::En)) }
    pub fn source_token(&self) -> Option<SourceToken> {
        if self.display.panel != Panel::Source || self.display.error.is_some() || self.display.loading { return None; }
        let tab = self.tabs.get(self.source)?;
        matches!(&tab.content, Content::Text(_)).then(|| tab.token())
    }
    pub fn input_mode(&self) -> Option<InputMode> {
        self.source_token()?;
        Some(self.tabs.get(self.source)?.input.mode)
    }
    pub fn input_status(&self) -> String {
        if self.source_token().is_none() { return String::new(); }
        let Some(tab) = self.tabs.get(self.source) else { return String::new(); };
        match tab.input.mode {
            InputMode::Find => format!("{}: {}│", self.text(Text::Find), tab.input.draft),
            InputMode::Line => format!("{}: {}│", self.text(Text::Line), tab.input.draft),
            InputMode::Edit => tab.cursor_status().map_or_else(String::new, |(head, size, line)| {
                let mut status = format!("{} {head} · {} {size}\n{line}", self.text(Text::CursorByte), self.text(Text::SelectedBytes));
                if let Some(c) = self.composition().filter(|c| !c.text.is_empty()) {
                    status.push_str("\nIME: ");
                    status.push_str(&c.text);
                }
                status
            }),
        }
    }
    pub fn selected_text(&self, token: SourceToken) -> Option<String> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) { return None; }
        self.tabs.get(self.source)?.selection_text().map(str::to_owned)
    }
    /// Only the currently visible primary editor may accept a pointer hit.
    /// No text mutation, revision change or draft cancellation occurs.
    pub fn pointer_select(&mut self, token: SourceToken, line: usize, byte: usize,
        mode: PointerSelection) -> bool {
        self.pointer_end();
        self.composition_cancel();
        if !self.pointer_hit_visible(token, line) {
            return false;
        }
        let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
        if !tab.pointer_select(token, line, byte, mode) { return false; }
        self.notice = None;
        self.update_display(Panel::Source, self.display.start, false);
        true
    }
    fn pointer_hit_visible(&self, token: SourceToken, line: usize) -> bool {
        self.source_token() == Some(token) && self.input_mode() == Some(InputMode::Edit)
            && self.display.rows.iter().any(|row| row.action == Some(Action::GoToLine { token, line }))
    }
    pub fn pointer_active(&self) -> bool {
        self.pointer_drag.is_some_and(|drag| self.source_token() == Some(drag.token)
            && self.input_mode() == Some(InputMode::Edit))
    }
    pub fn pointer_begin(&mut self, token: SourceToken, line: usize, byte: usize, mode: PointerSelection) -> bool {
        if !self.pointer_select(token, line, byte, mode) { return false; }
        let Some(tab) = self.tabs.get(self.source) else { return false; };
        self.pointer_drag = Some(pointer::PointerDrag { token, initial: tab.selection, mode });
        true
    }
    pub fn pointer_move(&mut self, token: SourceToken, line: usize, byte: usize) -> bool {
        let Some(drag) = self.pointer_drag else { return false; };
        if drag.token != token || !self.pointer_hit_visible(token, line) { return false; }
        let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
        if !tab.pointer_drag(drag, line, byte) { return false; }
        self.update_display(Panel::Source, self.display.start, false);
        true
    }
    pub fn pointer_end(&mut self) -> bool { self.pointer_drag.take().is_some() }
    pub fn composition(&self) -> Option<&Composition> {
        self.composition.as_ref().filter(|c| self.source_token() == Some(c.token)
            && self.input_mode() == Some(InputMode::Edit))
    }
    pub fn composition_cancel(&mut self) -> bool { self.composition.take().is_some() }
    pub fn native_text(&self, token: SourceToken) -> Option<NativeText> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) { return None; }
        let tab = self.tabs.get(self.source)?;
        let Content::Text(buffer) = &tab.content else { return None; };
        NativeText::new(buffer.text(), tab.selection, self.composition())
    }
    pub fn native_mark(&mut self, token: SourceToken, range: Option<std::ops::Range<usize>>,
        value: &str, selected: Option<std::ops::Range<usize>>) -> Result<(), EditError> {
        let projected = self.native_text(token).ok_or(EditError::Stale)?;
        if !projected.accepts_mark(range.as_ref()) { return Err(EditError::InvalidRange); }
        let cursor = match selected {
            Some(r) => {
                let bytes = byte_range(value, r).ok_or(EditError::InvalidRange)?;
                Some((bytes.start, bytes.end))
            }
            None => None,
        };
        self.composition_update(token, value, cursor)
    }
    pub fn native_replace(&mut self, token: SourceToken, range: Option<std::ops::Range<usize>>,
        value: &str) -> Result<bool, EditError> {
        let projected = self.native_text(token).ok_or(EditError::Stale)?;
        if projected.marked.is_some() {
            if !projected.accepts_mark(range.as_ref()) { return Err(EditError::InvalidRange); }
            return self.composition_commit(token, value);
        }
        let bytes = byte_range(&projected.text, range.unwrap_or(projected.selected))
            .ok_or(EditError::InvalidRange)?;
        // Native mutation may not split graphemes, including CRLF. Explicit
        // byte-range fixture APIs retain their separate exact-byte contract.
        if !unicode::boundary(&projected.text, bytes.start) || !unicode::boundary(&projected.text, bytes.end) {
            return Err(EditError::InvalidRange);
        }
        self.pointer_end();
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        let (changed, line) = tab.native_replace(token, bytes, value)?;
        self.notice = None;
        self.update_display(Panel::Source, (line-1)/PAGE_SIZE*PAGE_SIZE, false);
        Ok(changed)
    }
    pub fn composition_update(&mut self, token: SourceToken, text: &str,
        cursor: Option<(usize, usize)>) -> Result<(), EditError> {
        if self.source_token() != Some(token) || self.input_mode() != Some(InputMode::Edit) {
            return Err(EditError::Stale);
        }
        let tab = self.tabs.get(self.source).ok_or(EditError::Missing)?;
        let selection = tab.selection;
        let mut next = self.composition().cloned().unwrap_or(Composition {
            token, original: selection, text: String::new(), cursor: None,
        });
        if next.token != token || next.original != selection { return Err(EditError::Stale); }
        next.update(text, cursor)?;
        self.pointer_end();
        self.composition = Some(next);
        Ok(())
    }
    pub fn composition_commit(&mut self, token: SourceToken, text: &str) -> Result<bool, EditError> {
        let Some(composition) = self.composition.take() else { return Err(EditError::Stale); };
        if composition.token != token || self.source_token() != Some(token)
            || self.input_mode() != Some(InputMode::Edit)
            || self.tabs.get(self.source).map(|t| t.selection) != Some(composition.original) {
            return Err(EditError::Stale);
        }
        // An empty commit is cancellation, not deletion of selected text.
        if text.is_empty() { return Ok(false); }
        if text.len() > MAX_PREEDIT_BYTES || text.chars().any(char::is_control) { return Err(EditError::InvalidQuery); }
        self.apply_keyboard(token, Key::Insert(text))
    }
    pub fn keyboard_input(&mut self, token: SourceToken, key: Key<'_>) -> bool {
        if self.source_token() != Some(token) { return false; }
        self.pointer_end();
        self.composition_cancel();
        match self.apply_keyboard(token, key) {
            Ok(handled) => { self.notice = None; handled }
            Err(error) => { self.notice = Some(Notice::EditRejected(error)); true }
        }
    }
    fn apply_keyboard(&mut self, token: SourceToken, key: Key<'_>) -> Result<bool, EditError> {
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        match key {
            Key::Find => { tab.input.open(InputMode::Find); return Ok(true); }
            Key::Line => { tab.input.open(InputMode::Line); return Ok(true); }
            _ => {}
        }
        if tab.input.mode != InputMode::Edit {
            match key {
                Key::Insert(value) | Key::Paste(value) => tab.input.insert(value)?,
                Key::Backspace => { let _ = tab.input.draft.pop(); }
                Key::Escape => tab.input.reset(),
                Key::Enter => {
                    let mode = tab.input.mode;
                    let draft = tab.input.draft.clone();
                    match mode {
                        InputMode::Find => self.find_text(token, &draft)?,
                        InputMode::Line => self.goto_line(token, draft.parse::<usize>().map_err(|_| EditError::InvalidRange)?)?,
                        InputMode::Edit => return Ok(false),
                    }
                    if let Some(tab) = self.tabs.get_mut(self.source) { tab.input.reset(); }
                }
                _ => return Ok(false),
            }
            return Ok(true);
        }
        if matches!(key, Key::Copy | Key::PasteRequest) { return Ok(false); }
        let line = tab.keyboard_edit(token, key)?;
        self.update_display(Panel::Source, (line - 1) / PAGE_SIZE * PAGE_SIZE, false);
        Ok(true)
    }
    pub fn find_action(&self, query: FixtureQuery) -> Option<Action> {
        Some(Action::Find { token: self.source_token()?, query })
    }
    pub fn match_action(&self, forward: bool) -> Option<Action> {
        let token = self.source_token()?;
        let search = self.tabs.get(self.source)?.search.as_ref()?;
        (search.matches.len() > 1).then_some(Action::MatchStep { token, generation: search.generation, selected: search.selected, forward })
    }
    pub fn clear_find_action(&self) -> Option<Action> {
        let token = self.source_token()?;
        let generation = self.tabs.get(self.source)?.search.as_ref()?.generation;
        Some(Action::ClearFind { token, generation })
    }
    pub fn edge_line_action(&self, last: bool) -> Option<Action> {
        let token = self.source_token()?;
        let count = self.tabs.get(self.source)?.lines()?;
        (count > 0).then_some(Action::GoToLine { token, line: if last { count } else { 1 } })
    }
    pub fn search_status(&self) -> String { self.search_status_for(Locale::En) }
    pub fn search_status_for(&self, locale: Locale) -> String {
        if self.source_token().is_none() { return String::new(); }
        let Some(tab) = self.tabs.get(self.source) else { return String::new(); };
        let query = tab.search.as_ref().map_or_else(String::new, |s| s.status_for(locale));
        let selected = tab.selected_line.map_or_else(String::new, |line| format!("{} {line}", locale.text(Text::SelectedLine)));
        if query.is_empty() { selected } else if selected.is_empty() { query } else { format!("{query} · {selected}") }
    }
    /// Arbitrary literal text is supported by the model. The lab adapters
    /// also expose keyboard entry through the focused laboratory editor.
    pub fn find_text(&mut self, token: SourceToken, query: &str) -> Result<(), EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.source_token() != Some(token) { return Err(EditError::Stale); }
        let tab = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        let line = tab.find(token, query)?;
        let start = line.map_or(tab.start, |line| (line - 1) / PAGE_SIZE * PAGE_SIZE);
        self.notice = None;
        self.update_display(Panel::Source, start, false);
        Ok(())
    }
    pub fn goto_line(&mut self, token: SourceToken, line: usize) -> Result<(), EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.source_token() != Some(token) { return Err(EditError::Stale); }
        self.tabs.get_mut(self.source).ok_or(EditError::Missing)?.goto(token, line)?;
        self.notice = None;
        self.update_display(Panel::Source, (line - 1) / PAGE_SIZE * PAGE_SIZE, false);
        Ok(())
    }
    pub fn fold_batch_action(&self,collapse:bool)->Option<Action>{
        let token=self.source_token()?;
        let tab=self.tabs.get(self.source)?;
        tab.planned_folds(collapse)?;
        Some(Action::SetAllFolds{token,generation:tab.fold_generation,collapse})
    }
    pub fn editor_input_action(&self,find:bool)->Option<Action>{
        let token=self.source_token()?;
        let wanted=if find{InputMode::Find}else{InputMode::Line};
        (self.input_mode()!=Some(wanted)).then_some(Action::EditorInput{token,find})
    }
    pub fn editor_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Source || self.tabs.get(self.source).is_none(){return Vec::new();}
        let mode=self.input_mode();
        let raw:Vec<RawPanelControl>=vec![
            ("comment",Text::Comment,self.editor_action(EditCommand::Comment),false),
            ("undo",Text::Undo,self.editor_action(EditCommand::Undo),false),
            ("redo",Text::Redo,self.editor_action(EditCommand::Redo),false),
            ("discard",Text::Discard,self.editor_action(EditCommand::Discard),false),
            ("fold-all",Text::FoldAll,self.fold_batch_action(true),false),
            ("unfold-all",Text::UnfoldAll,self.fold_batch_action(false),false),
            ("find-input",Text::Find,self.editor_input_action(true),mode==Some(InputMode::Find)),
            ("line-input",Text::GoToLine,self.editor_input_action(false),mode==Some(InputMode::Line)),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn editor_search_controls(&self)->Vec<ControlSpec>{
        if self.source_token().is_none(){return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("find-fixture",Text::FindFixture,self.find_action(FixtureQuery::Fixture),false),
            ("find-comment",Text::FindEdit,self.find_action(FixtureQuery::Comment),false),
            ("find-const",Text::FindConst,self.find_action(FixtureQuery::Const),false),
            ("previous-match",Text::PreviousMatch,self.match_action(false),false),
            ("next-match",Text::NextMatch,self.match_action(true),false),
            ("clear-find",Text::ClearFind,self.clear_find_action(),false),
            ("first-line",Text::FirstLine,self.edge_line_action(false),false),
            ("last-line",Text::LastLine,self.edge_line_action(true),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn editor_split_controls(&self)->Vec<ControlSpec>{
        if self.display.panel!=Panel::Source||self.tabs.get(self.source).is_none(){return Vec::new();}
        let raw:Vec<RawPanelControl>=vec![
            ("split-side",Text::SideBySide,self.split_axis_action(SplitAxis::SideBySide),self.split_axis()==Some(SplitAxis::SideBySide)),
            ("split-stack",Text::Stacked,self.split_axis_action(SplitAxis::Stacked),self.split_axis()==Some(SplitAxis::Stacked)),
            ("split-pin",Text::PinActive,self.split_action(SplitCommand::PinActive),false),
            ("split-swap",Text::SwapPanes,self.split_action(SplitCommand::Swap),false),
            ("split-close",Text::CloseSplit,self.split_action(SplitCommand::Close),false),
        ];
        raw.into_iter().map(ControlSpec::from).collect()
    }
    pub fn editor_action(&self, command: EditCommand) -> Option<Action> {
        if self.display.panel != Panel::Source || self.display.loading { return None; }
        let tab = self.tabs.get(self.source)?;
        tab.can(command).then_some(Action::Edit { tab: tab.id, revision: tab.revision, command })
    }
    pub fn editor_status(&self) -> String { self.editor_status_for(Locale::En) }
    pub fn editor_status_for(&self, locale: Locale) -> String {
        if self.display.panel != Panel::Source { return String::new(); }
        match self.tabs.get(self.source) {
            Some(tab) => {
                let mode = match &tab.content {
                    Content::Text(_) => if tab.dirty() { Text::Modified } else { Text::Unmodified },
                    Content::Paged => Text::LargeReadOnly,
                    Content::Unsupported => Text::Unsupported,
                };
                if tab.external_change { format!("{} · {}", locale.text(mode), locale.text(Text::External)) }
                else { locale.text(mode).into() }
            }
            None => locale.text(Text::NotLoaded).into(),
        }
    }
    fn read_source(&self) -> io::Result<Loaded> {
        read_source_fixture(&self.root, self.source)
    }
    fn prepare_source(&mut self, refresh: bool) -> io::Result<()> {
        if self.tabs.get(self.source).is_some() {
            if refresh {
                let observed = self.read_source();
                if let Some(tab) = self.tabs.get_mut(self.source) { tab.refresh(observed)?; }
            }
            return Ok(());
        }
        let loaded = self.read_source()?;
        self.tabs.open(self.source, loaded).map_err(|_| io::Error::other("tab limit"))
    }
    /// Exact tab/revision and UTF-8 byte range; native typing adapter still pending.
    pub fn replace_editor_text(&mut self, tab: u64, revision: u64,
        range: std::ops::Range<usize>, text: &str) -> Result<bool, EditError> {
        self.pointer_end();
        self.composition_cancel();
        if self.display.panel != Panel::Source || self.display.loading { return Err(EditError::Stale); }
        let active = self.tabs.get_mut(self.source).ok_or(EditError::Missing)?;
        if active.id != tab { return Err(EditError::Stale); }
        let changed = active.replace(revision, range, text)?;
        if changed { self.update_display(Panel::Source, 0, false); }
        Ok(changed)
    }
    pub fn explorer_token(&self)->Option<ExplorerToken>{
        (self.display.panel==Panel::Explorer).then_some(ExplorerToken{revision:self.explorer_revision})
    }
    pub fn explorer_draft(&self)->&str{&self.explorer_draft}
    pub fn explorer_filter(&self)->ExplorerFilter{
        self.explorer_plan.as_ref().map_or(ExplorerFilter::All,|p|p.filter)
    }
    fn explorer_return_start(&self)->usize{
        if self.explorer_plan.is_some(){self.explorer_result_start}else{self.explorer_start}
    }
    pub fn explorer_status(&self)->String{
        if self.display.panel!=Panel::Explorer{return String::new();}
        self.explorer_plan.as_ref().map_or_else(String::new,|p|
            format!("{}: {} · {} {:?}",self.text(Text::ExplorerCandidates),p.count(),self.text(Text::Find),p.query))
    }
    fn submit_explorer(&mut self,filter:ExplorerFilter)->bool{
        let Some(revision)=self.explorer_revision.checked_add(1) else{return false;};
        let plan=if self.explorer_draft.trim().is_empty() && filter==ExplorerFilter::All {None}
            else {
                let Ok(plan)=ExplorerPlan::build(&self.explorer_draft,filter,revision) else{return false;};
                Some(Arc::new(plan))
            };
        self.explorer_revision=revision;
        self.explorer_plan=plan;
        self.explorer_result_start=0;
        self.update_display(Panel::Explorer,self.explorer_return_start(),false);
        true
    }
    pub fn explorer_key(&mut self,token:ExplorerToken,key:Key<'_>)->bool{
        if self.explorer_token()!=Some(token){return false;}
        match key{
            Key::Insert(value)|Key::Paste(value)=>{
                if value.chars().any(char::is_control)||self.explorer_draft.len().saturating_add(value.len())>MAX_QUERY_BYTES{return false;}
                self.explorer_draft.push_str(value);
                true
            }
            Key::Backspace=>{
                if self.explorer_draft.is_empty(){return false;}
                let at=unicode::previous(&self.explorer_draft,self.explorer_draft.len());
                self.explorer_draft.truncate(at);true
            }
            Key::Enter=>self.submit_explorer(self.explorer_filter()),
            Key::Escape=>self.clear_explorer(),
            _=>false,
        }
    }
    fn clear_explorer(&mut self)->bool{
        if self.explorer_plan.is_none() && self.explorer_draft.is_empty(){return false;}
        let Some(revision)=self.explorer_revision.checked_add(1) else{return false;};
        self.explorer_revision=revision;
        self.explorer_draft.clear();
        let had_plan=self.explorer_plan.take().is_some();
        self.explorer_result_start=0;
        if had_plan {self.update_display(Panel::Explorer,self.explorer_start,false);}
        true
    }
    pub fn explorer_filter_action(&self,filter:ExplorerFilter)->Option<Action>{
        let token=self.explorer_token()?;
        (self.explorer_filter()!=filter).then_some(Action::ExplorerFilter{revision:token.revision,filter})
    }
    pub fn explorer_clear_action(&self)->Option<Action>{
        let token=self.explorer_token()?;
        (self.explorer_plan.is_some()||!self.explorer_draft.is_empty()).then_some(Action::ExplorerClear{revision:token.revision})
    }
    pub fn explorer_edge_action(&self,last:bool)->Option<Action>{
        let token=self.explorer_token()?;
        if self.display.loading||self.display.error.is_some(){return None;}
        let target=if last{
            self.explorer_plan.as_ref().map_or_else(||(FOLDER_COUNT+self.expanded.iter().filter(|&&open|open).count()*FILES_PER_FOLDER-1)/PAGE_SIZE*PAGE_SIZE,|p|p.last_start())
        }else{0};
        (target!=self.display.start).then_some(Action::ExplorerEdge{revision:token.revision,start:self.display.start,last})
    }
    pub fn explorer_controls(&self)->Vec<ControlSpec>{
        if self.explorer_token().is_none(){return Vec::new();}
        let filter=self.explorer_filter();
        vec![
            ("explorer-all",Text::ExplorerAll,self.explorer_filter_action(ExplorerFilter::All),filter==ExplorerFilter::All),
            ("explorer-folders",Text::ExplorerFolders,self.explorer_filter_action(ExplorerFilter::Folders),filter==ExplorerFilter::Folders),
            ("explorer-files",Text::ExplorerFiles,self.explorer_filter_action(ExplorerFilter::Files),filter==ExplorerFilter::Files),
            ("explorer-clear",Text::ClearFind,self.explorer_clear_action(),false),
            ("explorer-first",Text::ExplorerFirst,self.explorer_edge_action(false),false),
            ("explorer-last",Text::ExplorerLast,self.explorer_edge_action(true),false),
        ].into_iter().map(ControlSpec::from).collect()
    }
    pub fn reveal_source_action(&self)->Option<Action>{
        if self.display.panel!=Panel::Source||self.display.loading||self.display.error.is_some(){return None;}
        if !matches!(self.source,Source::File{..}){return None;}
        Some(Action::RevealSource{tab:self.tabs.get(self.source)?.token()})
    }
    fn reveal_fixture_node(&mut self,folder:usize,file:Option<usize>)->Option<usize>{
        if folder>=FOLDER_COUNT||file.is_some_and(|n|n>=FILES_PER_FOLDER){return None;}
        let revision=self.explorer_revision.checked_add(1)?;
        self.explorer_revision=revision;
        self.explorer_plan=None;self.explorer_draft.clear();self.explorer_result_start=0;
        self.expanded[folder]=true;
        let anchor=folder+self.expanded[..folder].iter().filter(|&&open|open).count()*FILES_PER_FOLDER+file.map_or(0,|n|n+1);
        Some(anchor/PAGE_SIZE*PAGE_SIZE)
    }
    pub fn can_open_large_source(&self) -> bool {
        self.display.panel == Panel::Source && self.source != Source::Large && self.tabs.can_open(Source::Large)
    }

    fn visible_action(&self, action: Action) -> bool {
        self.display.panel == Panel::Explorer && self.display.error.is_none()
            && self.display.rows.iter().any(|row| row.action == Some(action))
    }

    /// Returns false for a boundary no-op; errors clear the previous page so
    /// another panel's contents cannot be mistaken for the requested one.
    pub fn dispatch(&mut self, action: Action) -> bool {
        self.pointer_end();
        self.composition_cancel();
        let (panel, start) = match action {
            Action::OpenNavigation=>{
                // Explicit new search, preserving project/conversation favorites.
                if !self.library.open_navigation(){return false;}
                if self.display.panel==Panel::Library {self.rebuild_library();}
                else {
                    self.navigation_origin=Some(self.display.panel);
                    self.update_display(Panel::Library,0,false);
                }
                return true;
            }
            Action::ReturnNavigation{revision}=>{
                if self.library_return_action()!=Some(Action::ReturnNavigation{revision}){return false;}
                let Some(origin)=self.navigation_origin.take()else{return false;};
                return self.dispatch(Action::Select(origin));
            }
            Action::Audit {revision,command}=>{
                if self.audit_action(command)!=Some(Action::Audit{revision,command}){return false;}
                let locale=self.locale();
                if !self.audit.apply(command,locale){return false;}
                self.rebuild_audit();return true;
            }
            Action::Browser {revision,command}=>{
                if self.browser_action(command)!=Some(Action::Browser{revision,command}) || !self.browser.apply(command){return false;}
                self.rebuild_browser();return true;
            }
            Action::Providers {revision,command}=>{
                if self.provider_action(command)!=Some(Action::Providers{revision,command}) || !self.providers.apply(command){return false;}
                self.rebuild_providers();return true;
            }
            Action::Security {revision,command}=>{
                if self.security_action(command)!=Some(Action::Security{revision,command}) || !self.security.apply(command){return false;}
                self.rebuild_security();return true;
            }
            Action::Performance {revision,command}=>{
                if self.performance_action(command)!=Some(Action::Performance{revision,command}) || !self.performance.apply(command){return false;}
                self.rebuild_performance();return true;
            }
            Action::Cluster {revision,command}=>{
                if self.cluster_action(command)!=Some(Action::Cluster{revision,command}) || !self.cluster.apply(command){return false;}
                self.rebuild_cluster();return true;
            }
            Action::Jobs {revision,command}=>{
                if self.job_action(command)!=Some(Action::Jobs{revision,command}) || !self.jobs.apply(command){return false;}
                self.rebuild_jobs();return true;
            }
            Action::Models {revision,command}=>{
                if self.model_action(command)!=Some(Action::Models{revision,command}) || !self.models.apply(command){return false;}
                self.rebuild_models();return true;
            }
            Action::Library {revision,command}=>{
                if self.library_action(command)!=Some(Action::Library{revision,command}) {return false;}
                let locale=self.locale();
                if !self.library.apply(command,locale){return false;}
                if !self.library_navigation_active(){self.navigation_origin=None;}
                if let LibraryCommand::Open(panel)=command {
                    // Same fixture root and existing navigation semantics; no project switch.
                    return self.dispatch(Action::Select(panel));
                }
                self.rebuild_library();return true;
            }
            Action::Agents {revision,command}=>{
                if self.agent_action(command)!=Some(Action::Agents{revision,command}) {return false;}
                if !self.agents.apply(command){return false;}
                self.rebuild_agents();return true;
            }
            Action::OpenVisual(token) => {
                if self.open_visual_action()!=Some(Action::OpenVisual(token)) {return false;}
                self.update_display(Panel::Visual,0,false);return true;
            }
            Action::Visual {revision,command} => {
                if self.visual_action(command)!=Some(Action::Visual {revision,command}) {return false;}
                if !self.visual.apply(command) {return false;}
                self.rebuild_visual();return true;
            }
            Action::OpenContext(token) => {
                if self.open_context_action()!=Some(Action::OpenContext(token)) {return false;}
                self.update_display(Panel::Context,0,false);return true;
            }
            Action::Context {token,command} => {
                if self.context_action(command)!=Some(Action::Context {token,command}) {return false;}
                if !self.composer.context_apply(command) {return false;}
                self.rebuild_context();return true;
            }
            Action::OpenToolset(token) => {
                if self.open_toolset_action()!=Some(Action::OpenToolset(token)) {return false;}
                self.update_display(Panel::Studio,0,false);
                return self.studio_action(StudioCommand::Section(StudioSection::Toolset))
                    .is_some_and(|action|self.dispatch(action));
            }
            Action::Studio { revision,command } => return self.apply_studio(revision,command),
            Action::Settings { revision,command } => return self.apply_settings(revision,command),
            Action::Compose { token,command } => return self.apply_compose(token,command),
            Action::Terminal { token,revision,command } => return self.apply_terminal(token,revision,command),
            Action::SetTerminalRecording(recording) if self.display.panel == Panel::Terminal && recording != self.terminal_recording => {
                self.terminal_recording = recording;
                self.terminal_index = None;
                self.clear_terminal_state();
                self.update_display(Panel::Terminal,0,true);
                return true;
            }
            Action::SetDiffMode(mode) if self.display.panel == Panel::Changes && !self.display.loading
                && self.display.error.is_none() => {
                if self.diff_mode == mode { return false; }
                self.diff_mode = mode;
                self.rebuild_diff_view();
                return true;
            }
            Action::FocusDiffFile { generation, start, from, to } => {
                if self.diff_file_action(to) != Some(Action::FocusDiffFile { generation, start, from, to }) { return false; }
                let Some(anchor) = self.diff.as_ref().and_then(|d| d.files.get(to)).map(|f| f.start) else { return false; };
                self.diff_focus = Some(anchor);
                let target = anchor / PAGE_SIZE * PAGE_SIZE;
                if target == self.display.start { return true; }
                (Panel::Changes, target)
            }
            Action::SetDiffContext { collapsed, .. } => {
                if self.diff_context_action(collapsed) != Some(action) { return false; }
                self.diff_context_collapsed = collapsed;
                self.rebuild_diff_view();
                return true;
            }
            Action::SaveSession => return self.save_session(),
            Action::Layout(command) => return self.apply_layout(command),
            Action::NewWindow | Action::RequestClose(CloseScope::Window) => return false, // native effects
            Action::RequestClose(scope) => return self.begin_close(scope),
            Action::ConfirmClose(id) => return self.confirm_tab_close(id),
            Action::CancelClose(id) => {
                if self.close_cancel_action() != Some(Action::CancelClose(id)) { return false; }
                self.close_review = None;
                self.notice = None;
                return true;
            }
            Action::SetChatMode(mode) if self.display.panel == Panel::Chat => {
                if self.chat_mode == mode { return false; }
                self.chat_mode = mode;
                return true;
            }
            Action::ChatReview { token,command } => return self.apply_chat_review(token,command),
            Action::ChatSelect { command,.. } => {
                if self.chat_selection_action(command)!=Some(action){return false;}
                return self.chat_selection.apply(command,&self.display.rows);
            }
            Action::ChatEdge { generation, start, last } => {
                if self.chat_edge_action(last) != Some(action) || generation != self.chat_generation || start != self.display.start { return false; }
                let target = if last { self.chat.as_deref().map_or(0, ChatIndex::last_start) } else { 0 };
                (Panel::Chat, target)
            }
            Action::JumpDiff { to, command, .. } => {
                if self.diff_action(command) != Some(action) { return false; }
                self.diff_focus = Some(to);
                let target = to / PAGE_SIZE * PAGE_SIZE;
                if target == self.display.start { return true; }
                (Panel::Changes, target)
            }
            Action::SetLocale(locale) => {
                if self.preferences.locale == locale { return false; }
                self.preferences.locale = locale;
                self.rebuild_diff_view();
                self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
                return true;
            }
            Action::SetTheme(theme) => {
                if self.preferences.theme == theme { return false; }
                self.preferences.theme = theme;
                self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
                return true;
            }
            Action::SetSplit(axis) => return self.set_split(axis),
            Action::Split { generation, command } => return self.apply_split(generation, command),
            Action::Find { token, query } => return self.find_text(token, query.text()).is_ok(),
            Action::GoToLine { token, line } => return self.goto_line(token, line).is_ok(),
            Action::EditorInput { token,find }=>{
                if self.editor_input_action(find)!=Some(action){return false;}
                return self.keyboard_input(token,if find{Key::Find}else{Key::Line});
            }
            Action::SetAllFolds { collapse,.. }=>{
                if self.fold_batch_action(collapse)!=Some(action){return false;}
                let Some(tab)=self.tabs.get_mut(self.source)else{return false;};
                if !tab.set_all_folds(collapse){return false;}
                (Panel::Source,self.display.start)
            }
            Action::ToggleFold { token, line, collapsed } => {
                if self.source_token() != Some(token) || !self.display.rows.iter().any(|r| r.fold_action == Some(action)) { return false; }
                let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
                if !tab.toggle_fold(line, collapsed) { return false; }
                (Panel::Source, self.display.start)
            }
            Action::MatchStep { token, generation, selected, forward } if self.source_token() == Some(token) => {
                let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
                let Some(search) = tab.search.as_mut() else { return false; };
                if search.generation != generation || search.selected != selected { return false; }
                let Some(found) = search.step(forward) else { return false; };
                tab.selected_line = Some(found.line);
                tab.select_match(found);
                (Panel::Source, (found.line - 1) / PAGE_SIZE * PAGE_SIZE)
            }
            Action::ClearFind { token, generation } if self.source_token() == Some(token) => {
                let Some(tab) = self.tabs.get_mut(self.source) else { return false; };
                if tab.search.as_ref().map(|s| s.generation) != Some(generation) { return false; }
                tab.search = None;
                tab.selected_line = None;
                (Panel::Source, tab.start)
            }
            Action::Select(panel) if panel != self.display.panel =>
                (panel, if panel == Panel::Explorer { self.explorer_return_start() } else if panel == Panel::Source { self.tabs.get(self.source).map_or(0, |t| t.start) } else { 0 }),
            Action::StepTab { to,forward,.. } => {
                if self.tab_navigation_action(forward,false)!=Some(action) {return false;}
                let Some(source)=self.tabs.source_for(to) else {return false;};
                self.source=source;
                (Panel::Source,self.tabs.get(source).map_or(0,|t|t.start))
            }
            Action::MoveTab { id,neighbor,forward } => {
                if self.tab_navigation_action(forward,true)!=Some(action) || !self.tabs.move_adjacent(id,neighbor,forward) {return false;}
                self.close_review=None;
                return true;
            }
            Action::SelectTab(id) if self.display.panel == Panel::Source => {
                let Some(source) = self.tabs.source_for(id) else { return false; };
                self.source = source;
                (Panel::Source, self.tabs.get(source).map_or(0, |t| t.start))
            }
            Action::CloseTab(id) if self.display.panel == Panel::Source => {
                let active = self.tabs.source_for(id) == Some(self.source);
                match self.tabs.close(id) {
                    Ok(next) if active => {
                        if let Some(source) = next {
                            self.source = source;
                            (Panel::Source, self.tabs.get(source).map_or(0, |t| t.start))
                        } else {
                            self.source = Source::Large;
                            (Panel::Explorer, self.explorer_return_start())
                        }
                    }
                    Ok(_) => (Panel::Source, self.display.start),
                    Err(EditError::Dirty) => {
                        self.notice = Some(Notice::DirtyClose);
                        return self.begin_close(CloseScope::Tab(id));
                    }
                    Err(_) => return false,
                }
            }
            Action::Edit { tab, revision, command } if self.display.panel == Panel::Source && !self.display.loading => {
                let Some(active) = self.tabs.get_mut(self.source) else { return false; };
                if active.id != tab || active.revision != revision { return false; }
                if command == EditCommand::Discard {
                    if !active.can(command) { return false; }
                    return self.begin_close(CloseScope::Discard(tab));
                }
                match active.edit(revision, command) {
                    Ok(true) => (Panel::Source, 0),
                    Ok(false) | Err(EditError::Stale) => return false,
                    Err(error) => {
                        self.notice = Some(Notice::EditRejected(error));
                        return true;
                    }
                }
            }
            Action::ExplorerFilter { filter,.. } => {
                if self.explorer_filter_action(filter)!=Some(action){return false;}
                return self.submit_explorer(filter);
            }
            Action::ExplorerClear { .. } => {
                if self.explorer_clear_action()!=Some(action){return false;}
                return self.clear_explorer();
            }
            Action::ExplorerEdge { last,.. } => {
                if self.explorer_edge_action(last)!=Some(action){return false;}
                let target=if last{self.explorer_plan.as_ref().map_or_else(||(FOLDER_COUNT+self.expanded.iter().filter(|&&open|open).count()*FILES_PER_FOLDER-1)/PAGE_SIZE*PAGE_SIZE,|p|p.last_start())}else{0};
                (Panel::Explorer,target)
            }
            Action::ExplorerOpen { revision,start,node } => {
                if !self.visible_action(action) || self.explorer_plan.as_ref().map(|p|p.revision)!=Some(revision)||self.display.start!=start{return false;}
                match node{
                    ExplorerNode::Folder(folder)=>{
                        let Some(target)=self.reveal_fixture_node(folder,None)else{return false;};
                        (Panel::Explorer,target)
                    }
                    ExplorerNode::File(folder,file)=>{
                        if folder>=FOLDER_COUNT||file>=FILES_PER_FOLDER{return false;}
                        let source=Source::File{folder,file};
                        if !self.tabs.can_open(source){self.notice=Some(Notice::TabLimit);return true;}
                        self.source=source;
                        (Panel::Source,self.tabs.get(source).map_or(0,|t|t.start))
                    }
                }
            }
            Action::RevealSource { .. } => {
                if self.reveal_source_action()!=Some(action){return false;}
                let Source::File{folder,file}=self.source else{return false;};
                let Some(target)=self.reveal_fixture_node(folder,Some(file))else{return false;};
                (Panel::Explorer,target)
            }
            Action::ToggleFolder(folder) if self.visible_action(action) && folder < FOLDER_COUNT => {
                self.expanded[folder] = !self.expanded[folder];
                // Keep the toggled directory on the resulting page even if
                // collapsing it removes all rows on a later page.
                let anchor = folder + self.expanded[..folder].iter().filter(|&&open| open).count() * FILES_PER_FOLDER;
                (Panel::Explorer, anchor / PAGE_SIZE * PAGE_SIZE)
            }
            Action::OpenFile { folder, file } if self.visible_action(action)
                && folder < FOLDER_COUNT && file < FILES_PER_FOLDER => {
                let source = Source::File { folder, file };
                if !self.tabs.can_open(source) {
                    self.notice = Some(Notice::TabLimit);
                    return true;
                }
                self.source = source;
                (Panel::Source, self.tabs.get(source).map_or(0, |t| t.start))
            }
            Action::OpenLargeSource if self.can_open_large_source() => {
                self.source = Source::Large;
                (Panel::Source, self.tabs.get(self.source).map_or(0, |t| t.start))
            }
            Action::Select(_) => return false,
            Action::Previous if self.display.can_previous() => {
                let start=if self.display.panel==Panel::Source && self.source_token().is_some(){
                    let Some(page)=self.tabs.get(self.source).and_then(|t|t.adjacent_visible_page(self.display.start,false))else{return false;};page
                }else{self.display.start.saturating_sub(PAGE_SIZE)};
                (self.display.panel,start)
            }
            Action::Next if self.display.can_next() => {
                let start=if self.display.panel==Panel::Source && self.source_token().is_some(){
                    let Some(page)=self.tabs.get(self.source).and_then(|t|t.adjacent_visible_page(self.display.start,true))else{return false;};page
                }else{self.display.start+PAGE_SIZE};
                (self.display.panel,start)
            }
            Action::Refresh => (self.display.panel, self.display.start),
            _ => return false,
        };
        self.notice = None;
        if !matches!(action, Action::FocusDiffFile { .. } | Action::JumpDiff { .. }) { self.diff_focus = None; }
        self.update_display(panel, start, action == Action::Refresh);
        true
    }

    fn update_display(&mut self, panel: Panel, mut start: usize, refresh: bool) {
        // Any physical page change or refresh supersedes a pending search.
        // Accepted results clear their pending key before requesting a page.
        self.cancel_history_search();
        // A review cannot revive after navigating away and back to the same
        // panel/active tab. Content revisions independently guard direct edits.
        let active=self.tabs.get(self.source).map(|t|t.id);
        if self.close_review.as_ref().is_some_and(|r|r.snapshot.panel!=panel || r.snapshot.active!=active) {
            self.close_review=None;
        }
        if panel==Panel::Audit && (refresh || self.display.panel!=Panel::Audit){self.audit.enter();}
        if panel==Panel::Browser && (refresh || self.display.panel!=Panel::Browser) {self.browser.enter();}
        if panel!=Panel::Browser {self.browser.dismiss_review();}
        if panel==Panel::Providers && (refresh || self.display.panel!=Panel::Providers) {self.providers.enter();}
        if panel!=Panel::Providers {self.providers.dismiss_preview();}
        if panel==Panel::Security && (refresh || self.display.panel!=Panel::Security) {self.security.enter();}
        if panel!=Panel::Security {self.security.dismiss_review();}
        if panel==Panel::Performance && (refresh || self.display.panel!=Panel::Performance) {self.performance.enter();}
        if panel!=Panel::Performance {self.performance.dismiss_preview();}
        if panel==Panel::Cluster && (refresh || self.display.panel!=Panel::Cluster) {self.cluster.enter();}
        if panel!=Panel::Cluster {self.cluster.dismiss_preview();}
        if panel==Panel::Jobs && (refresh || self.display.panel!=Panel::Jobs) {self.jobs.enter();}
        if panel!=Panel::Jobs {self.jobs.dismiss_preview();}
        if panel==Panel::Models && (refresh || self.display.panel!=Panel::Models) {self.models.enter();}
        if panel!=Panel::Models {self.models.dismiss_review();}
        if panel==Panel::Library && (refresh || self.display.panel!=Panel::Library) {self.library.enter();}
        if panel!=Panel::Library&&self.display.panel==Panel::Library{self.navigation_origin=None;}
        if panel==Panel::Agents && (refresh || self.display.panel!=Panel::Agents) {self.agents.enter();}
        if panel!=Panel::Agents {self.agents.dismiss_review();}
        if panel==Panel::Visual && (refresh || self.display.panel!=Panel::Visual) {self.visual.enter();}
        if panel!=Panel::Visual {self.visual_lines.clear();}
        if panel==Panel::Context && (refresh || self.display.panel!=Panel::Context) {self.context_generation=self.context_generation.saturating_add(1);}
        if panel!=Panel::Context || refresh {self.composer.dismiss_context_preview();}
        if panel==Panel::Settings && (refresh || self.display.panel!=Panel::Settings) { self.settings.reset_view(); }
        if panel!=Panel::Settings&&self.display.panel==Panel::Settings{self.settings.clear_checkpoints();}
        if panel==Panel::Studio && (refresh || self.display.panel!=Panel::Studio) { self.studio.reset_view(); }
        if panel != Panel::Chat || refresh { self.chat_selection.reset();self.clear_chat_review(); self.composer.dismiss_transient(); }
        else if start!=self.display.start {self.chat_selection.reset();}
        self.diff_view = None;
        self.terminal_view = None;
        if panel != Panel::Terminal || refresh { self.clear_terminal_state(); }
        else if start != self.display.start && !self.terminal_extend { self.reset_terminal_selection(); }
        if panel != Panel::Changes || refresh {
            self.diff_focus = None;
            self.diff_context_collapsed = false;
        }
        if panel == Panel::Explorer {
            if self.explorer_plan.is_some(){self.explorer_result_start=start;}else{self.explorer_start=start;}
        }
        if panel != Panel::Source {
            self.source_indexes.clear();
        } else {
            let tabs = &self.tabs;
            self.source_indexes.retain(|(source, _)| tabs.get(*source).is_some());
        }
        if self.background_reads && panel == Panel::Source {
            self.update_source_background(start, refresh);
            return;
        }
        if self.background_reads && matches!(panel, Panel::Chat | Panel::Changes | Panel::Terminal | Panel::Explorer) {
            self.queue_read(panel, start, refresh);
            return;
        }
        self.reads.cancel();
        if panel != Panel::Terminal { self.terminal_index = None; }
        if panel != Panel::Chat { self.chat = None; }
        let ready = if panel == Panel::Chat {
            self.diff = None;
            if refresh || self.chat.is_none() {
                start = 0;
                self.reload_chat()
            } else { Ok(()) }
        } else if panel == Panel::Source {
            self.diff = None;
            self.prepare_source(refresh)
        } else if panel == Panel::Changes {
            if refresh || self.diff.is_none() {
                start = 0;
                self.reload_diff()
            } else { Ok(()) }
        } else if panel == Panel::Terminal {
            self.diff = None;
            if refresh || self.terminal_index.is_none() {
                start = 0;
                self.terminal_index = None;
                self.clear_terminal_state();
                self.terminal_generation.checked_add(1).ok_or_else(|| invalid("terminal generation exhausted"))
                    .and_then(|generation| {
                        self.terminal_generation = generation;
                        TerminalIndex::load(&self.root,self.terminal_recording,None)
                    }).map(|index| self.terminal_index = Some(Arc::new(index)))
            } else { Ok(()) }
        } else { self.diff = None; Ok(()) };
        if panel == Panel::Source && refresh {
            if let Some(tab) = self.tabs.get(self.source) { start = tab.start; }
        }
        self.display = match ready.and_then(|()| self.load(panel, start)) {
            Ok(page) => page,
            Err(error) => {
                let mut page = Display::empty(panel, start);
                // Only an error kind is exposed; avoid leaking local paths.
                page.error = Some(format!("{}", error.kind()));
                if panel == Panel::Terminal { self.terminal_index = None; }
                if panel == Panel::Chat { self.chat_selection.reset();self.clear_chat_review(); }
                if panel == Panel::Source { page.source_name = Some(self.source.name()); }
                page
            }
        };
        if panel == Panel::Source {
            if let Some(tab) = self.tabs.get_mut(self.source) { tab.start = self.display.start; }
        }
        self.rebuild_diff_view();
        self.rebuild_terminal_view();
        self.rebuild_split();
        self.rebuild_settings();
        self.rebuild_studio();
        self.rebuild_context();
        self.rebuild_visual();
        self.rebuild_agents();
        self.rebuild_library();
        self.rebuild_audit();
        self.rebuild_models();
        self.rebuild_jobs();
        self.rebuild_cluster();
        self.rebuild_performance();
        self.rebuild_security();
        self.rebuild_providers();
        self.rebuild_browser();
    }

    fn load(&self, panel: Panel, start: usize) -> io::Result<Display> {
        let (rows, has_more) = match panel {
            Panel::Overview | Panel::Settings | Panel::Studio | Panel::Context | Panel::Visual | Panel::Agents | Panel::Library | Panel::Audit | Panel::Models | Panel::Jobs | Panel::Cluster | Panel::Performance | Panel::Security | Panel::Providers | Panel::Browser => (Vec::new(), false),
            Panel::Explorer => match self.explorer_plan.as_ref(){
                Some(plan)=>plan.page(&self.root,start,None)?,
                None=>explorer_page(&self.root,&self.expanded,start)?,
            },
            Panel::Chat => self.chat.as_ref().ok_or_else(|| invalid("chat unavailable"))?.page(start)?,
            Panel::Source => return self.source_page(self.source, start, true),
            Panel::Changes => self.diff.as_ref().ok_or_else(|| invalid("diff unavailable"))?.page(start)?,
            Panel::Terminal => self.terminal_index.as_ref().ok_or_else(|| invalid("terminal index unavailable"))?.page(start,None)?,
        };
        Ok(Display { panel, start, rows: std::sync::Arc::new(rows), has_more, error: None, source_name: None, loading: false })
    }

    /// The secondary view borrows the same tab buffer, never a cloned editor.
    /// Its own page is read-only and carries no primary editor row actions.
    fn source_page(&self, source: Source, start: usize, interactive: bool) -> io::Result<Display> {
        let tab = self.tabs.get(source).ok_or_else(|| invalid("missing source tab"))?;
        // A pinned raw page can be swapped into a folded primary. If it is
        // wholly hidden, land at the nearest previous visible physical page.
        let start=if interactive && tab.lines().is_some(){tab.visible_page(start)}else{start};
        let (mut rows, has_more) = match &tab.content {
            Content::Text(buffer) => {
                let text = buffer.text();
                let count = input::editor_line_count(text);
                if start >= count { return Err(invalid("editor page outside buffer")); }
                let rows = text.split('\n').enumerate().skip(start).take(PAGE_SIZE)
                    .map(|(index, line)| plain_row(index, line.strip_suffix('\r').unwrap_or(line).to_owned()))
                    .collect::<io::Result<Vec<_>>>()?;
                let more=if interactive{tab.adjacent_visible_page(start,true).is_some()}else{start+PAGE_SIZE<count};
                (rows,more)
            },
            Content::Unsupported => (Vec::new(), false),
            Content::Paged => return source_disk_page(&self.root, source, start, None),
        };
        if let Content::Text(buffer) = &tab.content {
            let token = tab.token();
            let text = buffer.text();
            let collapsed = if interactive { tab.collapsed.as_slice() } else { &[] };
            rows.retain(|row| !tab.syntax.hiding(collapsed, row.index+1));
            let mut offset = input::line_start(text, start+1).unwrap_or(text.len());
            let mut physical = start+1;
            for row in &mut rows {
                let line = row.index+1;
                while physical < line {
                    offset += text[offset..].find('\n').map_or(text.len()-offset, |i| i+1);
                    physical += 1;
                }
                let raw_end = text[offset..].find('\n').map_or(text.len(), |i| offset+i);
                let end = if raw_end > offset && text.as_bytes()[raw_end-1] == b'\r' { raw_end-1 } else { raw_end };
                let matches = if interactive {
                    tab.search.as_ref().map_or_else(Vec::new, |search| {
                        let first = search.matches.partition_point(|m| m.line < line);
                        search.matches[first..].iter().take_while(|m| m.line == line)
                            .map(|m| offset+m.start..offset+m.end).collect()
                    })
                } else { Vec::new() };
                let mut code = tab.syntax.line(line, offset, &text[offset..end],
                    interactive.then_some(tab.selection), &matches, collapsed);
                if !interactive { code.fold_end = None; }
                if interactive {
                    let marker = if tab.selected_line == Some(line) { "▶ " }
                        else if !matches.is_empty() { "· " } else { "  " };
                    row.text = format!("{marker}{}", row.text);
                    row.action = Some(Action::GoToLine { token, line });
                    if code.fold_end.is_some() {
                        row.fold_action = Some(Action::ToggleFold { token, line, collapsed: code.collapsed });
                    }
                }
                row.code = Some(code);
            }
        }
        Ok(Display { panel: Panel::Source, start, rows: std::sync::Arc::new(rows), has_more, error: None, source_name: Some(source.name()), loading: false })
    }


}

/// Require an explicit directory argument. Do not silently use a real project.
fn parse_model_args(mut args:impl Iterator<Item=std::ffi::OsString>)->io::Result<(PathBuf,Option<PathBuf>,Option<u8>)>{
    let root=PathBuf::from(args.next().ok_or_else(||invalid("usage: <binary> <generated-fixture-directory> [--session-dir <existing-directory> [--session-slot <0..31>]]"))?);
    let dir=match args.next(){
        None=>None,
        Some(flag) if flag=="--session-dir"=>Some(PathBuf::from(args.next().ok_or_else(||invalid("missing session directory"))?)),
        Some(_)=>return Err(invalid("unknown argument")),
    };
    let slot=match args.next(){
        None=>None,
        Some(flag) if flag=="--session-slot"&&dir.is_some()=>{
            let value=args.next().ok_or_else(||invalid("missing session slot"))?;
            let value=value.to_str().filter(|v|!v.is_empty()&&v.len()<=2&&v.bytes().all(|b|b.is_ascii_digit()))
                .and_then(|v|v.parse::<u8>().ok()).filter(|&v|usize::from(v)<session::SLOTS)
                .ok_or_else(||invalid("invalid session slot"))?;
            Some(value)
        }
        Some(_)=>return Err(invalid("unknown argument")),
    };
    if args.next().is_some(){return Err(invalid("unexpected extra argument"));}
    Ok((root,dir,slot))
}
pub fn model_from_args() -> io::Result<Model> {
    let (root,dir,slot)=parse_model_args(std::env::args_os().skip(1))?;
    let mut model=Model::new(root)?;
    if let Some(dir)=dir{
        model.enable_background_reads();
        model.attach_session_slot(&dir,slot)?;
    }
    Ok(model)
}

fn invalid(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

fn regular_dir(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.file_type().is_dir() {
        return Err(invalid("expected fixture directory, not a link"));
    }
    Ok(())
}

fn regular_file(path: &Path, max: u64) -> io::Result<File> {
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.file_type().is_file() || metadata.len() > max {
        return Err(invalid("expected bounded regular fixture file"));
    }
    // Trusted synthetic fixture directory only; this is not a sandbox or
    // handle-based containment against an external concurrent writer.
    File::open(path)
}

fn source_path(root: &Path, source: Source) -> io::Result<PathBuf> {
    match source {
        Source::Large => Ok(root.join("large.rs")),
        Source::File { folder, file } => fixture_file(root, folder, file),
    }
}
fn read_source_fixture(root: &Path, source: Source) -> io::Result<Loaded> {
    let file = regular_file(&source_path(root, source)?, MAX_FILE_BYTES)?;
    if source == Source::Large { return Ok(Loaded::Paged); }
    let mut bytes = Vec::new();
    file.take((MAX_BUFFER_BYTES+1) as u64).read_to_end(&mut bytes)?;
    Ok(editor::classify(bytes))
}
fn source_error(source: Source, start: usize, error: io::Error) -> Display {
    let mut page = Display::empty(Panel::Source, start);
    page.source_name = Some(source.name());
    page.error = Some(error.kind().to_string());
    page
}
fn source_disk_page(root: &Path, source: Source, start: usize, cancel: Option<&AtomicBool>) -> io::Result<Display> {
    chat_index::check_cancel(cancel)?;
    let file = regular_file(&source_path(root, source)?, MAX_FILE_BYTES)?;
    let (rows, has_more) = read_page_cancel(BufReader::new(file.take(MAX_FILE_BYTES+1)),
        start, MAX_SOURCE_LINES, plain_row, cancel)?;
    chat_index::check_cancel(cancel)?;
    Ok(Display { panel: Panel::Source, start, rows: std::sync::Arc::new(rows), has_more,
        error: None, source_name: Some(source.name()), loading: false })
}

fn next_line(reader: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<bool> {
    bytes.clear();
    let count = reader.take((MAX_LINE_BYTES + 1) as u64).read_until(b'\n', bytes)?;
    if count > MAX_LINE_BYTES { return Err(invalid("fixture line too long")); }
    if count == 0 { return Ok(false); }
    if bytes.last() == Some(&b'\n') { let _ = bytes.pop(); }
    if bytes.last() == Some(&b'\r') { let _ = bytes.pop(); }
    Ok(true)
}

/// Skip preceding rows without allocating strings, retain at most one page,
/// and use one lookahead to distinguish end from an exact page boundary.
fn read_page(reader: impl BufRead, start: usize, max_rows: usize,
    decode: fn(usize, String) -> io::Result<Row>) -> io::Result<(Vec<Row>, bool)> {
    read_page_cancel(reader, start, max_rows, decode, None)
}
fn read_page_cancel(mut reader: impl BufRead, start: usize, max_rows: usize,
    decode: fn(usize, String) -> io::Result<Row>, cancel: Option<&AtomicBool>) -> io::Result<(Vec<Row>, bool)> {
    if start >= max_rows { return Err(invalid("page outside fixture bounds")); }
    let mut bytes = Vec::with_capacity(MAX_LINE_BYTES + 1);
    for _ in 0..start {
        chat_index::check_cancel(cancel)?;
        if !next_line(&mut reader, &mut bytes)? { return Err(invalid("missing preceding fixture rows")); }
    }
    let mut rows = Vec::with_capacity(PAGE_SIZE);
    for index in start..start.saturating_add(PAGE_SIZE).min(max_rows) {
        chat_index::check_cancel(cancel)?;
        if !next_line(&mut reader, &mut bytes)? { return Ok((rows, false)); }
        let line = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid fixture UTF-8"))?;
        rows.push(decode(index, line.to_owned())?);
    }
    chat_index::check_cancel(cancel)?;
    let has_more = next_line(&mut reader, &mut bytes)?;
    if has_more && start + rows.len() >= max_rows {
        return Err(invalid("unexpected extra fixture rows"));
    }
    Ok((rows, has_more))
}

fn plain_row(index: usize, text: String) -> io::Result<Row> {
    Ok(Row { index, text: format!("{:05}  {text}", index + 1), action: None, diff: None, diff_pair: None, terminal: None, chat: None, code: None, fold_action: None })
}

fn message_row(index: usize, line: String) -> io::Result<Row> {
    let data: serde_json::Value = serde_json::from_str(&line).map_err(|_| invalid("invalid message JSON"))?;
    if data["id"].as_u64() != u64::try_from(index).ok() {
        return Err(invalid("unexpected message identity"));
    }
    let role = data["role"].as_str().filter(|v| matches!(*v, "user" | "assistant"))
        .ok_or_else(|| invalid("unknown message role"))?;
    let text = data["text"].as_str().ok_or_else(|| invalid("missing message text"))?;
    let chat = ChatMessage::new(if role == "user" { ChatRole::User } else { ChatRole::Assistant }, text)?;
    Ok(Row { index, text: format!("{role} · {}\n{text}", index + 1), action: None, diff: None, diff_pair: None, terminal: None, chat: Some(chat), code: None, fold_action: None })
}

fn terminal_row(index: usize, line: String) -> io::Result<Row> {
    let mut spans = terminal::parse(&line)?;
    spans.insert(0, TerminalSpan::plain(format!("{:05}  ", index + 1)));
    let text = spans.iter().map(|span| span.text.as_str()).collect::<String>();
    Ok(Row { index, text, action: None, diff: None, diff_pair: None, terminal: Some(spans), chat: None, code: None, fold_action: None })
}

/// Construct paths only from bounded numeric fixture IDs, never row labels.
fn fixture_folder(root: &Path, folder: usize) -> io::Result<PathBuf> {
    if folder >= FOLDER_COUNT { return Err(invalid("folder outside fixture bounds")); }
    let tree = root.join("tree");
    regular_dir(&tree)?;
    let dir = tree.join(format!("dir-{folder:03}"));
    regular_dir(&dir)?;
    Ok(dir)
}

fn fixture_file(root: &Path, folder: usize, file: usize) -> io::Result<PathBuf> {
    if file >= FILES_PER_FOLDER { return Err(invalid("file outside fixture bounds")); }
    Ok(fixture_folder(root, folder)?.join(format!("file-{file:03}.rs")))
}

/// Flatten logical folder/file identities without walking unopened folders.
/// Each folder contributes one row plus its children only when expanded.
/// The row index is a stable node ID, not its changing visible position.
fn explorer_page(root: &Path, expanded: &[bool; FOLDER_COUNT], start: usize) -> io::Result<(Vec<Row>, bool)> {
    let count = FOLDER_COUNT + expanded.iter().filter(|&&open| open).count() * FILES_PER_FOLDER;
    if start >= count || count > MAX_TREE_ROWS { return Err(invalid("tree page outside fixture bounds")); }
    let end = (start + PAGE_SIZE).min(count);
    let mut rows = Vec::with_capacity(end - start);
    let mut cursor = 0;
    for (folder, &open) in expanded.iter().enumerate() {
        let span = 1 + if open { FILES_PER_FOLDER } else { 0 };
        let next = cursor + span;
        if next <= start { cursor = next; continue; }
        if cursor >= end { break; }
        // Verify the visible directory, including when only children are in view.
        let path = fixture_folder(root, folder)?;
        for position in start.max(cursor)..end.min(next) {
            let offset = position - cursor;
            let index = folder * (FILES_PER_FOLDER + 1) + offset;
            if offset == 0 {
                rows.push(Row { index,
                    text: format!("{} dir-{folder:03}", if open { "▾" } else { "▸" }),
                    action: Some(Action::ToggleFolder(folder)), diff: None, diff_pair: None, terminal: None, chat: None, code: None, fold_action: None });
            } else {
                let file = offset - 1;
                let name = format!("file-{file:03}.rs");
                let metadata = fs::symlink_metadata(path.join(&name))?;
                if !metadata.file_type().is_file() { return Err(invalid("invalid explorer fixture entry")); }
                rows.push(Row { index, text: format!("    {name} · {} B", metadata.len()),
                    action: Some(Action::OpenFile { folder, file }), diff: None, diff_pair: None, terminal: None, chat: None, code: None, fold_action: None });
            }
        }
        cursor = next;
    }
    Ok((rows, end < count))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn exact_boundary_and_one_lookahead() -> io::Result<()> {
        let input = "line\n".repeat(201);
        let (first, more) = read_page(Cursor::new(&input), 0, 201, plain_row)?;
        assert_eq!(first.len(), PAGE_SIZE);
        assert!(more);
        let (last, more) = read_page(Cursor::new(&input), 200, 201, plain_row)?;
        assert_eq!(last.len(), 1);
        assert_eq!(last[0].index, 200);
        assert!(!more);
        let (exact, more) = read_page(Cursor::new("x\n".repeat(100)), 0, 100, plain_row)?;
        assert_eq!(exact.len(), 100);
        assert!(!more);
        Ok(())
    }

    #[test]
    fn malformed_oversized_and_extra_rows_fail() {
        assert!(read_page(Cursor::new("x".repeat(MAX_LINE_BYTES + 1)), 0, 100, plain_row).is_err());
        assert!(read_page(Cursor::new(vec![255, b'\n']), 0, 100, plain_row).is_err());
        assert!(read_page(Cursor::new("a\nb\n"), 0, 1, plain_row).is_err());
        assert!(message_row(0, r#"{"id":1,"role":"user","text":"wrong"}"#.to_owned()).is_err());
        assert!(terminal_row(0, "\x1b[2J".to_owned()).is_err());
    }

    #[test]
    fn terminal_explicit_range_crosses_pages_and_copy_uses_current_revision()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let plain=(0..205).map(|i|format!("line {i}\r\n")).collect::<String>();
        fs::write(root.join("terminal.ansi"),format!("\x1b[32m{plain}\x1b[0m"))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let row=m.presentation_display().rows[98].action.ok_or_else(||invalid("row"))?;
        assert!(m.dispatch(row));
        let old=m.terminal_copy_token(true).ok_or_else(||invalid("copy"))?;
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(!m.dispatch(range));
        assert!(m.terminal_copy(old).is_none());
        assert!(m.dispatch(Action::Next));
        assert!(m.terminal_range_mode());
        let target=m.presentation_display().rows[2].action.ok_or_else(||invalid("target"))?;
        assert!(m.dispatch(target));
        assert!(!m.dispatch(target));
        let token=m.terminal_copy_token(true).ok_or_else(||invalid("selection"))?;
        let expected=(98..=102).map(|i|format!("line {i}\r\n")).collect::<String>();
        assert_eq!(m.review_copy(ReviewCopy::Terminal(token)).as_deref(),Some(expected.as_str()));
        assert!(m.terminal_status().contains("99–103"));
        let select=m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert!(m.terminal_copy(token).is_none());
        assert_eq!(m.terminal_bounds(),Some((100,199)));
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(m.dispatch(Action::Previous));
        assert!(m.terminal_copy_token(true).is_none());
        Ok(())
    }

    #[test]
    fn terminal_range_background_and_view_reuse_are_guarded()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"line\n".repeat(201))?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token=m.terminal_token().ok_or_else(||invalid("token"))?;
        let rows=Arc::clone(&m.presentation_display().rows);
        assert!(m.terminal_key(token,Key::Insert("x")));
        assert!(Arc::ptr_eq(&rows,&m.presentation_display().rows));
        let select=m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("page"))?;
        assert!(m.dispatch(select));
        let range=m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?;
        assert!(m.dispatch(range));
        assert!(m.dispatch(Action::Next));
        assert!(m.terminal_copy_token(true).is_none());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.terminal_bounds(),Some((0,99)));
        let row=m.presentation_display().rows[1].action.ok_or_else(||invalid("row"))?;
        assert!(m.dispatch(row));
        assert_eq!(m.terminal_bounds(),Some((0,101)));
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(!m.terminal_range_mode());
        assert!(m.terminal_copy_token(true).is_none());
        assert!(!m.dispatch(row));
        Ok(())
    }

    #[test]
    fn review_controls_and_copy_tokens_follow_panel_and_generation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"same\"}\n")?;
        fs::write(root.join("terminal.ansi"),"line\n")?;
        fs::write(root.join("changes.diff"),"--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.chat_controls().is_empty()&&m.terminal_controls().is_empty()&&m.diff_controls().is_empty());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.chat_token().ok_or_else(||invalid("chat"))?;
        assert_eq!(m.chat_copy_at(token,0,"same").as_deref(),Some("same"));
        assert!(m.chat_controls().iter().any(|c|c.label==Text::ChatRendered&&c.selected&&c.action.is_none()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_copy_at(token,0,"same").is_none());
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        assert!(m.chat_controls().is_empty());
        let copy=m.review_copy_controls()[0].token;
        assert_eq!(m.review_copy(copy).as_deref(),Some("line\n"));
        assert!(m.terminal_controls().iter().any(|c|c.label==Text::TerminalSelectPage&&c.action.is_some()));
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.terminal_controls().is_empty());
        assert!(m.review_copy(copy).is_none());
        let copy=m.review_copy_controls()[0].token;
        let raw=m.review_copy(copy).ok_or_else(||invalid("diff copy"))?;
        assert!(m.diff_controls().iter().any(|c|c.label==Text::DiffUnified&&c.selected&&c.action.is_none()));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.review_copy(copy).as_deref(),Some(raw.as_str()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.review_copy(copy).is_none());
        Ok(())
    }

    #[test]
    fn terminal_search_selection_copy_and_recording_switch_are_guarded() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),format!("\x1b[32mINFO\x1b[0m\r\n{}ERROR\r\nERROR", "line\r\n".repeat(99)))?;
        fs::write(root.join("terminal-build.ansi"),"build\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        let page = m.terminal_copy_token(false).ok_or_else(|| invalid("copy"))?;
        assert!(m.terminal_copy(page).is_some_and(|s| s.starts_with("INFO\r\n") && !s.contains('\x1b')));
        m.terminal_find(token,"ERROR").map_err(|_| invalid("find"))?;
        assert_eq!(m.display().start,100);
        assert!(m.terminal_copy(page).is_none());
        assert_eq!(m.terminal_focus_row(),Some(0));
        let step = m.terminal_step(true).ok_or_else(|| invalid("step"))?;
        assert!(m.dispatch(step));
        assert_eq!(m.terminal_focus_row(),Some(1));
        assert!(!m.dispatch(step));
        let first = m.presentation_display().rows[0].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(first));
        let range = m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(|| invalid("range"))?;
        assert!(m.dispatch(range));
        let second = m.presentation_display().rows[1].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(second));
        let copy = m.terminal_copy_token(true).ok_or_else(|| invalid("selection copy"))?;
        assert_eq!(m.terminal_copy(copy).as_deref(),Some("ERROR\r\nERROR"));
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Build)));
        assert_eq!(m.display().start,0);
        assert!(m.terminal_copy(copy).is_none());
        assert!(m.terminal_search_status().is_empty());
        assert!(m.display().rows[0].text.contains("build"));
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Test)));
        assert!(m.display().error.is_some());
        assert!(m.terminal_token().is_none());
        Ok(())
    }
    #[test]
    fn terminal_background_refresh_invalidates_old_tokens_and_rejects_bad_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"hello\n")?;
        fs::write(root.join("terminal-test.ansi"),"test\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Test)));
        assert!(!m.complete_read(request.run()));
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert!(m.display().rows[0].text.contains("test"));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        assert!(m.terminal_key(token,Key::Insert("e\u{301}")));
        assert!(m.terminal_key(token,Key::Backspace));
        assert_eq!(m.terminal_draft(),"");
        assert!(m.terminal_key(token,Key::Insert("test")));
        assert!(m.terminal_key(token,Key::Enter));
        assert_eq!(m.terminal_search_status(),m.text(Text::HistorySearching));
        finish_fixture_read(&mut m)?;
        assert!(m.terminal_search_status().contains("1 / 1"));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.terminal_key(token,Key::Insert("late")));
        fs::write(root.join("terminal-test.ansi"),"\x1b[2J\n")?;
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert!(m.display().error.is_some());
        assert!(m.terminal_copy_token(false).is_none());
        Ok(())
    }
    #[test]
    fn terminal_pages_keep_color_metadata_and_reject_bad_visible_rows() -> io::Result<()> {
        let input = "\x1b[32mINFO\x1b[0m fixture\n".repeat(101);
        let (first, more) = read_page(std::io::Cursor::new(&input), 0, 101, terminal_row)?;
        assert_eq!(first.len(), PAGE_SIZE);
        assert!(more);
        let (last, more) = read_page(std::io::Cursor::new(&input), 100, 101, terminal_row)?;
        assert!(!more);
        assert_eq!(last[0].text, "00101  INFO fixture");
        let spans = last[0].terminal.as_ref().ok_or_else(|| invalid("missing terminal spans"))?;
        assert_eq!(spans[1].color, TerminalColor::Green);
        assert!(last[0].action.is_none());
        assert!(read_page(std::io::Cursor::new("\x1b[2J\n"), 0, 101, terminal_row).is_err());
        Ok(())
    }

    #[test]
    fn message_text_and_known_ansi() -> io::Result<()> {
        let row = message_row(0, r#"{"id":0,"role":"user","text":"código 日本語\nline 2"}"#.to_owned())?;
        assert_eq!(row.text, "user · 1\ncódigo 日本語\nline 2");
        assert_eq!(terminal_row(0, "\x1b[32mINFO\x1b[0m".to_owned())?.text, "00001  INFO");
        Ok(())
    }

    #[test]
    fn background_model_publishes_only_latest_request_and_retains_page_handles() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"), "{\"id\":0,\"role\":\"user\",\"text\":\"ok\"}\n")?;
        fs::write(root.join("terminal.ansi"), "first\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.display().loading);
        assert!(m.display().rows.is_empty());
        assert!(!m.dispatch(Action::Next));
        let stale = m.take_read().ok_or_else(|| invalid("no first request"))?;
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        assert!(m.take_read().is_none());
        assert!(!m.complete_read(stale.run()));
        let latest = m.take_read().ok_or_else(|| invalid("no latest request"))?;
        assert!(m.complete_read(latest.run()));
        assert_eq!(m.display().panel, Panel::Terminal);
        assert!(m.display().rows[0].text.contains("first"));
        let rows = std::sync::Arc::clone(&m.display().rows);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(std::sync::Arc::ptr_eq(&rows, &m.display().rows));
        assert!(m.dispatch(Action::Refresh));
        let pending = m.take_read().ok_or_else(|| invalid("no refresh"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.complete_read(pending.run()));
        assert_eq!(m.display().panel, Panel::Overview);
        Ok(())
    }

    #[test]
    fn closing_last_source_tab_queues_explorer_again() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "let x = 1;\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.read_ready());
        let job = m.take_read().ok_or_else(|| invalid("no explorer request"))?;
        assert!(!m.read_ready());
        assert!(m.complete_read(job.run()));
        // Expanding a fixture folder requires the deterministic fixture children.
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "let x = 1;\n")?;
        }
        assert!(m.dispatch(Action::ToggleFolder(0)));
        let job = m.take_read().ok_or_else(|| invalid("no expanded request"))?;
        assert!(m.complete_read(job.run()));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(m.display().loading);
        let job = m.take_read().ok_or_else(|| invalid("no source request"))?;
        assert!(m.complete_read(job.run()));
        let token = m.source_token().ok_or_else(|| invalid("no source"))?;
        assert!(m.dispatch(Action::CloseTab(token.tab)));
        assert_eq!(m.display().panel, Panel::Explorer);
        assert!(m.display().loading && m.read_ready());
        let job = m.take_read().ok_or_else(|| invalid("no return request"))?;
        assert!(m.complete_read(job.run()));
        assert!(!m.display().loading);
        Ok(())
    }

    fn finish_fixture_read(model: &mut Model) -> io::Result<()> {
        let job = model.take_read().ok_or_else(|| invalid("no pending read"))?;
        assert!(model.complete_read(job.run()));
        Ok(())
    }

    #[test]
    fn background_large_source_open_page_and_stale_delivery() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(m.display().loading && m.display().rows.is_empty());
        assert!(m.tabs().is_empty());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.tabs().len(), 1);
        assert!(m.source_token().is_none());
        assert_eq!(m.display().rows.len(), PAGE_SIZE);
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().rows[0].index, 100);
        assert!(m.dispatch(Action::Next));
        let stale = m.take_read().ok_or_else(|| invalid("no source page"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.complete_read(stale.run()));
        assert_eq!(m.display().panel, Panel::Overview);
        Ok(())
    }

    #[test]
    fn background_source_index_reuses_offsets_and_refresh_invalidates_them() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        finish_fixture_read(&mut m)?;
        let old = std::sync::Arc::clone(&m.source_indexes[0].1);
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert!(std::sync::Arc::ptr_eq(&old, &m.source_indexes[0].1));
        fs::write(root.join("large.rs"), "changed\n".repeat(202))?;
        assert!(m.dispatch(Action::Next));
        finish_fixture_read(&mut m)?;
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(m.dispatch(Action::Refresh));
        assert!(m.source_indexes.is_empty());
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start, 0);
        assert!(m.display().error.is_none());
        assert!(!std::sync::Arc::ptr_eq(&old, &m.source_indexes[0].1));
        assert!(m.display().rows[0].text.ends_with("changed"));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.source_indexes.is_empty());
        Ok(())
    }

    #[test]
    fn background_split_and_primary_share_index_without_retaining_hidden_cache() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("large.rs"), "source\n".repeat(202))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Source)));
        finish_fixture_read(&mut m)?;
        let first = std::sync::Arc::clone(&m.source_indexes[0].1);
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        finish_fixture_read(&mut m)?;
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.source_indexes.len(), 1);
        assert!(std::sync::Arc::ptr_eq(&first, &m.source_indexes[0].1));
        assert_eq!(m.split_display().map(|p| p.start), Some(100));
        assert_eq!(m.display().start, 0);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.source_indexes.is_empty());
        Ok(())
    }

    #[test]
    fn background_refresh_preserves_dirty_text_and_blocks_edit_during_load() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        m.enable_background_reads();
        let token = m.source_token().ok_or_else(|| invalid("no token"))?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("no edit"))?;
        assert!(m.dispatch(edit));
        let dirty = m.source_token().ok_or_else(|| invalid("dirty token"))?;
        assert_ne!(token, dirty);
        fs::remove_file(temp.path().join("tree/dir-000/file-000.rs"))?;
        assert!(m.dispatch(Action::Refresh));
        assert!(m.display().loading);
        assert!(m.source_token().is_none());
        assert_eq!(m.replace_editor_text(dirty.tab, dirty.revision, 0..0, "x"), Err(EditError::Stale));
        assert!(!m.dispatch(Action::Edit { tab: dirty.tab, revision: dirty.revision, command: EditCommand::Undo }));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.source_token(), Some(dirty));
        assert!(m.tabs()[0].dirty);
        assert!(m.editor_status().contains(m.text(Text::External)));
        assert!(m.display().error.is_none());
        Ok(())
    }

    #[test]
    fn background_split_pages_are_independent_and_close_discards_completion() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("large.rs"), "large\n".repeat(202))?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::OpenLargeSource));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.split_display().is_some_and(|p| p.loading));
        assert!(!m.display().loading);
        finish_fixture_read(&mut m)?;
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.split_display().map(|p| p.start), Some(100));
        assert_eq!(m.display().start, 0);
        let text_tab = m.tabs().iter().find(|t| t.name != "large.rs").ok_or_else(|| invalid("text tab"))?.id;
        assert!(m.dispatch(Action::SelectTab(text_tab)));
        assert!(!m.read_ready());
        let page = std::sync::Arc::clone(&m.split_display().ok_or_else(|| invalid("no split"))?.rows);
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("no edit"))?;
        assert!(m.dispatch(edit));
        assert!(std::sync::Arc::ptr_eq(&page, &m.split_display().ok_or_else(|| invalid("no split"))?.rows));
        assert!(split_cmd(&mut m, SplitCommand::Next)?);
        let stale = m.take_read().ok_or_else(|| invalid("no preview request"))?;
        assert!(split_cmd(&mut m, SplitCommand::Close)?);
        assert!(!m.complete_read(stale.run()));
        assert!(m.split_display().is_none());
        assert!(m.source_token().is_some());
        Ok(())
    }

    #[test]
    fn background_split_spawn_failure_does_not_clear_primary() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("large.rs"), "large\n".repeat(202))?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::OpenLargeSource));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let job = m.take_read().ok_or_else(|| invalid("no preview request"))?;
        assert!(m.read_start_failed(job.generation()));
        drop(job);
        assert!(m.display().error.is_none());
        assert!(m.split_display().is_some_and(|p| p.error.is_some() && !p.loading));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        finish_fixture_read(&mut m)?;
        assert!(m.split_display().is_some_and(|p| p.error.is_none() && !p.loading));
        Ok(())
    }

    #[test]
    fn background_read_spawn_failure_can_retry_and_page_directly() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"), "line\n".repeat(101))?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        let failed = m.take_read().ok_or_else(|| invalid("no read"))?;
        assert!(m.read_start_failed(failed.generation()));
        drop(failed);
        assert!(!m.display().loading);
        assert!(m.display().error.is_some());
        assert!(m.dispatch(Action::Refresh));
        let job = m.take_read().ok_or_else(|| invalid("no retry"))?;
        assert!(m.complete_read(job.run()));
        assert!(m.dispatch(Action::Next));
        let job = m.take_read().ok_or_else(|| invalid("no next"))?;
        assert!(m.complete_read(job.run()));
        assert_eq!(m.display().rows[0].index, 100);
        assert!(!m.display().has_more);
        Ok(())
    }

    #[test]
    fn cross_page_folds_skip_hidden_pages_and_reveal_on_navigation()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let text=format!("fn main() {{\n{} }}\nend\n","    x;\n".repeat(350));
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),&text)?;
        assert!(m.dispatch(Action::Refresh));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let fold=m.display.rows[0].fold_action.ok_or_else(||invalid("fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display.rows.len(),1);
        assert!(m.display.can_next());
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.display.start,300);
        assert_eq!(m.display.rows[0].index,351);
        assert!(!m.display.can_next());
        assert!(m.dispatch(Action::Previous));
        assert_eq!(m.display.start,0);
        assert!(!m.display.can_previous());
        m.goto_line(token,201).map_err(|_|invalid("goto"))?;
        assert_eq!(m.display.start,200);
        assert_eq!(m.display.rows[0].index,200);
        assert!(m.tabs().iter().all(|t|!t.dirty));
        assert_eq!(m.source_token(),Some(token));
        assert_eq!(fs::read_to_string(temp.path().join("tree/dir-000/file-000.rs"))?,text);
        Ok(())
    }

    #[test]
    fn batch_fold_skips_selection_and_rejects_stale_actions()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),"{\na\n}\n{\nb\n}\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        m.goto_line(token,2).map_err(|_|invalid("goto"))?;
        let batch=m.fold_batch_action(true).ok_or_else(||invalid("batch"))?;
        assert!(m.dispatch(batch));
        assert!(!m.dispatch(batch));
        assert_eq!(m.display.rows.iter().map(|r|r.index).collect::<Vec<_>>(),vec![0,1,2,3,5,6]);
        let expand=m.fold_batch_action(false).ok_or_else(||invalid("expand"))?;
        m.goto_line(token,5).map_err(|_|invalid("goto"))?;
        assert!(!m.dispatch(expand));
        assert!(m.fold_batch_action(false).is_none());
        assert_eq!(m.display.rows.len(),7);
        let find=m.editor_input_action(true).ok_or_else(||invalid("find input"))?;
        assert!(m.dispatch(find));
        assert_eq!(m.input_mode(),Some(InputMode::Find));
        assert!(!m.dispatch(find));
        assert!(m.keyboard_input(token,Key::Escape));
        assert!(m.editor_controls().iter().any(|c|c.label==Text::GoToLine&&c.action.is_some()));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.editor_controls().is_empty());
        assert!(m.editor_search_controls().is_empty());
        assert!(m.editor_split_controls().is_empty());
        Ok(())
    }

    #[test]
    fn folded_primary_swap_from_raw_hidden_page_lands_on_visible_anchor()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"),format!("{{\n{} }}\n","x\n".repeat(350)))?;
        assert!(m.dispatch(Action::Refresh));
        let fold=m.display.rows[0].fold_action.ok_or_else(||invalid("fold"))?;
        assert!(m.dispatch(fold));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let next=m.split_action(SplitCommand::Next).ok_or_else(||invalid("next split"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.split_display().map(|p|p.start),Some(100));
        assert_eq!(m.split_display().map(|p|p.rows.len()),Some(100));
        let swap=m.split_action(SplitCommand::Swap).ok_or_else(||invalid("swap"))?;
        assert!(m.dispatch(swap));
        assert_eq!(m.display.start,0);
        assert_eq!(m.display.rows.len(),1);
        assert_eq!(m.tabs.get(m.source).map(|t|t.start),Some(0));
        Ok(())
    }

    #[test]
    fn source_decoration_folding_navigation_and_revision_invalidation() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "fn main() {\n    let x = 1;\n    x;\n}\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        let fold = m.display().rows[0].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display().rows.iter().map(|r| r.index).collect::<Vec<_>>(), vec![0,3,4]);
        assert!(!m.dispatch(fold));
        m.goto_line(token, 2).map_err(|_| invalid("goto failed"))?;
        assert_eq!(m.display().rows.len(), 5);
        m.find_text(token, "let").map_err(|_| invalid("find failed"))?;
        let code = m.display().rows[1].code.as_ref().ok_or_else(|| invalid("missing code"))?;
        assert!(code.spans.iter().any(|s| s.selected && s.matched && s.text == "let"));
        assert!(m.keyboard_input(token, Key::Insert("const")));
        assert!(!m.dispatch(fold));
        Ok(())
    }

    #[test]
    fn layout_resize_preserves_visible_page_and_split_identity() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Next));
        let rows = std::sync::Arc::clone(&m.display().rows);
        let token = m.source_token();
        let secondary = m.split_display().map(|p| p.start);
        assert!(m.observe_viewport(500., 700.));
        assert_eq!(m.layout_plan().split_axis, Some(SplitAxis::Stacked));
        assert_eq!(m.split_axis(), Some(SplitAxis::SideBySide));
        assert!(m.dispatch(Action::Layout(LayoutCommand::PrimaryLarger)));
        assert_eq!(m.layout_plan().primary_share, 55);
        assert!(std::sync::Arc::ptr_eq(&rows, &m.display().rows));
        assert_eq!(m.source_token(), token);
        assert_eq!(m.split_display().map(|p| p.start), secondary);
        assert!(m.observe_viewport(1600., 900.));
        assert_eq!(m.layout_plan().split_axis, Some(SplitAxis::SideBySide));
        assert!(!m.observe_viewport(1600., 900.));
        Ok(())
    }

    #[test]
    fn forked_window_inherits_only_preferences_and_owns_independent_state() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::ToggleContext)));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Insert("private draft")));
        let child = m.fork_window()?;
        assert_eq!(child.display().panel, Panel::Overview);
        assert!(child.tabs().is_empty());
        assert!(!child.session_enabled());
        assert_eq!(child.preferences(), m.preferences());
        assert_eq!(child.layout_prefs(), m.layout_prefs());
        assert_eq!(m.window_count(), 2);
        let child2 = child.fork_window()?;
        let child3 = m.fork_window()?;
        assert!(!m.can_new_window());
        assert!(m.fork_window().is_err());
        drop(child2);
        assert!(child.can_new_window());
        drop(child3);
        drop(child);
        assert_eq!(m.window_count(), 1);
        assert!(m.tabs()[0].dirty);
        Ok(())
    }

    #[test]
    fn explicit_session_restores_clean_tabs_preferences_and_split() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::NavWider)));
        assert!(m.dispatch(Action::Layout(LayoutCommand::ToggleContext)));
        assert!(m.observe_viewport(1300., 780.));
        assert!(m.dispatch(Action::Next));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        let original = m.session_snapshot();
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionSaved);
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.attach_session(dir.path())?;
        assert_eq!(restored.session_snapshot(), original);
        assert_eq!(restored.layout_prefs(), m.layout_prefs());
        assert_eq!(restored.window_size(), Some(WindowSize { width: 1300, height: 780 }));
        assert_eq!(restored.session_status, Text::SessionRestored);
        assert_eq!(restored.tabs().len(), 2);
        assert_eq!(restored.split_axis(), Some(SplitAxis::Stacked));
        assert_eq!(restored.split_display().map(|p| p.start), Some(PAGE_SIZE));
        assert!(restored.tabs().iter().all(|t| !t.dirty));
        Ok(())
    }

    #[test]
    fn session_does_not_save_dirty_or_loading_state() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Insert("unsaved secret")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionDirty);
        assert!(fs::read_dir(dir.path())?.next().is_none());
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.keyboard_input(token, Key::Undo));
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.display.loading);
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionBusy);
        assert!(fs::read_dir(dir.path())?.next().is_none());
        assert!(fs::read_to_string(temp.path().join("tree/dir-000/file-000.rs"))?.starts_with("fixture 0"));
        Ok(())
    }

    #[test]
    fn session_missing_tab_and_shrunken_source_restore_safely() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::Next));
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status, Text::SessionSaved);
        fs::remove_file(temp.path().join("tree/dir-000/file-001.rs"))?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "short")?;
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.attach_session(dir.path())?;
        assert_eq!(restored.session_status, Text::SessionPartial);
        assert_eq!(restored.tabs().len(), 1);
        assert_eq!(restored.display().start, 0);
        assert_eq!(restored.split_display().map(|p| p.start), Some(0));
        assert!(restored.display().rows[0].text.contains("short"));
        Ok(())
    }

    #[test]
    fn session_background_startup_queues_non_source_panel() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let dir = tempfile::tempdir()?;
        m.session = Some(SessionStore::new(dir.path(), &m.root)?);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::SaveSession));
        let mut restored = Model::new(temp.path().to_path_buf())?;
        restored.enable_background_reads();
        restored.attach_session(dir.path())?;
        assert_eq!(restored.display().panel, Panel::Explorer);
        assert!(restored.display().loading);
        let request = restored.take_read().ok_or_else(|| invalid("missing startup request"))?;
        assert!(restored.complete_read(request.run()));
        assert!(!restored.display().loading);
        Ok(())
    }

    #[test]
    fn empty_buffer_and_final_newline_have_real_editable_rows() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.display().rows.len(), 1);
        assert!(m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Enter));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.display().rows.len(), 2);
        assert!(m.display().rows[1].code.as_ref().is_some_and(|c| c.active));
        assert!(m.keyboard_input(token, Key::Insert("日")));
        assert!(m.display().rows[1].text.contains("日"));
        assert_eq!(fs::read_to_string(path)?, "");
        Ok(())
    }
    #[test]
    fn trailing_empty_line_at_page_boundary_is_reachable() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "x\n".repeat(PAGE_SIZE))?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.display().rows.len(), 1);
        assert_eq!(m.display().rows[0].index, PAGE_SIZE);
        assert!(!m.display().has_more);
        assert!(m.pointer_select(token, PAGE_SIZE+1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Backspace));
        assert_eq!(m.display().start, 0);
        assert!(!m.display().has_more);
        Ok(())
    }
    #[test]
    fn native_utf16_direct_commit_replaces_exact_range_and_preserves_caret() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "a😀é\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, Some(1..2), "x"), Err(EditError::InvalidRange));
        assert_eq!(m.native_replace(token, Some(1..3), "日"), Ok(true));
        let next = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, None, "stale"), Err(EditError::Stale));
        let p = m.native_text(next).ok_or_else(|| invalid("projection"))?;
        assert_eq!(p.text, "a日é\n");
        assert_eq!(p.selected, 2..2);
        assert!(m.keyboard_input(next, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(fs::read_to_string(path)?, "a😀é\n");
        Ok(())
    }
    #[test]
    fn native_mark_projects_text_then_commits_as_single_edit() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "abc\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert_eq!(m.native_mark(token, None, "😀", Some(0..1)), Err(EditError::InvalidRange));
        assert_eq!(m.native_mark(token, None, "😀", Some(2..2)), Ok(()));
        let p = m.native_text(token).ok_or_else(|| invalid("projection"))?;
        assert_eq!(p.text, "a😀bc\n");
        assert_eq!(p.marked, Some(1..3));
        assert_eq!(p.selected, 3..3);
        assert_eq!(m.native_mark(token, Some(1..2), "日", None), Err(EditError::InvalidRange));
        assert_eq!(m.native_mark(token, Some(1..3), "日本", None), Ok(()));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(m.native_replace(token, Some(1..3), "日本"), Ok(true));
        let next = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_text(next).map(|p| p.text), Some("a日本bc\n".into()));
        assert!(m.keyboard_input(next, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn native_input_rejects_readonly_drafts_and_partial_graphemes() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "e\u{301}\r\n")?;
        fs::write(temp.path().join("large.rs"), "large\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_eq!(m.native_replace(token, Some(0..1), "x"), Err(EditError::InvalidRange));
        assert_eq!(m.native_replace(token, Some(3..3), "x"), Err(EditError::InvalidRange));
        assert!(m.keyboard_input(token, Key::Find));
        assert!(m.native_text(token).is_none());
        assert_eq!(m.native_mark(token, None, "日", None), Err(EditError::Stale));
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(m.native_text(token).is_none());
        assert_eq!(m.native_replace(token, None, "x"), Err(EditError::Stale));
        Ok(())
    }
    #[test]
    fn composition_preview_commit_and_undo_are_transactional() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let path = temp.path().join("tree/dir-000/file-000.rs");
        fs::write(&path, "abc\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert_eq!(m.composition_update(token, "に", Some((0,3))), Ok(()));
        assert_eq!(m.composition_update(token, "日本", Some((3,6))), Ok(()));
        assert!(m.input_status().contains("IME: 日本"));
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(m.composition_update(token, "", None), Ok(()));
        assert_eq!(m.composition_commit(token, "日本"), Ok(true));
        let revised = m.source_token().ok_or_else(|| invalid("token"))?;
        assert_ne!(token, revised);
        assert!(m.display().rows[0].text.contains("a日本bc"));
        assert!(m.composition().is_none());
        assert!(m.keyboard_input(revised, Key::Undo));
        assert!(!m.tabs()[0].dirty);
        assert_eq!(fs::read_to_string(path)?, "abc\n");
        Ok(())
    }
    #[test]
    fn composition_cancels_on_navigation_and_rejects_late_commits() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.composition_update(token, "日", None).is_ok());
        assert!(m.dispatch(Action::Next));
        assert_eq!(m.composition_commit(token, "日"), Err(EditError::Stale));
        assert!(m.composition_update(token, "語", None).is_ok());
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.composition().is_none());
        assert_eq!(m.composition_commit(token, "語"), Err(EditError::Stale));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn pointer_drag_crosses_rows_and_reverses_without_text_mutation() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "one\r\ntwo\r\nthree\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.pointer_begin(token, 2, 1, PointerSelection::Caret));
        assert!(m.pointer_active());
        assert!(m.pointer_move(token, 3, 2));
        assert_eq!(m.selected_text(token).as_deref(), Some("wo\r\nth"));
        assert!(!m.pointer_move(token, 3, 2));
        assert!(m.pointer_move(token, 1, 1));
        assert_eq!(m.selected_text(token).as_deref(), Some("ne\r\nt"));
        assert!(m.pointer_end());
        assert!(!m.pointer_move(token, 3, 0));
        assert!(!m.tabs()[0].dirty);
        Ok(())
    }
    #[test]
    fn pointer_drag_cancels_on_navigation_key_or_revision_change() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.pointer_begin(token, 1, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::Next));
        assert!(!m.pointer_active());
        assert!(!m.pointer_move(token, 101, 2));
        assert!(m.pointer_begin(token, 101, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Move(Motion::Right, false)));
        assert!(!m.pointer_active());
        assert!(m.pointer_begin(token, 101, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.pointer_active());
        assert!(!m.pointer_move(token, 101, 2));
        Ok(())
    }
    #[test]
    fn drag_reveals_intermediate_fold_and_can_select_across_it() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "before\nfn x() {\n  a;\n}\nafter\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        let fold = m.display().rows[1].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert_eq!(m.display().rows.len(), 5);
        assert!(m.pointer_begin(token, 1, 0, PointerSelection::Caret));
        assert!(!m.pointer_move(token, 3, 1));
        assert!(m.pointer_move(token, 5, 5));
        assert_eq!(m.selected_text(token).as_deref(), Some("before\nfn x() {\n  a;\n}\nafter"));
        assert_eq!(m.display().rows.len(), 6);
        Ok(())
    }
    #[test]
    fn native_word_delete_is_one_undoable_edit_and_page_selection_is_read_only() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("tree/dir-000/file-000.rs"), "é_名  next\n".repeat(202))?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.keyboard_input(token, Key::DeleteWordForward));
        let revised = m.source_token().ok_or_else(|| invalid("missing revision"))?;
        assert_ne!(token, revised);
        assert!(m.input_status().contains("│next"));
        assert!(m.keyboard_input(revised, Key::Undo));
        let token = m.source_token().ok_or_else(|| invalid("missing undo revision"))?;
        assert!(m.keyboard_input(token, Key::Move(Motion::PageDown, true)));
        assert_eq!(m.display().start, PAGE_SIZE);
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert!(m.selected_text(token).is_some());
        Ok(())
    }
    #[test]
    fn pointer_selection_visible_utf8_and_revision_guards() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "é alpha\r\n日本語 beta\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(!m.pointer_select(token, 1, 1, PointerSelection::Caret));
        assert!(m.pointer_select(token, 1, 3, PointerSelection::Word));
        assert_eq!(m.selected_text(token).as_deref(), Some("alpha"));
        assert!(m.pointer_select(token, 2, 3, PointerSelection::Extend));
        assert_eq!(m.selected_text(token).as_deref(), Some("alpha\r\n日"));
        assert_eq!(m.source_token(), Some(token));
        assert!(!m.tabs()[0].dirty);
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        Ok(())
    }

    #[test]
    fn pointer_selection_rejects_drafts_hidden_lines_and_read_only_views() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        let root = temp.path();
        fs::write(root.join("tree/dir-000/file-000.rs"), "fn main() {\n    x;\n}\n")?;
        fs::write(root.join("large.rs"), "read only\n")?;
        assert!(m.dispatch(Action::Refresh));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(m.keyboard_input(token, Key::Find));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.keyboard_input(token, Key::Escape));
        let fold = m.display().rows[0].fold_action.ok_or_else(|| invalid("missing fold"))?;
        assert!(m.dispatch(fold));
        assert!(!m.pointer_select(token, 2, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.pointer_select(token, 1, 0, PointerSelection::Caret));
        Ok(())
    }

    #[test]
    fn native_keyboard_edits_search_line_and_rejects_stale_tokens() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "é alpha\n日本語 beta\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing source token"))?;
        assert!(m.keyboard_input(token, Key::Move(Motion::Right, true)));
        assert_eq!(m.selected_text(token).as_deref(), Some("é"));
        assert!(m.keyboard_input(token, Key::Insert("x")));
        assert!(!m.keyboard_input(token, Key::Insert("stale")));
        let token = m.source_token().ok_or_else(|| invalid("missing revised token"))?;
        assert!(m.keyboard_input(token, Key::Find));
        assert!(m.keyboard_input(token, Key::Insert("日本語")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert_eq!(m.selected_text(token).as_deref(), Some("日本語"));
        assert!(m.keyboard_input(token, Key::Line));
        assert!(m.keyboard_input(token, Key::Insert("1")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert!(m.input_status().contains("│x alpha"));
        assert!(m.keyboard_input(token, Key::Undo));
        assert!(m.input_status().contains("│é alpha"));
        assert_eq!(fs::read_to_string(root.join("tree/dir-000/file-000.rs"))?, "é alpha\n日本語 beta\n");
        Ok(())
    }

    #[test]
    fn native_keyboard_invalid_draft_and_read_only_are_safe() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-000.rs"), "one\n")?;
        fs::write(root.join("large.rs"), "read only\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::ToggleFolder(0)));
        assert!(m.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        let token = m.source_token().ok_or_else(|| invalid("missing token"))?;
        assert!(m.keyboard_input(token, Key::Line));
        assert!(m.keyboard_input(token, Key::Insert("99")));
        assert!(m.keyboard_input(token, Key::Enter));
        assert_eq!(m.input_mode(), Some(InputMode::Line));
        assert!(m.input_status().contains("99"));
        assert!(m.keyboard_input(token, Key::Escape));
        assert!(m.dispatch(Action::OpenLargeSource));
        assert!(m.source_token().is_none());
        assert!(!m.keyboard_input(token, Key::Insert("wrong")));
        Ok(())
    }

    #[test]
    fn audit_revision_guards_and_copy_scope_are_window_local()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Audit)));assert!(!m.read_ready());
        let old=m.audit_copy_token().ok_or_else(||invalid("copy"))?;
        let next=m.audit_action(AuditCommand::Next).ok_or_else(||invalid("page"))?;
        assert!(m.dispatch(next));assert!(!m.dispatch(next));assert!(m.audit_export(old).is_none());
        let inspect=m.audit_action(AuditCommand::Inspect(7)).ok_or_else(||invalid("detail"))?;
        assert!(m.dispatch(inspect));
        let copy=m.audit_copy_token().ok_or_else(||invalid("copy"))?;
        let out=m.audit_export(copy).ok_or_else(||invalid("export"))?;
        assert!(out.contains("event-07"));assert!(!out.contains("event-08"));
        let child=m.fork_window()?;assert!(child.audit.detail.is_none());
        assert_eq!(m.session_snapshot().panel,Panel::Overview);
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.audit_export(copy).is_none());
        assert!(m.dispatch(Action::Select(Panel::Audit)));assert!(!m.dispatch(inspect));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn audit_locale_and_query_rebuild_projection_without_io()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Audit)));
        let tok=m.audit_token().ok_or_else(||invalid("query"))?;
        assert!(m.audit_key(tok,Key::Insert("sample-checks")));
        assert!(!m.audit_key(tok,Key::Backspace));
        let action=m.audit_action(AuditCommand::Inspect(8)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(action));
        assert!(m.display.rows.iter().any(|r|r.text.contains("event-08")));
        assert!(!m.display.rows.iter().any(|r|r.text.contains("event-01")));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn browser_panel_review_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Browser)));assert!(!m.read_ready());
        for command in [BrowserCommand::OpenWeb,BrowserCommand::Navigate(PageExample::WebArticle),BrowserCommand::View(BrowserView::Inspect),BrowserCommand::Review] {
            let action=m.browser_action(command).ok_or_else(||invalid("browser control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.browser.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.browser.reviewed());assert_eq!(child.browser.tab_count(),0);
        assert!(m.dispatch(Action::Refresh));assert!(!m.browser.reviewed());assert_eq!(m.browser.tab_count(),1);
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn browser_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Browser)));
        let old=m.browser_action(BrowserCommand::OpenWeb).ok_or_else(||invalid("browser open"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.browser_action(BrowserCommand::OpenWeb).is_none());
        Ok(())
    }
    #[test]
    fn provider_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Providers)));assert!(!m.read_ready());
        for command in [ProviderCommand::View(ProvidersView::Session),ProviderCommand::Provider(ProviderExample::Codex),ProviderCommand::Account(AccountExample::Personal),ProviderCommand::Model(ProviderModelExample::new(ProviderExample::Codex,false)),ProviderCommand::Preview,ProviderCommand::Review] {
            let action=m.provider_action(command).ok_or_else(||invalid("provider control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.providers.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.providers.reviewed());assert!(!child.providers.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.providers.reviewed());assert!(m.providers.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn provider_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Providers)));
        let old=m.provider_action(ProviderCommand::Provider(ProviderExample::Claude)).ok_or_else(||invalid("provider select"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.provider_action(ProviderCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn security_panel_review_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Security)));assert!(!m.read_ready());
        for command in [SecurityCommand::View(SecurityView::Recovery),SecurityCommand::Example(RecoveryExample::Restore),SecurityCommand::Check(ReviewCheck::Scope),SecurityCommand::Check(ReviewCheck::Evidence),SecurityCommand::Check(ReviewCheck::Impact),SecurityCommand::Review] {
            let action=m.security_action(command).ok_or_else(||invalid("security control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.security.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.security.reviewed());assert!(!child.security.has_example());
        assert!(m.dispatch(Action::Refresh));assert!(!m.security.reviewed());assert!(m.security.has_example());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn security_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Security)));
        let old=m.security_action(SecurityCommand::Permission(PermissionKind::Read)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sin autoridad")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.security_action(SecurityCommand::Review).is_none());
        Ok(())
    }
    #[test]
    fn performance_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Performance)));assert!(!m.read_ready());
        for command in [PerformanceCommand::View(PerformanceView::Memory),PerformanceCommand::Scenario(MemoryScenario::Distributed),PerformanceCommand::Context(MemoryContext::Long),PerformanceCommand::Preview,PerformanceCommand::Review] {
            let action=m.performance_action(command).ok_or_else(||invalid("performance control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.performance.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.performance.reviewed());assert!(!child.performance.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.performance.reviewed());assert!(m.performance.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn performance_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Performance)));
        let old=m.performance_action(PerformanceCommand::Inspect(SampleId::LocalCold)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.performance_action(PerformanceCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn cluster_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Cluster)));assert!(!m.read_ready());
        for command in [ClusterCommand::View(ClusterView::Plan),ClusterCommand::Mode(PlacementMode::Layers),ClusterCommand::Target(NodeExample::Intel),ClusterCommand::Profile(PlacementProfile::Manual),ClusterCommand::Weight(RemoteWeight::Half),ClusterCommand::Preview,ClusterCommand::Review] {
            let action=m.cluster_action(command).ok_or_else(||invalid("cluster control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.cluster.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.cluster.reviewed());assert!(!child.cluster.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.cluster.reviewed());assert!(m.cluster.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn cluster_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Cluster)));
        let old=m.cluster_action(ClusterCommand::InspectNode(NodeExample::Primary)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.cluster_action(ClusterCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn jobs_panel_preview_is_local_and_revision_guarded() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Jobs)));assert!(!m.read_ready());
        for command in [JobCommand::View(JobsView::Schedule),JobCommand::Template(JobTemplate::Maintenance),JobCommand::Recurrence(Recurrence::Weekly),JobCommand::Preview,JobCommand::Review] {
            let action=m.job_action(command).ok_or_else(||invalid("job control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.jobs.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.jobs.reviewed());assert!(!child.jobs.has_draft());
        assert!(m.dispatch(Action::Refresh));assert!(!m.jobs.reviewed());assert!(m.jobs.has_draft());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn jobs_panel_localization_and_navigation_invalidate_controls() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Jobs)));
        let old=m.job_action(JobCommand::Inspect(JobExample::Queued)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticos")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.job_action(JobCommand::Preview).is_none());
        Ok(())
    }
    #[test]
    fn model_panel_offline_request_is_revision_bound_and_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Models)));assert!(!m.read_ready());
        for command in [ModelCommand::Inspect(ModelExample::Compact),ModelCommand::UseInPlan,ModelCommand::Backend(RequestedBackend::Cuda),ModelCommand::Review] {
            let action=m.model_action(command).ok_or_else(||invalid("model control"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.models.reviewed());assert_eq!(m.session_snapshot().panel,Panel::Overview);
        let child=m.fork_window()?;assert!(!child.models.reviewed());assert!(!child.models.has_request());
        assert!(m.dispatch(Action::Refresh));assert!(!m.models.reviewed());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn model_panel_localization_invalidates_old_actions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Models)));
        let old=m.model_action(ModelCommand::Inspect(ModelExample::Compact)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));assert!(!m.dispatch(old));
        assert!(m.display.rows.iter().any(|row|row.text.contains("sintéticas")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.model_action(ModelCommand::Review).is_none());
        Ok(())
    }
    #[test]
    fn active_toolbar_projects_exactly_one_existing_panel() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(!m.has_active_panel_controls());assert!(m.active_panel_controls().is_empty());
        let panels=[Panel::Studio,Panel::Context,Panel::Visual,Panel::Agents,Panel::Library,Panel::Audit,Panel::Models,Panel::Jobs,Panel::Cluster,Panel::Performance,Panel::Security,Panel::Providers,Panel::Browser];
        for panel in panels{
            assert!(m.dispatch(Action::Select(panel)));assert!(m.has_active_panel_controls());
            let source=Model::panel_control_source(panel).ok_or_else(||invalid("panel control source"))?;
            let actual=m.active_panel_controls();
            assert_eq!(actual,source(&m).into_iter().map(ControlSpec::from).collect::<Vec<_>>());
            assert!(!actual.is_empty());assert!(!m.read_ready());
            let mut ids=std::collections::HashSet::new();
            for spec in actual{assert!(ids.insert(spec.id));assert_eq!(spec.state().enabled,spec.action.is_some());}
        }
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.active_panel_controls().is_empty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn active_toolbar_preserves_revision_and_disabled_semantics() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Browser)));
        let controls=m.active_panel_controls();
        let pages=controls.iter().find(|c|c.id=="browser-pages").ok_or_else(||invalid("pages"))?;
        assert!(pages.selected);assert!(pages.action.is_none());
        let open=controls.iter().find(|c|c.id=="browser-open-web").and_then(|c|c.action).ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(Action::Refresh));assert!(!m.dispatch(open));
        let fresh=m.active_panel_controls().iter().find(|c|c.id=="browser-open-web").and_then(|c|c.action).ok_or_else(||invalid("fresh open"))?;
        assert!(m.dispatch(fresh));assert!(!m.dispatch(fresh));
        assert!(m.dispatch(Action::Select(Panel::Security)));assert!(!m.dispatch(fresh));
        assert!(m.active_panel_controls().iter().all(|c|!c.id.starts_with("browser-")));
        Ok(())
    }
    #[test]
    fn quick_navigation_resets_search_and_opens_only_unique_result() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Browser)));assert_eq!(m.navigation_group(),NavGroup::Code);
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_navigation_active());assert!(!m.read_ready());
        assert_eq!(m.navigation_group(),NavGroup::Home);
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.library_key(token,Key::Insert("codex cuenta")));
        assert!(m.library_enter_action(token).is_none());
        let next=m.library_token().ok_or_else(||invalid("navigation token"))?;
        let action=m.library_enter_action(next).ok_or_else(||invalid("unique navigation"))?;
        assert!(m.dispatch(action));assert!(!m.dispatch(action));assert_eq!(m.display.panel,Panel::Providers);
        assert_eq!(m.navigation_group(),NavGroup::Runtime);
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_query().is_empty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn quick_navigation_explicit_cursor_resolves_ambiguous_results_without_guessing()->io::Result<()>{
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_key(token,Key::Insert("runtime")));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.library_key(token,Key::Move(Motion::Down,false)));
        assert!(m.library_enter_action(token).is_none());
        let row=m.primary_focus_row().ok_or_else(||invalid("focus"))?;
        assert!(m.display.rows[row].text.starts_with("▸ "));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let action=m.library_enter_action(token).ok_or_else(||invalid("selected"))?;
        assert_eq!(m.display.rows[row].action,Some(action));
        assert!(m.dispatch(action));
        assert_eq!(m.navigation_group(),NavGroup::Runtime);
        assert!(m.library_return_action().is_none());
        Ok(())
    }
    #[test]
    fn quick_navigation_return_preserves_dirty_tab_and_is_revision_bound()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        let source=m.source_token().ok_or_else(||invalid("source"))?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let old=m.library_return_action().ok_or_else(||invalid("return"))?;
        assert!(m.library_key(token,Key::Insert("no match")));
        assert!(!m.dispatch(old));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_escape_action(token).is_none());
        assert!(m.library_key(token,Key::Escape));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_key(token,Key::Move(Motion::Down,false)));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        assert!(m.library_escape_action(token).is_none());
        assert!(m.library_key(token,Key::Escape));
        let token=m.library_token().ok_or_else(||invalid("token"))?;
        let back=m.library_escape_action(token).ok_or_else(||invalid("return"))?;
        assert!(m.dispatch(back));
        assert!(!m.dispatch(back));
        assert_eq!(m.source_token(),Some(source));
        assert!(m.tabs().iter().any(|t|t.dirty));
        assert!(m.dispatch(Action::OpenNavigation));
        let change=m.library_action(LibraryCommand::View(LibraryView::Projects)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(change));
        assert!(m.library_return_action().is_none());
        Ok(())
    }
    #[test]
    fn quick_navigation_does_not_open_ambiguous_search() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::OpenNavigation));
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_key(token,Key::Insert("runtime")));
        let token=m.library_token().ok_or_else(||invalid("navigation token"))?;
        assert!(m.library_enter_action(token).is_none());
        assert!(m.dispatch(Action::OpenNavigation));assert!(m.library_query().is_empty());
        assert!(m.library_enter_action(token).is_none());
        assert!(m.navigation_panels().iter().any(|(p,selected)|*p==Panel::Library&&*selected));
        Ok(())
    }
    #[test]
    fn library_navigation_opens_only_existing_fixture_and_keeps_draft() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original="{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n";
        fs::write(root.join("messages.jsonl"),original)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft")));
        assert!(m.dispatch(Action::Select(Panel::Library)));
        for command in [LibraryCommand::View(LibraryView::History),LibraryCommand::Inspect(LibraryDetail::Conversation(Conversation::Review))] {
            let action=m.library_action(command).ok_or_else(||invalid("library"))?;assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.library_action(LibraryCommand::Open(Panel::Chat)).is_none());
        let back=m.library_action(LibraryCommand::Back).ok_or_else(||invalid("back"))?;assert!(m.dispatch(back));
        let inspect=m.library_action(LibraryCommand::Inspect(LibraryDetail::Conversation(Conversation::Fixture))).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let open=m.library_action(LibraryCommand::Open(Panel::Chat)).ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(open));assert!(!m.dispatch(open));
        assert_eq!(m.display.panel,Panel::Chat);assert!(m.compose_excerpt().contains("draft"));
        assert_eq!(fs::read_to_string(root.join("messages.jsonl"))?,original);
        Ok(())
    }
    #[test]
    fn library_query_favorites_and_actions_are_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Library)));assert!(!m.read_ready());
        let token=m.library_token().ok_or_else(||invalid("query"))?;
        assert!(m.library_key(token,Key::Insert("design")));assert!(!m.library_key(token,Key::Insert("stale")));
        let inspect=m.library_action(LibraryCommand::Inspect(LibraryDetail::Project(Project::Design))).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));let favorite=m.library_action(LibraryCommand::Favorite).ok_or_else(||invalid("favorite"))?;
        assert!(m.dispatch(favorite));assert!(!m.dispatch(favorite));
        let child=m.fork_window()?;assert!(!child.library.favorite(LibraryDetail::Project(Project::Design)));assert!(child.library.query().is_empty());
        assert_eq!(m.session_snapshot().panel,Panel::Overview);
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.dispatch(Action::Select(Panel::Library)));
        assert!(!m.dispatch(inspect));assert!(m.library.favorite(LibraryDetail::Project(Project::Design)));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn agent_view_rejects_stale_actions_and_never_grants_permissions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Agents)));assert!(!m.read_ready());
        let open=m.agent_action(AgentCommand::View(AgentView::Approvals)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(open));assert!(!m.dispatch(open));
        for i in 0..3 {
            let action=m.agent_action(AgentCommand::ToggleReview(i)).ok_or_else(||invalid("review"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        let stale=m.agent_action(AgentCommand::ConfirmReview).ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));assert!(m.dispatch(Action::Select(Panel::Agents)));
        assert!(!m.dispatch(stale));assert!(m.agent_action(AgentCommand::ConfirmReview).is_none());
        for i in 0..3 {let action=m.agent_action(AgentCommand::ToggleReview(i)).ok_or_else(||invalid("review"))?;assert!(m.dispatch(action));}
        let confirm=m.agent_action(AgentCommand::ConfirmReview).ok_or_else(||invalid("confirm"))?;
        assert!(m.dispatch(confirm));assert!(!m.dispatch(confirm));assert!(m.agents.reviewed());
        assert_eq!(TaskId::Implement.state(),TaskState::WaitingApproval);
        let child=m.fork_window()?;assert!(!child.agents.reviewed());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn agent_resource_projection_has_no_actions_or_measured_values() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Agents)));
        let filter=m.agent_action(AgentCommand::Filter(AgentFilter::Attention)).ok_or_else(||invalid("filter"))?;
        assert!(m.dispatch(filter));assert!(m.agent_action(AgentCommand::Inspect(TaskId::Explore)).is_none());
        let action=m.agent_action(AgentCommand::View(AgentView::Resources)).ok_or_else(||invalid("view"))?;
        assert!(m.dispatch(action));assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        assert!(m.display.rows.iter().any(|r|r.text.contains("VRAM") && r.text.contains("Unknown")));
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.display.rows.iter().any(|r|r.text.contains("VRAM") && r.text.contains("Desconocido")));
        Ok(())
    }
    #[test]
    fn visual_controls_are_revision_bound_and_answers_are_window_local() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Visual)));assert!(!m.read_ready());
        let select=m.visual_action(VisualCommand::Sample(VisualSample::Question)).ok_or_else(||invalid("sample"))?;
        assert!(m.dispatch(select));assert!(!m.dispatch(select));
        assert!(m.visual_action(VisualCommand::Submit).is_none());
        let pick=m.visual_action(VisualCommand::Single(0)).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(pick));
        let submit=m.visual_action(VisualCommand::Submit).ok_or_else(||invalid("submit"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.dispatch(Action::Select(Panel::Visual)));assert!(!m.dispatch(submit));
        let submit=m.visual_action(VisualCommand::Submit).ok_or_else(||invalid("submit"))?;
        assert!(m.dispatch(submit));assert!(!m.dispatch(submit));
        assert_eq!(m.visual.question,QuestionState::Answered);
        assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        let child=m.fork_window()?;assert_eq!(child.visual.question,QuestionState::Pending);
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn visual_native_and_text_views_preserve_chart_values() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Visual)));
        for command in [VisualCommand::Sample(VisualSample::Data),VisualCommand::Sort(VisualSort::Descending)] {
            let action=m.visual_action(command).ok_or_else(||invalid("data"))?;assert!(m.dispatch(action));
        }
        assert!(m.visual_lines().iter().any(|r|r.mark==VisualMark::Bar(100)));
        let fallback=m.visual_action(VisualCommand::Fallback).ok_or_else(||invalid("fallback"))?;
        assert!(m.dispatch(fallback));assert!(m.visual_lines().iter().all(|r|r.mark==VisualMark::Plain));
        assert!(m.display.rows.iter().any(|r|r.text.contains("25 items")));
        assert!(m.visual_action(VisualCommand::Table).is_none());
        Ok(())
    }
    #[test]
    fn context_preview_and_rollback_preserve_chat_history_and_pins() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original="{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n";
        fs::write(root.join("messages.jsonl"),original)?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(||invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("hola")));
        let action=m.open_context_action().ok_or_else(||invalid("shortcut"))?;
        assert!(m.dispatch(action));assert!(!m.dispatch(action));
        for command in [ContextCommand::ToggleReference(ContextRef::Source),ContextCommand::ToggleReference(ContextRef::Changes),
            ContextCommand::TogglePin(ContextRef::Source),ContextCommand::Preview,ContextCommand::Apply] {
            let action=m.context_action(command).ok_or_else(||invalid("context"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert!(m.compose_has_context(ContextRef::Source));assert!(!m.compose_has_context(ContextRef::Changes));
        let undo=m.context_action(ContextCommand::Undo).ok_or_else(||invalid("undo"))?;
        assert!(m.dispatch(undo));assert!(m.compose_has_context(ContextRef::Changes));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.compose_action(ComposeCommand::ToggleContext(ContextRef::Source)).is_none());
        assert_eq!(m.display.rows.len(),1);
        assert_eq!(fs::read_to_string(root.join("messages.jsonl"))?,original);
        assert!(m.compose_excerpt().contains("hola"));
        Ok(())
    }
    #[test]
    fn context_policy_is_unverified_and_reset_on_route_change_or_clear() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Context)));
        assert!(m.context_action(ContextCommand::Policy(CompactPolicy::Absolute400k)).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let route=m.compose_action(ComposeCommand::Route(Route::Local)).ok_or_else(||invalid("route"))?;
        assert!(m.dispatch(route));assert!(m.dispatch(Action::Select(Panel::Context)));
        let policy=m.context_action(ContextCommand::Policy(CompactPolicy::Absolute400k)).ok_or_else(||invalid("policy"))?;
        assert!(m.dispatch(policy));
        assert!(m.display.rows.iter().any(|r|r.text.contains("400,000")));
        assert!(m.display.rows.iter().any(|r|r.text.contains(m.text(Text::ContextAppliedPolicy)) && r.text.contains(m.text(Text::ContextUnknown))));
        let add=m.context_action(ContextCommand::ToggleReference(ContextRef::Terminal)).ok_or_else(||invalid("ref"))?;
        assert!(m.dispatch(add));let preview=m.context_action(ContextCommand::Preview).ok_or_else(||invalid("preview"))?;
        assert!(m.dispatch(preview));
        let apply=m.context_action(ContextCommand::Apply).ok_or_else(||invalid("apply"))?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));assert!(m.dispatch(Action::Select(Panel::Context)));
        assert!(!m.dispatch(apply));assert!(m.compose_has_context(ContextRef::Terminal));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let route=m.compose_action(ComposeCommand::Route(Route::Codex)).ok_or_else(||invalid("route"))?;
        assert!(m.dispatch(route));assert_eq!(m.composer.context_policy(),CompactPolicy::NativeDefault);
        let child=m.fork_window()?;assert_eq!(child.composer.context_count(),0);
        for command in [ComposeCommand::RequestClear,ComposeCommand::ConfirmClear] {
            let action=m.compose_action(command).ok_or_else(||invalid("clear"))?;assert!(m.dispatch(action));
        }
        assert_eq!(m.composer.context_count(),0);
        Ok(())
    }
    #[test]
    fn studio_draft_isolated_from_chat_and_checkpoint() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");let session=temp.path().join("session");
        fs::create_dir(&root)?;fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.clone())?;m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        let inspect=m.studio_action(StudioCommand::Inspect(StudioItem::Review)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let token=m.studio_token().ok_or_else(||invalid("edit"))?;
        assert!(m.studio_key(token,Key::Insert("extra")));
        assert!(!m.studio_key(token,Key::Insert("stale")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status(),m.text(Text::StudioCheckpointBlocked));
        assert!(!m.composer.has_draft());
        let child=m.fork_window()?;assert!(!child.studio.any_dirty());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.studio_token().is_none());
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        assert!(!m.dispatch(inspect));
        assert!(m.studio.any_dirty());
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }
    #[test]
    fn studio_toolset_updates_chat_draft_and_clear_removes_requests() -> io::Result<()> {
        let temp=tempfile::tempdir()?;let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        for command in [StudioCommand::Section(StudioSection::Toolset),StudioCommand::Inspect(StudioItem::Vercel),
            StudioCommand::Mode(StudioItem::Vercel,Exposure::Always)] {
            let action=m.studio_action(command).ok_or_else(||invalid("studio action"))?;
            assert!(m.dispatch(action));assert!(!m.dispatch(action));
        }
        assert_eq!(m.requested_exposure(StudioItem::Vercel),Exposure::Always);
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.toolset_status().ends_with(": 0"));
        let shortcut=m.open_toolset_action().ok_or_else(||invalid("toolset shortcut"))?;
        assert!(m.dispatch(shortcut));
        assert_eq!(m.studio_section(),StudioSection::Toolset);
        assert!(!m.dispatch(shortcut));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        for command in [ComposeCommand::RequestClear,ComposeCommand::ConfirmClear] {
            let action=m.compose_action(command).ok_or_else(||invalid("clear"))?;
            assert!(m.dispatch(action));
        }
        assert_eq!(m.requested_exposure(StudioItem::Vercel),Exposure::Off);
        assert_eq!(m.display.rows.len(),1);
        Ok(())
    }
    #[test]
    fn settings_catalog_never_reads_fixtures_and_rejects_stale_actions() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        assert!(!m.read_ready());
        let action=m.settings_action(SettingsCommand::Section(SettingsSection::Connectors)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(action));
        assert!(!m.dispatch(action));
        assert_eq!(m.display.rows.len(),6);
        let inspect=m.settings_action(SettingsCommand::Inspect(CatalogEntry::Stripe)).ok_or_else(||invalid("entry"))?;
        assert!(m.dispatch(inspect));
        assert_eq!(m.settings_detail(),Some(CatalogEntry::Stripe));
        assert!(m.display.rows.iter().all(|r|r.action.is_none()));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.settings_detail().is_none());
        assert!(!m.dispatch(inspect));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.settings_action(SettingsCommand::Back).is_none());
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        assert!(!m.dispatch(action));
        assert_eq!(fs::read_dir(root)?.count(),1);
        Ok(())
    }

    #[test]
    fn startup_slot_argument_is_bounded_and_requires_session_directory(){
        let parse=|args:&[&str]|parse_model_args(args.iter().map(|s|std::ffi::OsString::from(*s)));
        assert!(parse(&["fixtures"]).is_ok());
        assert_eq!(parse(&["fixtures","--session-dir","state","--session-slot","00"]).ok().map(|v|v.2),Some(Some(0)));
        assert_eq!(parse(&["fixtures","--session-dir","state","--session-slot","31"]).ok().map(|v|v.2),Some(Some(31)));
        for args in [
            vec!["fixtures","--session-slot","0"],
            vec!["fixtures","--session-dir","state","--session-slot","32"],
            vec!["fixtures","--session-dir","state","--session-slot","-1"],
            vec!["fixtures","--session-dir","state","--session-slot","+1"],
            vec!["fixtures","--session-dir","state","--session-slot"],
            vec!["fixtures","--session-dir","state","--session-slot","1","extra"],
        ]{assert!(parse(&args).is_err());}
    }
    #[test]
    fn settings_checkpoint_catalog_is_explicit_read_only_and_older_startup_is_opt_in()->io::Result<()>{
        let (temp,mut m)=split_fixture()?;
        let dir=tempfile::tempdir()?;
        m.session=Some(SessionStore::new(dir.path(),&m.root)?);
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::SaveSession));
        assert!(m.dispatch(Action::SetTheme(Theme::Light)));
        assert!(m.dispatch(Action::SaveSession));
        fs::write(dir.path().join("rust-ai-ui-session-02.json"),b"{")?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let section=m.settings_action(SettingsCommand::Section(SettingsSection::Sessions)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(section));
        assert!(m.settings.checkpoints.is_none());
        let scan=m.settings_action(SettingsCommand::ScanSessions).ok_or_else(||invalid("scan"))?;
        assert!(m.dispatch(scan));
        assert!(!m.dispatch(scan));
        assert_eq!(m.settings.checkpoints.as_ref().map(Vec::len),Some(3));
        assert!(m.settings_action(SettingsCommand::PreviewSession(2)).is_none());
        let preview=m.settings_action(SettingsCommand::PreviewSession(0)).ok_or_else(||invalid("preview"))?;
        assert!(m.dispatch(preview));
        assert_eq!(m.preferences.theme,Theme::Light);
        assert!(m.display.rows.iter().any(|r|r.text=="--session-slot 0"));
        let back=m.settings_action(SettingsCommand::Back).ok_or_else(||invalid("back"))?;
        assert!(m.dispatch(back));
        assert!(!m.dispatch(preview));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.settings.checkpoints.is_none());
        assert_eq!(fs::read(dir.path().join("rust-ai-ui-session-02.json"))?,b"{");
        let mut restored=Model::new(temp.path().to_path_buf())?;
        assert!(restored.attach_session(dir.path()).is_err());
        restored.attach_session_slot(dir.path(),Some(0))?;
        assert_eq!(restored.preferences.theme,Theme::Dark);
        assert!(restored.dispatch(Action::SaveSession));
        assert_eq!(restored.session_status,Text::SessionFailed);
        Ok(())
    }
    #[test]
    fn appearance_reset_is_window_local_and_preserves_dirty_tabs()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let chat=m.settings_action(SettingsCommand::ChatMode(ChatMode::Source)).ok_or_else(||invalid("chat"))?;
        assert!(m.dispatch(chat));
        let layout=m.settings_action(SettingsCommand::Layout(LayoutCommand::PrimaryLarger)).ok_or_else(||invalid("layout"))?;
        assert!(m.dispatch(layout));
        let child=m.fork_window()?;
        assert_eq!(child.chat_mode(),ChatMode::Source);
        let reset=m.settings_action(SettingsCommand::ResetAppearance).ok_or_else(||invalid("reset"))?;
        assert!(m.dispatch(reset));
        assert!(!m.dispatch(reset));
        assert_eq!(m.preferences,Preferences::default());
        assert_eq!(m.chat_mode(),ChatMode::default());
        assert_eq!(m.layout,LayoutPrefs::default());
        assert_eq!(child.chat_mode(),ChatMode::Source);
        assert!(m.tabs().iter().any(|t|t.dirty));
        assert!(child.tabs().is_empty()&&!child.session_enabled());
        Ok(())
    }

    #[test]
    fn settings_appearance_updates_live_and_checkpoints_keep_old_schema() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");
        let session=temp.path().join("session");
        fs::create_dir(&root)?;
        fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(root.clone())?;
        m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let dark=m.settings_action(SettingsCommand::Theme(Theme::Dark)).ok_or_else(||invalid("theme"))?;
        assert!(m.dispatch(dark));
        assert_eq!(m.preferences().theme,Theme::Dark);
        assert!(!m.dispatch(dark));
        let spanish=m.settings_action(SettingsCommand::Locale(Locale::Es)).ok_or_else(||invalid("locale"))?;
        assert!(m.dispatch(spanish));
        assert!(m.display.rows[0].text.contains("Oscuro"));
        let layout=m.settings_action(SettingsCommand::Layout(LayoutCommand::ToggleContext)).ok_or_else(||invalid("layout"))?;
        assert!(m.dispatch(layout));
        assert!(!m.layout.context_visible);
        assert!(m.dispatch(Action::SaveSession));
        let mut restored=Model::new(root)?;
        restored.attach_session(&session)?;
        assert_eq!(restored.display.panel,Panel::Overview);
        assert_eq!(restored.preferences(),m.preferences());
        assert_eq!(restored.layout,m.layout);
        Ok(())
    }

    #[test]
    fn settings_policy_is_read_only_and_windows_are_independent() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        fs::write(temp.path().join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut m=Model::new(temp.path().to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Settings)));
        let privacy=m.settings_action(SettingsCommand::Section(SettingsSection::Privacy)).ok_or_else(||invalid("section"))?;
        assert!(m.dispatch(privacy));
        assert!(m.settings_action(SettingsCommand::Theme(Theme::Dark)).is_none());
        assert!(m.settings_action(SettingsCommand::Inspect(CatalogEntry::Vercel)).is_none());
        let budget=m.settings_action(SettingsCommand::Inspect(CatalogEntry::ApiBudget)).ok_or_else(||invalid("budget"))?;
        assert!(m.dispatch(budget));
        assert!(m.display.rows.iter().any(|r|r.text.contains("0 EUR")));
        let child=m.fork_window()?;
        assert_eq!(child.display.panel,Panel::Overview);
        assert_eq!(child.settings_section(),SettingsSection::Appearance);
        assert!(child.settings_detail().is_none());
        Ok(())
    }

    #[test]
    fn composer_draft_is_window_local_and_survives_panel_navigation() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.composer_token().is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(|| invalid("composer token"))?;
        assert!(m.compose_key(token,Key::Insert("private draft")));
        assert!(!m.compose_key(token,Key::Insert("stale")));
        let route=m.compose_action(ComposeCommand::Route(Route::Local)).ok_or_else(|| invalid("route"))?;
        assert!(m.dispatch(route));
        let prepare=m.compose_action(ComposeCommand::Prepare).ok_or_else(|| invalid("prepare"))?;
        assert!(m.dispatch(prepare));
        assert!(m.compose_prepared());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.composer_token().is_none());
        assert!(!m.dispatch(prepare));
        let child=m.fork_window()?;
        assert!(!child.composer.has_draft());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.compose_excerpt().contains("private draft"));
        assert!(!m.compose_prepared());
        assert!(!m.dispatch(route));
        assert_eq!(m.display().rows.len(),1);
        assert_eq!(m.display().rows[0].chat.as_ref().map(|c|c.source.as_str()),Some("fixture"));
        Ok(())
    }

    #[test]
    fn composer_checkpoint_never_serializes_draft() -> io::Result<()> {
        let temp=tempfile::tempdir()?;
        let root=temp.path().join("fixture");
        let session=temp.path().join("session");
        fs::create_dir(&root)?;
        fs::create_dir(&session)?;
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"),"")?;
        let mut m=Model::new(root)?;
        m.attach_session(&session)?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token=m.composer_token().ok_or_else(|| invalid("composer token"))?;
        assert!(m.compose_key(token,Key::Insert("not persisted")));
        assert!(m.dispatch(Action::SaveSession));
        assert_eq!(m.session_status(),m.text(Text::ComposeSessionBlocked));
        assert_eq!(fs::read_dir(session)?.count(),0);
        Ok(())
    }

    #[test]
    fn chat_background_search_replaces_running_query_without_hiding_page() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for i in 0..201 {
            let text = if i == 200 { "new" } else { "old" };
            writeln!(file,r#"{{"id":{i},"role":"user","text":"{text}"}}"#)?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let token = m.chat_token().ok_or_else(|| invalid("token"))?;
        let rows = Arc::clone(&m.display().rows);
        assert!(m.chat_key(token,Key::Insert("old")));
        assert!(m.chat_key(token,Key::Enter));
        let stale = m.take_read().ok_or_else(|| invalid("search"))?;
        assert_eq!(m.chat_review_status(),m.text(Text::HistorySearching));
        assert!(Arc::ptr_eq(&rows,&m.display().rows));
        assert_eq!(m.chat_token(),Some(token));
        assert!(m.chat_key(token,Key::Escape));
        assert!(m.chat_key(token,Key::Insert("new")));
        assert!(m.chat_key(token,Key::Enter));
        assert!(m.take_read().is_none());
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.display().loading);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,200);
        assert_eq!(m.chat_match_marker(200),"▸ ");
        assert!(!m.read_ready());
        Ok(())
    }

    #[test]
    fn chat_background_scope_page_refresh_and_worker_failure_are_isolated() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        use std::io::Write;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..101 { writeln!(file,r#"{{"id":{i},"role":"assistant","text":"hello"}}"#)?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let token = m.chat_token().ok_or_else(|| invalid("token"))?;
        assert!(m.chat_key(token,Key::Insert("hello")));
        assert!(m.chat_key(token,Key::Enter));
        let work = m.take_read().ok_or_else(|| invalid("worker"))?;
        let scope = m.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)).ok_or_else(|| invalid("scope"))?;
        assert!(m.dispatch(scope));
        assert!(!m.complete_read(work.run()));
        assert!(m.chat_key(token,Key::Enter));
        let work = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.read_start_failed(work.generation()));
        drop(work);
        assert_eq!(m.chat_review_status(),m.text(Text::ChatSearchFailed));
        assert!(m.display().error.is_none());
        assert_eq!(m.chat_token(),Some(token));
        assert!(m.chat_key(token,Key::Enter));
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.dispatch(Action::Next));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,100);
        assert!(m.chat_review_status().is_empty());
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_draft().is_empty());
        Ok(())
    }

    #[test]
    fn terminal_background_search_keeps_selection_until_page_changes_and_rejects_old_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),format!("{}needle\nneedle", "line\n".repeat(100)))?;
        fs::write(root.join("terminal-build.ansi"),"build\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        let row = m.presentation_display().rows[0].action.ok_or_else(|| invalid("row"))?;
        assert!(m.dispatch(row));
        let copy = m.terminal_copy_token(true).ok_or_else(|| invalid("copy"))?;
        m.terminal_find(token,"needle").map_err(|_| invalid("search"))?;
        assert_eq!(m.terminal_search_status(),m.text(Text::HistorySearching));
        assert_eq!(m.terminal_copy(copy).as_deref(),Some("line\n"));
        assert!(!m.display().loading);
        finish_fixture_read(&mut m)?;
        assert!(m.display().loading);
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start,100);
        assert_eq!(m.terminal_focus_row(),Some(0));
        assert!(m.terminal_copy(copy).is_none());
        let next = m.terminal_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.terminal_focus_row(),Some(1));
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        m.terminal_find(token,"needle").map_err(|_| invalid("search"))?;
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.dispatch(Action::SetTerminalRecording(TerminalRecording::Build)));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.terminal_search_status().is_empty());
        assert!(m.display().rows[0].text.contains("build"));
        Ok(())
    }

    #[test]
    fn terminal_background_cancel_and_start_failure_preserve_visible_recording() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"first\nsecond\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        let token = m.terminal_token().ok_or_else(|| invalid("token"))?;
        m.terminal_find(token,"first").map_err(|_| invalid("search"))?;
        let stale = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.terminal_key(token,Key::Backspace));
        assert!(!m.complete_read(stale.run()));
        assert!(m.terminal_search_status().is_empty());
        assert!(m.terminal_step(true).is_none());
        m.terminal_find(token,"second").map_err(|_| invalid("search"))?;
        let job = m.take_read().ok_or_else(|| invalid("worker"))?;
        assert!(m.read_start_failed(job.generation()));
        drop(job);
        assert_eq!(m.terminal_search_status(),m.text(Text::ChatSearchFailed));
        assert_eq!(m.terminal_token(),Some(token));
        assert!(m.display().error.is_none());
        assert!(m.terminal_key(token,Key::Escape));
        assert!(m.terminal_search_status().is_empty());
        Ok(())
    }

    #[test]
    fn chat_review_crosses_pages_and_rejects_stale_actions() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..201 {
            let text = if i==0 || i==200 { "needle" } else { "other" };
            writeln!(file,r#"{{"id":{i},"role":"user","text":"{text}"}}"#)?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.chat_token().ok_or_else(|| invalid("chat token"))?;
        assert!(m.chat_key(token,Key::Insert("needle")));
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_focus_row(),Some(0));
        let next = m.chat_review_step(true).ok_or_else(|| invalid("next result"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.display.start,200);
        assert_eq!(m.chat_match_marker(200),"▸ ");
        assert!(!m.dispatch(next));
        assert!(!m.chat_key(token,Key::Escape));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_review.is_none());
        assert!(!m.dispatch(next));
        Ok(())
    }

    #[test]
    fn chat_review_scope_and_draft_invalidate_results() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("messages.jsonl"), "{\"id\":0,\"role\":\"assistant\",\"text\":\"yes\"}\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.chat_token().ok_or_else(|| invalid("chat token"))?;
        let scope = m.chat_review_action(ChatCommand::Scope(ChatScope::Assistant)).ok_or_else(|| invalid("scope"))?;
        assert!(m.dispatch(scope));
        assert!(!m.dispatch(scope));
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_match_marker(0),"▸ ");
        assert!(!m.chat_key(token,Key::Paste("\n")));
        assert!(m.chat_key(token,Key::Insert("no")));
        assert_eq!(m.chat_match_marker(0),"");
        assert!(m.chat_key(token,Key::Enter));
        assert_eq!(m.chat_focus_row(),None);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert_eq!(m.chat_scope(),ChatScope::All);
        assert!(m.chat_draft().is_empty());
        Ok(())
    }

    #[test]
    fn chat_mode_edges_refresh_and_hidden_index() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..201 { writeln!(file, "{{\"id\":{i},\"role\":\"assistant\",\"text\":\"**fixture**\"}}")?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(!m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let edge = m.chat_edge_action(true).ok_or_else(|| invalid("missing last page"))?;
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.display().start, 0);
        assert!(m.dispatch(edge));
        assert_eq!(m.display().start, 200);
        assert!(!m.dispatch(edge));
        assert!(m.chat_edge_action(true).is_none());
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(edge)); // previous generation
        assert_eq!(m.chat_mode(), ChatMode::Source);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat.is_none());
        assert!(m.chat_edge_action(true).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert_eq!(m.chat_mode(), ChatMode::Source);
        Ok(())
    }

    #[test]
    fn chat_selection_exports_exact_bodies_in_physical_order_and_guards_revision()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let original=["**á**\r\nline","日本語","quote \" test"];
        let mut file=File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for (i,body) in original.iter().enumerate(){
            writeln!(file,"{}",serde_json::json!({"id":i,"role":if i==1{"assistant"}else{"user"},"text":body}))?;
        }
        drop(file);
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let row=m.chat_pick(2).and_then(|c|c.action).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(row));
        assert!(!m.dispatch(row));
        let old=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        let row=m.chat_pick(0).and_then(|c|c.action).ok_or_else(||invalid("pick"))?;
        assert!(m.dispatch(row));
        assert!(m.chat_copy_selected(old).is_none());
        let token=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        let payload=m.review_copy(ReviewCopy::Chat(token)).ok_or_else(||invalid("payload"))?;
        let items=payload.lines().map(serde_json::from_str::<serde_json::Value>).collect::<Result<Vec<_>,_>>()
            .map_err(|_|invalid("jsonl"))?;
        assert_eq!(items.len(),2);
        assert_eq!(items[0]["id"].as_u64(),Some(0));
        assert_eq!(items[0]["text"].as_str(),Some(original[0]));
        assert_eq!(items[1]["id"].as_u64(),Some(2));
        assert_eq!(items[1]["text"].as_str(),Some(original[2]));
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.chat_copy_selected(token).as_deref(),Some(payload.as_str()));
        let clear=m.chat_selection_action(ChatSelectionCommand::Clear).ok_or_else(||invalid("clear"))?;
        assert!(m.dispatch(clear));
        assert!(m.chat_copy_selected(token).is_none());
        assert!(!m.dispatch(clear));
        assert!(m.review_copy_controls().is_empty());
        Ok(())
    }

    #[test]
    fn chat_select_page_clears_on_navigation_refresh_and_not_search_draft()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let mut file=File::create(root.join("messages.jsonl"))?;
        use std::io::Write;
        for i in 0..101{writeln!(file,r#"{{"id":{i},"role":"assistant","text":"fixture"}}"#)?;}
        drop(file);
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        finish_fixture_read(&mut m)?;
        let select=m.chat_selection_action(ChatSelectionCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert!(m.chat_selection_action(ChatSelectionCommand::SelectPage).is_none());
        assert_eq!(m.chat_selection.count(),100);
        let copy=m.chat_selection_copy_token().ok_or_else(||invalid("copy"))?;
        assert_eq!(m.chat_copy_selected(copy).ok_or_else(||invalid("payload"))?.lines().count(),100);
        let token=m.chat_token().ok_or_else(||invalid("token"))?;
        assert!(m.chat_key(token,Key::Insert("fixture")));
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.chat_key(token,Key::Enter));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.chat_key(token,Key::Escape));
        assert!(m.chat_copy_selected(copy).is_some());
        assert!(m.dispatch(Action::Next));
        assert!(m.chat_selection_copy_token().is_none());
        finish_fixture_read(&mut m)?;
        assert!(m.chat_pick(0).is_none());
        assert!(!m.dispatch(select));
        let select=m.chat_selection_action(ChatSelectionCommand::SelectPage).ok_or_else(||invalid("select"))?;
        assert!(m.dispatch(select));
        assert_eq!(m.chat_selection.count(),1);
        assert!(m.dispatch(Action::Previous));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_copy_selected(copy).is_none());
        assert!(m.chat_selection_copy_token().is_none());
        assert!(m.dispatch(Action::Refresh));
        finish_fixture_read(&mut m)?;
        assert!(m.chat_selection_copy_token().is_none());
        Ok(())
    }

    #[test]
    fn chat_code_copy_is_literal_bounded_to_visible_rendered_block_and_generation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let body="before\r\n~~~rust\r\n  let x = **raw**;\r\n\r\n~~~\r\nafter";
        fs::write(root.join("messages.jsonl"),format!("{}\n",serde_json::json!({"id":0,"role":"assistant","text":body})))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert!(m.chat_code_token(0,0).is_none());
        assert!(m.chat_code_token(0,2).is_none());
        assert!(m.chat_code_token(1,1).is_none());
        let token=m.chat_code_token(0,1).ok_or_else(||invalid("code"))?;
        assert_eq!(m.review_copy(ReviewCopy::ChatCode(token)).as_deref(),Some("  let x = **raw**;\n"));
        assert_eq!(m.chat_copy_at(token.page,0,body).as_deref(),Some(body));
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert!(m.chat_copy_code(token).is_none());
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Rendered)));
        assert_eq!(m.chat_copy_code(token).as_deref(),Some("  let x = **raw**;\n"));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.chat_copy_code(token).is_none());
        let next=m.chat_code_token(0,1).ok_or_else(||invalid("new code"))?;
        assert_ne!(token,next);
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat_copy_code(next).is_none());
        Ok(())
    }

    #[test]
    fn chat_copy_is_visible_exact_and_independent_of_render_mode() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(root.join("messages.jsonl"))?;
        for i in 0..101 {
            writeln!(file, "{{\"id\":{i},\"role\":\"assistant\",\"text\":\"**á**\\r\\nline\"}}")?;
        }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        let source = "**á**\r\nline";
        assert!(m.chat_copy(0, source).is_none());
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        assert_eq!(m.chat_copy(0, source).as_deref(), Some(source));
        assert!(m.chat_copy(0, "wrong").is_none());
        assert!(m.chat_copy(100, source).is_none());
        assert!(m.dispatch(Action::SetChatMode(ChatMode::Source)));
        assert_eq!(m.chat_copy(0, source).as_deref(), Some(source));
        assert!(m.dispatch(Action::Next));
        assert!(m.chat_copy(0, source).is_none());
        assert_eq!(m.chat_copy(100, source).as_deref(), Some(source));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.chat_copy(100, source).is_none());
        Ok(())
    }

    #[test]
    fn chat_refresh_recovers_from_changed_file_and_rejects_bad_messages() -> io::Result<()> {
        use std::io::Write;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let path = root.join("messages.jsonl");
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut file = File::create(&path)?;
        for i in 0..101 { writeln!(file, "{{\"id\":{i},\"role\":\"user\",\"text\":\"ok\"}}")?; }
        drop(file);
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        fs::OpenOptions::new().append(true).open(&path)?.write_all(b"bad\n")?;
        assert!(m.dispatch(Action::Next));
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(m.dispatch(Action::Refresh));
        assert_eq!(m.display().rows.len(), PAGE_SIZE);
        assert!(m.dispatch(Action::Next));
        assert!(m.display().error.is_some());
        assert!(m.display().rows.is_empty());
        assert!(message_row(0, r#"{"id":0,"role":"user","text":"\u0000"}"#.into()).is_err());
        Ok(())
    }

    #[test]
    fn lazy_navigation_clears_failed_panel_and_recovers() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        assert!(Model::new(root.to_path_buf()).is_err());
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut model = Model::new(root.to_path_buf())?;
        assert_eq!(model.display().panel, Panel::Overview);
        assert!(!model.dispatch(Action::Next));
        fs::write(root.join("changes.diff"), format!("--- a/x\n+++ b/x\n@@ -1,49 +1,49 @@\n{}{}", "-old\n".repeat(49), "+new\n".repeat(49)))?;
        assert!(model.dispatch(Action::Select(Panel::Changes)));
        assert_eq!(model.display().rows.len(), 100);
        assert!(model.dispatch(Action::Next));
        assert_eq!(model.display().rows.len(), 1);
        assert!(!model.dispatch(Action::Next));
        assert!(model.dispatch(Action::Previous));
        assert_eq!(model.display().start, 0);
        assert!(model.dispatch(Action::Select(Panel::Chat)));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        fs::write(root.join("messages.jsonl"), r#"{"id":0,"role":"assistant","text":"fixture"}"#)?;
        assert!(model.dispatch(Action::Refresh));
        assert_eq!(model.display().rows.len(), 1);
        assert!(model.display().error.is_none());
        Ok(())
    }

    fn fixture_tree(root: &Path) -> io::Result<()> {
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        for folder in 0..FOLDER_COUNT {
            fs::create_dir_all(root.join(format!("tree/dir-{folder:03}")))?;
        }
        Ok(())
    }

    #[test]
    fn explorer_search_open_return_and_reveal_preserve_dirty_buffer()->io::Result<()>{
        let (_temp,mut m)=split_fixture()?;
        let first=m.tabs()[0].id;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        let token=m.explorer_token().ok_or_else(||invalid("token"))?;
        assert!(m.explorer_key(token,Key::Insert("dir-000 file-000")));
        assert!(m.explorer_key(token,Key::Enter));
        assert!(!m.explorer_key(token,Key::Escape));
        assert_eq!(m.display.rows.len(),1);
        let open=m.display.rows[0].action.ok_or_else(||invalid("open"))?;
        assert!(m.dispatch(open));
        assert_eq!(m.tabs()[0].id,first);
        assert!(m.tabs()[0].dirty);
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert_eq!(m.display.rows[0].action,Some(open));
        assert!(m.dispatch(open));
        let reveal=m.reveal_source_action().ok_or_else(||invalid("reveal"))?;
        assert!(m.dispatch(reveal));
        assert!(m.explorer_plan.is_none());
        assert!(!m.dispatch(open));
        assert!(m.display.rows.iter().any(|r|r.action==Some(Action::OpenFile{folder:0,file:0})));
        assert!(m.dispatch(Action::OpenFile{folder:0,file:0}));
        assert!(m.tabs()[0].dirty);
        assert!(m.display.rows.iter().any(|r|r.text.contains("UI spike edit")));
        Ok(())
    }

    #[test]
    fn explorer_background_replaces_filter_and_query_and_retains_tree_offset()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fixture_tree(root)?;
        fs::write(root.join("tree/dir-000/file-001.rs"),"fixture")?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        finish_fixture_read(&mut m)?;
        let token=m.explorer_token().ok_or_else(||invalid("token"))?;
        assert!(m.explorer_key(token,Key::Insert("dir-000 file-001")));
        assert!(m.explorer_key(token,Key::Enter));
        let stale=m.take_read().ok_or_else(||invalid("read"))?;
        let filter=m.explorer_filter_action(ExplorerFilter::Folders).ok_or_else(||invalid("filter"))?;
        assert!(m.dispatch(filter));
        assert!(!m.dispatch(filter));
        assert!(!m.complete_read(stale.run()));
        finish_fixture_read(&mut m)?;
        assert!(m.display.rows.is_empty() && m.display.error.is_none());
        let filter=m.explorer_filter_action(ExplorerFilter::Files).ok_or_else(||invalid("files"))?;
        assert!(m.dispatch(filter));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display.rows.len(),1);
        let clear=m.explorer_clear_action().ok_or_else(||invalid("clear"))?;
        assert!(m.dispatch(clear));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display.rows.len(),FOLDER_COUNT);
        assert_eq!(m.explorer_start,0);
        assert!(!m.dispatch(clear));
        Ok(())
    }

    #[test]
    fn explorer_does_not_read_collapsed_children_and_checks_visible_files() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        let mut expanded = [false; FOLDER_COUNT];
        let (rows, more) = explorer_page(root, &expanded, 0)?;
        assert_eq!(rows.len(), 100);
        assert!(!more);
        assert_eq!(rows[99].action, Some(Action::ToggleFolder(99)));
        expanded[99] = true;
        assert!(explorer_page(root, &expanded, 100).is_err());
        let folder = root.join("tree/dir-099");
        for index in 0..FILES_PER_FOLDER {
            fs::write(folder.join(format!("file-{index:03}.rs")), "fixture")?;
        }
        let (rows, more) = explorer_page(root, &expanded, 100)?;
        assert_eq!(rows.len(), 100);
        assert!(!more);
        assert_eq!(rows[99].action, Some(Action::OpenFile { folder: 99, file: 99 }));
        fs::remove_file(folder.join("file-099.rs"))?;
        assert!(explorer_page(root, &expanded, 100).is_err());
        Ok(())
    }

    #[test]
    fn folder_expansion_and_file_preview_keep_explorer_position() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "const VALUE: u8 = 1;\n")?;
        }
        fs::write(root.join("large.rs"), "large source\n")?;
        let mut model = Model::new(root.to_path_buf())?;
        assert!(model.dispatch(Action::Select(Panel::Explorer)));
        assert!(!model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::ToggleFolder(0)));
        assert!(model.display().can_next());
        assert_eq!(model.display().rows[1].action, Some(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::Next));
        assert_eq!(model.display().start, 100);
        assert!(!model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 99 }));
        assert_eq!(model.display().heading(), "Source · dir-000/file-099.rs");
        assert!(model.display().rows[0].text.contains("const VALUE"));
        assert!(model.can_open_large_source());
        assert!(model.dispatch(Action::OpenLargeSource));
        assert_eq!(model.display().heading(), "Source · large.rs");
        assert!(model.dispatch(Action::Select(Panel::Explorer)));
        assert_eq!(model.display().start, 100);
        assert!(model.dispatch(Action::Previous));
        assert!(model.dispatch(Action::ToggleFolder(0)));
        assert!(!model.display().can_next());
        Ok(())
    }

    fn split_fixture() -> io::Result<(tempfile::TempDir, Model)> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), format!("fixture {file}\n").repeat(202))?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        Ok((temp, model))
    }
    fn split_cmd(model: &mut Model, command: SplitCommand) -> io::Result<bool> {
        let action = model.split_action(command).ok_or_else(|| invalid("split action unavailable"))?;
        Ok(model.dispatch(action))
    }

    #[test]
    fn split_uses_same_buffer_with_independent_pages_and_swap() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert_eq!(model.tabs().len(), 1);
        assert!(split_cmd(&mut model, SplitCommand::Next)?);
        assert_eq!(model.display().start, 0);
        assert_eq!(model.split_display().map(|p| p.start), Some(100));
        assert!(split_cmd(&mut model, SplitCommand::Swap)?);
        assert_eq!(model.display().start, 100);
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert_eq!(model.split_axis(), Some(SplitAxis::Stacked));
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.split_display().is_some_and(|p| p.rows.iter().all(|r| r.action.is_none())));
        Ok(())
    }

    #[test]
    fn split_tracks_revision_and_clamps_after_buffer_shrinks() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        split_cmd(&mut model, SplitCommand::Next)?;
        split_cmd(&mut model, SplitCommand::Next)?;
        let stale = model.split_action(SplitCommand::Previous).ok_or_else(|| invalid("previous"))?;
        let token = model.source_token().ok_or_else(|| invalid("token"))?;
        let length = "fixture 0\n".repeat(202).len();
        model.replace_editor_text(token.tab, token.revision, 0..length, "short\n")
            .map_err(|_| invalid("edit"))?;
        assert_eq!(model.split_display().map(|p| p.start), Some(0));
        assert!(model.split_display().is_some_and(|p| p.rows[0].text.contains("short")));
        assert!(!model.dispatch(stale));
        assert_eq!(model.tabs().len(), 1);
        Ok(())
    }

    #[test]
    fn split_retains_other_tab_and_releases_when_closed() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        let first = model.source_token().ok_or_else(|| invalid("token"))?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        model.dispatch(Action::Select(Panel::Explorer));
        assert!(model.split_display().is_none());
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 1 }));
        assert!(model.display().heading().contains("file-001"));
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-000")));
        assert!(split_cmd(&mut model, SplitCommand::Swap)?);
        assert!(model.display().heading().contains("file-000"));
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-001")));
        assert!(split_cmd(&mut model, SplitCommand::PinActive)?);
        assert!(model.split_display().is_some_and(|p| p.heading().contains("file-000")));
        assert!(model.dispatch(Action::CloseTab(first.tab)));
        assert!(model.split_display().is_none() && model.split_axis().is_none());
        assert_eq!(model.tabs().len(), 1);
        Ok(())
    }

    #[test]
    fn diff_section_tokens_follow_focused_file_and_hunk_not_presentation()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        let a="--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n@@ -5 +5 @@\n-c\n+d\n";
        let b="--- a/y\n+++ b/y\n@@ -1 +1 @@\n-e\n+f";
        fs::write(root.join("changes.diff"),format!("{a}{b}"))?;
        let mut m=Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let file=m.diff_section_token(false).ok_or_else(||invalid("file"))?;
        let hunk=m.diff_section_token(true).ok_or_else(||invalid("hunk"))?;
        assert_eq!(m.review_copy(ReviewCopy::DiffSection(file)).as_deref(),Some(a));
        assert_eq!(m.diff_copy_section(hunk).as_deref(),Some("@@ -1 +1 @@\n-a\n+b\n"));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert!(m.dispatch(m.diff_context_action(true).ok_or_else(||invalid("fold"))?));
        assert_eq!(m.diff_copy_section(file).as_deref(),Some(a));
        assert!(m.dispatch(m.diff_action(DiffJump::NextHunk).ok_or_else(||invalid("first hunk"))?));
        assert!(m.dispatch(m.diff_action(DiffJump::NextHunk).ok_or_else(||invalid("next hunk"))?));
        assert!(m.diff_copy_section(hunk).is_none());
        let next=m.diff_section_token(true).ok_or_else(||invalid("next hunk"))?;
        assert_eq!(m.diff_copy_section(next).as_deref(),Some("@@ -5 +5 @@\n-c\n+d\n"));
        assert!(m.diff_hunk_status().contains("2/2"));
        assert!(m.dispatch(m.diff_file_step(true).ok_or_else(||invalid("next file"))?));
        assert!(m.diff_copy_section(file).is_none());
        assert!(m.diff_copy_section(next).is_none());
        let other=m.diff_section_token(false).ok_or_else(||invalid("other file"))?;
        assert_eq!(m.diff_copy_section(other).as_deref(),Some(b));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.diff_copy_section(other).is_none());
        Ok(())
    }

    #[test]
    fn terminal_range_worker_start_failure_clears_selection()->io::Result<()>{
        let temp=tempfile::tempdir()?;
        let root=temp.path();
        fs::write(root.join("COMPLETE.txt"),"synthetic-fixtures-v1\n")?;
        fs::write(root.join("terminal.ansi"),"line\n".repeat(201))?;
        let mut m=Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Terminal)));
        finish_fixture_read(&mut m)?;
        assert!(m.dispatch(m.terminal_action(TerminalCommand::SelectPage).ok_or_else(||invalid("select"))?));
        assert!(m.dispatch(m.terminal_action(TerminalCommand::ToggleRange).ok_or_else(||invalid("range"))?));
        assert!(m.dispatch(Action::Next));
        let work=m.take_read().ok_or_else(||invalid("worker"))?;
        assert!(m.read_start_failed(work.generation()));
        drop(work);
        assert!(m.display.error.is_some());
        assert!(!m.terminal_range_mode());
        assert!(m.terminal_bounds().is_none());
        assert!(m.review_copy_controls().is_empty());
        Ok(())
    }

    #[test]
    fn diff_mode_projection_keeps_physical_page_and_guarded_copy() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let text = "--- a/x\r\n+++ b/x\r\n@@ -1 +1 @@\r\n-old\r\n+new";
        fs::write(root.join("changes.diff"), text)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let token = m.diff_copy_token().ok_or_else(|| invalid("copy token"))?;
        let raw = std::sync::Arc::clone(&m.display().rows);
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.display().rows));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert_eq!(m.diff_copy_page(token).as_deref(), Some(text));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::Unified)));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.presentation_display().rows));
        assert!(m.dispatch(Action::Refresh));
        assert!(m.diff_copy_page(token).is_none());
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.diff_copy_token().is_none());
        assert!(!m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        Ok(())
    }
    #[test]
    fn file_focus_navigates_same_page_and_rejects_stale_events() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n--- a/y\n+++ b/y\n@@ -1,100 +1,100 @@\n{}-c\n+d\n--- a/z\n+++ b/z\n@@ -1 +1 @@\n-e\n+f\n", " x\n".repeat(99));
        fs::write(root.join("changes.diff"), patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert_eq!(m.diff_file_count(), 3);
        let next = m.diff_file_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.diff_file_index(), Some(1));
        assert_eq!(m.display().start, 0);
        assert_eq!(m.diff_focus_row(), Some(5));
        assert!(!m.dispatch(next));
        let next = m.diff_file_step(true).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.display().start, 100);
        assert_eq!(m.diff_file_index(), Some(2));
        assert!(m.diff_file_status().contains("b/z"));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(next));
        Ok(())
    }
    #[test]
    fn background_diff_projection_and_copy_follow_accepted_generation() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        fs::write(root.join("changes.diff"), "--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\n")?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        assert!(m.diff_copy_token().is_none());
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        let token = m.diff_copy_token().ok_or_else(|| invalid("token"))?;
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert!(m.dispatch(Action::Refresh));
        assert!(m.presentation_display().rows.is_empty());
        assert!(m.diff_copy_page(token).is_none());
        let request = m.take_read().ok_or_else(|| invalid("request"))?;
        assert!(m.complete_read(request.run()));
        assert_eq!(m.presentation_display().rows.len(), 4);
        assert!(m.diff_copy_page(token).is_none());
        Ok(())
    }
    #[test]
    fn diff_exact_navigation_and_fold_are_independent_of_copy_and_mode() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,13 +1,13 @@\n-a\n+b\n{}-c\n+d\n@@ -20 +20 @@\n-e\n+f\n", " x\n".repeat(11));
        fs::write(root.join("changes.diff"), &patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        let copy = m.diff_copy_token().ok_or_else(|| invalid("copy"))?;
        let raw = std::sync::Arc::clone(&m.display().rows);
        let first = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first"))?;
        assert!(m.dispatch(first));
        assert_eq!(m.diff_focus_row(), Some(3));
        let next = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("next"))?;
        assert!(m.dispatch(next));
        assert!(!m.dispatch(next));
        assert_eq!(m.diff_focus_row(), Some(16));
        let collapse = m.diff_context_action(true).ok_or_else(|| invalid("collapse"))?;
        assert!(m.dispatch(collapse));
        assert!(!m.dispatch(collapse));
        assert!(m.diff_context_collapsed());
        assert_eq!(m.diff_focus_row(), Some(12));
        assert!(m.dispatch(Action::SetDiffMode(DiffMode::SideBySide)));
        assert_eq!(m.diff_focus_row(), Some(11));
        assert!(m.dispatch(Action::SetLocale(Locale::Es)));
        assert!(m.presentation_display().rows.iter().any(|r| r.text.contains(m.text(Text::DiffHiddenContext))));
        assert_eq!(m.diff_copy_page(copy).as_deref(), Some(patch.as_str()));
        assert!(std::sync::Arc::ptr_eq(&raw, &m.display().rows));
        let expand = m.diff_context_action(false).ok_or_else(|| invalid("expand"))?;
        assert!(m.dispatch(expand));
        assert_eq!(m.diff_focus_row(), Some(15));
        assert!(m.dispatch(Action::Refresh));
        assert!(!m.dispatch(collapse));
        assert!(m.diff_copy_page(copy).is_none());
        assert!(!m.diff_context_collapsed());
        Ok(())
    }

    #[test]
    fn diff_background_jump_keeps_focus_only_for_accepted_page() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100));
        fs::write(root.join("changes.diff"), patch)?;
        let mut m = Model::new(root.to_path_buf())?;
        m.enable_background_reads();
        assert!(m.dispatch(Action::Select(Panel::Changes)));
        finish_fixture_read(&mut m)?;
        let first = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first"))?;
        assert!(m.dispatch(first));
        let collapse = m.diff_context_action(true).ok_or_else(|| invalid("collapse"))?;
        assert!(m.dispatch(collapse));
        let jump = m.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("jump"))?;
        assert!(m.dispatch(jump));
        assert!(m.display().loading);
        assert!(m.diff_focus_row().is_none());
        assert!(!m.dispatch(jump));
        finish_fixture_read(&mut m)?;
        assert_eq!(m.display().start, PAGE_SIZE);
        assert_eq!(m.diff_focus_row(), Some(5));
        assert!(m.diff_context_collapsed());
        assert!(!m.dispatch(collapse));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(m.diff_focus_row().is_none());
        assert!(!m.diff_context_collapsed());
        Ok(())
    }

    #[test]
    fn diff_snapshot_refresh_and_stale_jump() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let patch = format!("--- a/x\n+++ b/x\n@@ -1,102 +1,102 @@\n-a\n+b\n{}-c\n+d\n", " x\n".repeat(100));
        fs::write(root.join("changes.diff"), &patch)?;
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Changes));
        assert!(model.diff_status().contains("+2 / −2"));
        let first = model.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("first jump"))?;
        assert!(model.dispatch(first));
        assert_eq!(model.diff_focus_row(), Some(3));
        assert!(!model.dispatch(first));
        let jump = model.diff_action(DiffJump::NextBlock).ok_or_else(|| invalid("jump"))?;
        fs::write(root.join("changes.diff"), "broken")?;
        assert!(model.dispatch(jump));
        assert_eq!(model.display().start, 100);
        assert!(!model.dispatch(jump));
        assert!(model.dispatch(Action::Refresh));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        assert!(model.diff_status().is_empty());
        fs::write(root.join("changes.diff"), patch)?;
        assert!(model.dispatch(Action::Refresh));
        assert_eq!(model.display().start, 0);
        assert!(!model.dispatch(jump));
        model.dispatch(Action::Select(Panel::Overview));
        assert!(model.diff.is_none());
        Ok(())
    }

    #[test]
    fn theme_and_locale_preserve_buffers_and_split() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        let token = model.source_token().ok_or_else(|| invalid("token"))?;
        model.find_text(token, "fixture").map_err(|_| invalid("find"))?;
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        let before = model.display().clone();
        let secondary = model.split_display().cloned();
        let token = model.source_token();
        assert!(model.dispatch(Action::SetLocale(Locale::Es)));
        assert!(model.dispatch(Action::SetTheme(Theme::Dark)));
        assert!(!model.dispatch(Action::SetLocale(Locale::Es)));
        assert!(!model.dispatch(Action::SetTheme(Theme::Dark)));
        assert_eq!(model.display(), &before);
        assert_eq!(model.split_display(), secondary.as_ref());
        assert_eq!(model.source_token(), token);
        assert!(model.tabs()[0].dirty);
        assert!(model.display().heading_for(model.locale()).starts_with("Código · "));
        assert!(model.editor_status_for(model.locale()).contains("Modificado"));
        assert!(model.dispatch(Action::CloseTab(model.tabs()[0].id)));
        assert_eq!(model.localized_notice(), "Deshaz o descarta los cambios antes de cerrar.");
        Ok(())
    }

    #[test]
    fn closing_split_never_closes_dirty_buffer() -> io::Result<()> {
        let (_temp, mut model) = split_fixture()?;
        assert!(model.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        let close = model.split_action(SplitCommand::Close).ok_or_else(|| invalid("close"))?;
        assert!(model.dispatch(close));
        assert_eq!(model.tabs().len(), 1);
        assert!(model.tabs()[0].dirty);
        assert!(model.dispatch(Action::SetSplit(SplitAxis::Stacked)));
        assert!(!model.dispatch(close));
        Ok(())
    }

    #[test]
    fn find_jumps_pages_and_revision_invalidates_matches() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n".repeat(202))?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let token = model.source_token().ok_or_else(|| invalid("missing token"))?;
        model.find_text(token, "fixture").map_err(|_| invalid("find"))?;
        assert!(model.search_status().contains("1 / 202"));
        let previous = model.match_action(false).ok_or_else(|| invalid("step"))?;
        assert!(model.dispatch(previous));
        assert_eq!(model.display().start, 200);
        assert!(model.display().rows[1].text.starts_with("▶ "));
        assert!(!model.dispatch(previous));
        let next = model.match_action(true).ok_or_else(|| invalid("next"))?;
        assert!(model.dispatch(next));
        assert_eq!(model.display().start, 0);
        let old_clear = model.clear_find_action().ok_or_else(|| invalid("clear"))?;
        model.find_text(token, "missing").map_err(|_| invalid("find"))?;
        assert!(model.search_status().contains("no matches"));
        assert!(!model.dispatch(old_clear));
        model.goto_line(token, 201).map_err(|_| invalid("goto"))?;
        assert_eq!(model.display().start, 200);
        model.goto_line(token, 203).map_err(|_| invalid("trailing line"))?;
        assert_eq!(model.goto_line(token, 204), Err(EditError::InvalidRange));
        let edit = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(model.dispatch(edit));
        assert!(model.search_status().is_empty());
        assert_eq!(model.find_text(token, "fixture"), Err(EditError::Stale));
        assert_eq!(model.goto_line(token, 1), Err(EditError::Stale));
        Ok(())
    }

    #[test]
    fn search_is_tab_local_and_clean_refresh_invalidates_old_token() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let first = model.source_token().ok_or_else(|| invalid("token"))?;
        model.find_text(first, "fixture").map_err(|_| invalid("find"))?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::OpenFile { folder: 0, file: 1 });
        assert!(model.search_status().is_empty());
        assert_eq!(model.goto_line(first, 1), Err(EditError::Stale));
        assert!(model.dispatch(Action::SelectTab(first.tab)));
        assert!(model.search_status().contains("1 / 1"));
        fs::write(root.join("tree/dir-000/file-000.rs"), "changed\n")?;
        assert!(model.dispatch(Action::Refresh));
        assert!(model.search_status().is_empty());
        assert_eq!(model.find_text(first, "fixture"), Err(EditError::Stale));
        Ok(())
    }

    #[test]
    fn reviewed_dirty_tab_close_and_discard_are_distinct_and_single_use() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let source = m.source_token().ok_or_else(|| invalid("token"))?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        let discard = m.editor_action(EditCommand::Discard).ok_or_else(|| invalid("discard"))?;
        assert!(m.dispatch(discard));
        assert!(m.tabs()[0].dirty);
        assert_eq!(m.close_review_scope(),Some(CloseScope::Discard(source.tab)));
        let old = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        let cancel = m.close_cancel_action().ok_or_else(|| invalid("cancel"))?;
        assert!(m.dispatch(cancel));
        assert!(!m.dispatch(old));
        assert!(m.dispatch(discard));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert_ne!(old,confirm);
        assert!(m.dispatch(confirm));
        assert!(!m.tabs()[0].dirty);
        assert!(!m.dispatch(confirm));
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::CloseTab(source.tab)));
        assert!(m.tabs()[0].dirty);
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert!(m.tabs().is_empty());
        assert_eq!(m.display.panel,Panel::Explorer);
        assert!(!m.dispatch(confirm));
        Ok(())
    }

    #[test]
    fn stale_close_review_cannot_discard_a_new_revision_or_different_panel() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        let id = m.tabs()[0].id;
        assert!(m.dispatch(Action::CloseTab(id)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        let token = m.source_token().ok_or_else(|| invalid("token"))?;
        assert!(m.replace_editor_text(token.tab,token.revision,0..0,"more ").is_ok());
        assert!(m.close_confirm_action().is_none());
        assert_eq!(m.close_review_summary(),m.text(Text::CloseReviewStale));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(Action::CloseTab(id)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.dispatch(confirm));
        assert!(m.dispatch(Action::Select(Panel::Source)));
        assert!(m.close_review_scope().is_none());
        assert!(!m.dispatch(confirm));
        assert!(m.tabs()[0].dirty);
        Ok(())
    }

    #[test]
    fn close_others_and_all_reconcile_active_and_pinned_preview() -> io::Result<()> {
        let (_temp, mut m) = split_fixture()?;
        let keep = m.tabs()[0].id;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile { folder:0,file:1 }));
        let other = m.tabs().iter().find(|t|t.id!=keep).ok_or_else(|| invalid("other"))?.id;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::RequestClose(CloseScope::Others(other))));
        assert_eq!(m.close_review_tabs().len(),1);
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert_eq!(m.tabs().len(),1);
        assert_eq!(m.tabs()[0].id,other);
        assert!(m.tabs()[0].dirty && m.tabs()[0].active);
        assert!(m.split_axis().is_none());
        assert!(m.dispatch(Action::RequestClose(CloseScope::AllTabs)));
        let confirm = m.close_confirm_action().ok_or_else(|| invalid("confirm"))?;
        assert!(m.dispatch(confirm));
        assert!(m.tabs().is_empty());
        assert_eq!(m.display.panel,Panel::Explorer);
        Ok(())
    }

    #[test]
    fn window_close_requires_explicit_review_for_hidden_editor_and_chat_drafts() -> io::Result<()> {
        let (temp, mut m) = split_fixture()?;
        fs::write(temp.path().join("messages.jsonl"),"{\"id\":0,\"role\":\"user\",\"text\":\"fixture\"}\n")?;
        let edit = m.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit"))?;
        assert!(m.dispatch(edit));
        assert!(m.dispatch(Action::Select(Panel::Chat)));
        let token = m.composer_token().ok_or_else(|| invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert("draft")));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(id)) = m.close_confirm_action() else { return Err(invalid("confirm")); };
        assert!(!m.request_window_close());
        assert_eq!(m.close_confirm_action(),Some(Action::ConfirmClose(id)));
        assert!(m.close_review_summary().contains(m.text(Text::CloseChatDraft)));
        assert!(!m.dispatch(Action::ConfirmClose(id)));
        let token = m.composer_token().ok_or_else(|| invalid("composer"))?;
        assert!(m.compose_key(token,Key::Insert(" newer")));
        assert!(!m.confirm_window_close(id));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(next)) = m.close_confirm_action() else { return Err(invalid("confirm")); };
        assert_ne!(next,id);
        assert!(m.confirm_window_close(next));
        assert!(!m.confirm_window_close(next));
        assert!(m.tabs()[0].dirty); // native effect, not a destructive model mutation
        let mut child = m.fork_window()?;
        assert!(child.request_window_close());
        Ok(())
    }

    #[test]
    fn tab_order_and_navigation_preserve_dirty_buffer_split_and_revision() -> io::Result<()> {
        let (_temp, mut m)=split_fixture()?;
        let first=m.tabs()[0].id;
        assert!(m.dispatch(Action::SetSplit(SplitAxis::SideBySide)));
        assert!(m.dispatch(Action::Select(Panel::Explorer)));
        assert!(m.dispatch(Action::OpenFile{folder:0,file:1}));
        let second=m.tabs()[1].id;
        let edit=m.editor_action(EditCommand::Comment).ok_or_else(||invalid("edit"))?;
        assert!(m.dispatch(edit));
        let token=m.source_token().ok_or_else(||invalid("token"))?;
        let rows=Arc::clone(&m.display().rows);
        let move_left=m.tab_navigation_action(false,true).ok_or_else(||invalid("move"))?;
        assert!(m.dispatch(Action::RequestClose(CloseScope::AllTabs)));
        let old=m.close_confirm_action().ok_or_else(||invalid("review"))?;
        assert!(m.dispatch(move_left));
        assert_eq!(m.tabs().iter().map(|t|t.id).collect::<Vec<_>>(),vec![second,first]);
        assert_eq!(m.source_token(),Some(token));
        assert!(Arc::ptr_eq(&rows,&m.display().rows));
        assert!(!m.dispatch(move_left));
        assert!(!m.dispatch(old));
        assert!(m.tabs()[0].dirty && m.tabs()[0].active);
        let next=m.tab_navigation_action(true,false).ok_or_else(||invalid("next"))?;
        assert!(m.dispatch(next));
        assert_eq!(m.source_token().map(|t|t.tab),Some(first));
        assert!(!m.dispatch(next));
        let previous=m.tab_navigation_action(false,false).ok_or_else(||invalid("previous"))?;
        assert!(m.dispatch(previous));
        assert_eq!(m.source_token(),Some(token));
        assert!(m.split_axis().is_some());
        Ok(())
    }

    #[test]
    fn hidden_skill_drafts_require_window_review_and_cancel_preserves_them() -> io::Result<()> {
        let (_temp, mut m)=split_fixture()?;
        assert!(m.dispatch(Action::Select(Panel::Studio)));
        let inspect=m.studio_action(StudioCommand::Inspect(StudioItem::Review)).ok_or_else(||invalid("inspect"))?;
        assert!(m.dispatch(inspect));
        let token=m.studio_token().ok_or_else(||invalid("token"))?;
        assert!(m.studio_key(token,Key::Insert("extra")));
        assert!(m.dispatch(Action::Select(Panel::Overview)));
        assert!(!m.request_window_close());
        assert!(m.close_review_summary().contains(m.text(Text::CloseSkillDrafts)));
        let Some(Action::ConfirmClose(id))=m.close_confirm_action() else {return Err(invalid("review"));};
        let cancel=m.close_cancel_action().ok_or_else(||invalid("cancel"))?;
        assert!(m.dispatch(cancel));
        assert!(m.studio.any_dirty());
        assert!(!m.confirm_window_close(id));
        assert!(!m.request_window_close());
        let Some(Action::ConfirmClose(next))=m.close_confirm_action() else {return Err(invalid("review"));};
        assert_ne!(id,next);
        assert!(m.confirm_window_close(next));
        Ok(())
    }

    #[test]
    fn tab_edits_survive_navigation_and_never_write_fixture() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        model.dispatch(Action::OpenFile { folder: 0, file: 0 });
        let action = model.editor_action(EditCommand::Comment).ok_or_else(|| invalid("edit unavailable"))?;
        assert!(model.dispatch(action));
        assert!(!model.dispatch(action));
        let first = model.tabs()[0].id;
        assert!(model.tabs()[0].dirty);
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::OpenFile { folder: 0, file: 1 });
        assert_eq!(model.tabs().len(), 2);
        model.dispatch(Action::SelectTab(first));
        assert!(model.display().rows.iter().any(|r| r.text.contains("UI spike edit")));
        assert!(model.dispatch(Action::CloseTab(first)));
        assert_eq!(model.tabs().len(), 2);
        assert!(!model.editor_notice().is_empty());
        let undo = model.editor_action(EditCommand::Undo).ok_or_else(|| invalid("undo unavailable"))?;
        assert!(model.dispatch(undo));
        assert!(!model.tabs()[0].dirty);
        assert!(model.dispatch(Action::CloseTab(first)));
        assert_eq!(model.tabs().len(), 1);
        assert_eq!(fs::read_to_string(root.join("tree/dir-000/file-000.rs"))?, "fixture\n");
        Ok(())
    }

    #[test]
    fn preview_failure_does_not_show_previous_file_and_keeps_identity() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        fixture_tree(root)?;
        for file in 0..FILES_PER_FOLDER {
            fs::write(root.join(format!("tree/dir-000/file-{file:03}.rs")), "fixture\n")?;
        }
        let mut model = Model::new(root.to_path_buf())?;
        model.dispatch(Action::Select(Panel::Explorer));
        model.dispatch(Action::ToggleFolder(0));
        fs::remove_file(root.join("tree/dir-000/file-000.rs"))?;
        assert!(model.dispatch(Action::OpenFile { folder: 0, file: 0 }));
        assert!(model.display().error.is_some());
        assert!(model.display().rows.is_empty());
        assert_eq!(model.display().heading(), "Source · dir-000/file-000.rs");
        fs::write(root.join("tree/dir-000/file-000.rs"), "recovered")?;
        assert!(model.dispatch(Action::Refresh));
        assert!(model.display().error.is_none());
        assert!(model.display().rows[0].text.contains("recovered"));
        Ok(())
    }
}
