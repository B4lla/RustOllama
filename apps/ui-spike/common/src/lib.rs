//! Shared view model for F00a's two native candidates; edits remain in memory.
//! Generated synthetic fixtures by default. Optional manual Linux diagnostics; no product DB or process control.
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::Arc,
};
use ai_performance::{DIFF_LINES, FILE_COUNT, MESSAGE_COUNT, SOURCE_BYTES, TERMINAL_LINES};

mod diagnostic_view;
mod diagnostic_queue;
mod catalog_capture;
mod history_capture;
mod preferences_capture;
mod operations_capture;
mod model_inventory;
mod service_review;
mod planning_review;
#[cfg(all(target_os="linux",feature="offline-db"))]
mod db_review;
pub use service_review::Command as ServiceReviewCommand;
#[cfg(feature="manual-pty")]
mod manual_pty;
#[cfg(feature="manual-pty")]
pub use manual_pty::Command as ManualPtyCommand;
mod git_capture;
mod workspace_view;
mod workspace_draft;
mod workspace_search;
mod workspace_write;
mod workspace_conflict;
pub use workspace_view::{WorkspaceCommand, WorkspaceRequest, WorkspaceCompletion, WorkspaceTabView};
pub use git_capture::{GitCaptureCommand, GitCaptureRequest, GitCaptureCompletion, GitCaptureFilter};
pub use diagnostic_queue::{DiagnosticRequest, DiagnosticCompletion};
mod editor;
pub use editor::{EditCommand, EditError, TabView, ConflictChoice, ConflictToken, MAX_TABS, MAX_BUFFER_BYTES};
use editor::{Content, Loaded, Tabs};
mod presentation;
pub use presentation::{Locale, Theme, Preferences, Text, Palette, SPACE_SMALL, SPACE, PADDING, NAV_WIDTH, CONTEXT_WIDTH, CONTROL_RADIUS};
mod diff;
pub use diff::{DiffKind, DiffLine, DiffSummary, DiffJump, DiffMode, DiffFile, DiffFileKind, DiffCopyToken, DiffCopyScope,DiffSectionToken, MAX_DIFF_FILES};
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
mod model_terminal;
mod model_diff_projection;
mod model_window;
mod notifications;
pub use notifications::{NotificationCommand,NotificationFilter,NotificationRow,NotificationSeverity};
mod model_session;
mod model_reads;
mod model_panels;
mod model_chat;
mod model_review;
mod model_editor;
mod model_explorer;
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
pub use model_chat::{ChatReuseMode,ChatReuseToken};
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
pub use terminal_index::{TerminalRecording, TerminalToken, TerminalCopyToken, TerminalCommand, TerminalExportKind, TerminalExportToken};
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
    workspace: Option<(u64, bool)>,
}
struct CloseReview { id: u64, scope: CloseScope, snapshot: CloseSnapshot }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Select(Panel), OpenNavigation, ReturnNavigation{revision:u64}, Previous, Next, Refresh,
    DiagnosticRefresh(u64), DiagnosticCancel(u64), HistoryCaptureRead(u64), PreferencesCaptureRead(u64), PreferencesCaptureApply(u64), OperationsRead { revision: u64, panel: Panel }, ModelInventoryRead(u64), CatalogPage { revision: u64, next: bool },
    #[cfg(feature="manual-pty")]
    ManualPty { revision:u64, command:ManualPtyCommand },
    ServiceReview { panel:Panel, revision:u64, command:ServiceReviewCommand },
    GitCapture { revision: u64, command: GitCaptureCommand },
    WorkspaceView { revision: u64, command: WorkspaceCommand },
    ToggleFolder(usize),
    ExplorerFilter { revision:u64, filter:ExplorerFilter },
    ExplorerClear { revision:u64 },
    ExplorerEdge { revision:u64, start:usize, last:bool },
    ExplorerOpen { revision:u64,start:usize,node:ExplorerNode },
    ExplorerContentOpen { revision:u64,start:usize,index:usize },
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
    OpenReplace(SourceToken),
    ReviewConflict(ConflictToken),
    CancelConflict(ConflictToken),
    ResolveConflict { token:ConflictToken, choice:ConflictChoice },
    ApplyReplacement { token:SourceToken, generation:u64, search:u64, selected:usize, all:bool },
    SetSplit(SplitAxis),
    Split { generation: u64, command: SplitCommand },
    SetLocale(Locale), SetTheme(Theme), SaveSession,
    Notifications { revision:u64, command:NotificationCommand },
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
    ReviewChatReuse(ChatReuseToken), ConfirmChatReuse(ChatReuseToken), CancelChatReuse(ChatReuseToken),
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
        let end = if self.panel == Panel::Source || self.rows.first().is_some_and(|r|r.code.is_some()) {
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
    diagnostic: diagnostic_queue::DiagnosticQueue,
    service_review: service_review::View,
    #[cfg(feature="manual-pty")]
    manual_pty: manual_pty::View,
    git_capture: git_capture::GitCapture,
    workspace_view: workspace_view::WorkspaceView,
    display: Display,
    expanded: [bool; FOLDER_COUNT],
    explorer_start: usize,
    explorer_result_start:usize,
    explorer_revision:u64,
    explorer_draft:String,
    explorer_plan:Option<Arc<ExplorerPlan>>,
    explorer_landing:Option<(explorer::ContentHit,String)>,
    source: Source,
    tabs: Tabs,
    notice: Option<Notice>,
    notifications: notifications::Inbox,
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
    chat_reuse_generation:u64,
    chat_reuse_review:Option<ChatReuseToken>,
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
    terminal_line_input:Option<String>,
    terminal_line_focus:Option<usize>,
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
        Ok(Self { root, diagnostic: diagnostic_queue::DiagnosticQueue::default(), service_review: service_review::View::default(), #[cfg(feature="manual-pty")] manual_pty: manual_pty::View::default(), git_capture: git_capture::GitCapture::default(), workspace_view: workspace_view::WorkspaceView::default(), display: Display::empty(Panel::Overview, 0), expanded: [false; FOLDER_COUNT], explorer_start: 0, explorer_result_start:0, explorer_revision:0, explorer_draft:String::new(), explorer_plan:None, explorer_landing:None, source: Source::Large, tabs: Tabs::default(), notice: None, notifications:notifications::Inbox::default(), split: None, split_page: None, split_generation: 0, preferences: Preferences::default(), diff: None, diff_generation: 0, diff_mode: DiffMode::Unified, diff_view: None, diff_focus: None, diff_context_collapsed: false, chat: None, chat_generation: 0, chat_mode: ChatMode::Rendered, chat_review: None, chat_scope: ChatScope::All, chat_draft: String::new(), chat_review_generation: 0, chat_review_failed: false, chat_selection:ChatSelection::default(), chat_reuse_generation:0, chat_reuse_review:None, composer: Composer::default(), settings: Settings::default(), studio: Studio::default(), context_generation:0, visual:VisualState::default(), agents:AgentState::default(), library:LibraryState::default(), navigation_origin:None, models:ModelsState::default(), jobs:JobsState::default(), cluster:ClusterState::default(), performance:PerformanceState::default(), security:SecurityState::default(), providers:ProvidersState::default(), browser:BrowserState::default(), audit:AuditState::default(), visual_lines:Vec::new(), terminal_index: None, terminal_recording: TerminalRecording::Main, terminal_generation: 0, terminal_view: None, terminal_search: None, terminal_search_generation: 0, terminal_search_failed: false, history_pending: None, terminal_draft: String::new(), terminal_line_input:None, terminal_line_focus:None, terminal_selection: None, terminal_extend: false, terminal_selection_revision:0, source_indexes: Vec::new(), background_reads: false, reads: ReadQueue::default(), pointer_drag: None, composition: None, session: None, session_status: Text::SessionDisabled, layout: LayoutPrefs::default(), layout_tools: false, viewport_width: 1200, window_size: None, windows: WindowLease::first(), window_notice: None, close_revision: 0, close_review: None })
    }

    pub fn display(&self) -> &Display { &self.display }
    /// A manual observation, separate from the synthetic rows and never a live connection.
    #[cfg(feature="manual-pty")]
    pub fn manual_pty_visible(&self)->bool{self.manual_pty.visible(self.display.panel)}
    #[cfg(feature="manual-pty")]
    pub fn manual_pty_controls(&self)->Vec<ControlSpec>{let mut controls=self.manual_pty.controls(self.display.panel);for c in &mut controls{if c.action.is_some_and(|a|!self.mapped_action_allowed(a)||matches!(a,Action::ManualPty{command,..} if self.manual_pty.is_mapped()&&command.requires_scope()&&(self.workspace_view.busy()||self.git_capture.busy()))){c.action=None;}}controls}
    #[cfg(feature="manual-pty")]
    pub fn manual_pty_lines(&self)->Vec<String>{self.manual_pty.lines(self.display.panel,self.locale())}
    #[cfg(feature="manual-pty")]
    pub fn manual_pty_draft(&self)->Option<&str>{self.manual_pty.draft(self.display.panel)}
    #[cfg(feature="manual-pty")]
    pub fn manual_pty_key(&mut self,key:Key<'_>)->bool{if !self.mapped_scope_current(){return false;}self.manual_pty.key(self.display.panel,key)}
    pub fn diagnostic_visible(&self)->bool { self.diagnostic.visible(self.display.panel)||self.service_review.visible(self.display.panel)||self.active_scope_delay().is_some() }
    pub fn diagnostic_lines(&self) -> Vec<String> {
        let mut lines=self.diagnostic.lines(self.display.panel,self.locale());
        lines.extend(self.service_review.lines(self.display.panel,self.locale()));
        #[cfg(all(target_os="linux",feature="offline-db"))]
        lines.extend(self.service_review.active_check_lines(self.locale()));
        if self.display.panel==Panel::Chat&&self.service_review.offline_chat_configured()&&self.composer.has_draft(){lines.push(self.text(Text::OfflineChatDraftBlocked).into());}
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.display.panel==Panel::Chat&&!self.service_review.message_confirmation_matches(self.composer.revision(),self.composer.body_text(),self.composer.confirming()){
            lines.push(self.text(Text::OfflineDraftChanged).into());
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if self.service_review.file_binding(self.display.panel).is_some_and(|b|!self.can_activate_file_binding(b)){
            lines.push(self.text(Text::OfflineFilesBlocked).into());
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        if matches!(self.display.panel,Panel::Chat|Panel::Library){
            if let Some(scope)=self.workspace_view.mapped_scope(){
                lines.push(format!("{}: {scope}",self.text(Text::OfflineActiveFileScope)));
                lines.push(self.text(Text::OfflineUnmapBeforeSwitch).into());
                if !self.can_deactivate_file_binding(){lines.push(self.text(Text::OfflineFilesBlocked).into());}
            }
        }
        lines
    }
    pub fn offline_markdown_blocks(&self)->Vec<Block>{self.service_review.markdown_blocks(self.display.panel)}
    pub fn diagnostic_controls(&self) -> Vec<ControlSpec> {
        let mut controls=self.diagnostic.controls_for(self.display.panel);
        controls.extend(self.service_review.controls(self.display.panel));
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            let mapped=self.workspace_view.mapped_scope().is_some();
            controls.extend(self.service_review.active_check_controls(self.display.panel));
            if self.workspace_view.busy()||self.git_capture.busy(){for c in &mut controls{if c.id=="active-files-recheck"{c.action=None;}}}
            for c in &mut controls{if c.action.is_some_and(|a|!self.mapped_action_allowed(a)){c.action=None;}}
            controls.retain(|c|c.id!="offline-deactivate-files"||mapped);
            for control in &mut controls{
                if control.id=="offline-deactivate-files"&&!self.can_deactivate_file_binding(){control.action=None;}
                if let Some(Action::ServiceReview{panel,command,..})=control.action{
                    if (self.composer.has_draft()&&self.service_review.changes_chat_scope(panel,command))||
                        (mapped&&(self.service_review.changes_mapped_scope(panel,command)||matches!(command,ServiceReviewCommand::ReadMappings|ServiceReviewCommand::ApplyMappings|ServiceReviewCommand::SaveMappings|ServiceReviewCommand::RemoveMapping|ServiceReviewCommand::RestrictMapping|ServiceReviewCommand::EditMappings|ServiceReviewCommand::ReviewMappingDraft))){control.action=None;}
                }
            }
            if let Some(binding)=self.service_review.file_binding(self.display.panel){
                if !self.can_activate_file_binding(binding){
                    for control in &mut controls{if matches!(control.id,"offline-activate-files"|"offline-verify-files"){control.action=None;}}
                }
            }
            if self.service_review.reuse_active(self.display.panel){
                let rev=self.composer.revision();
                let available=self.composer_token().is_some()&&!self.composer.confirming();
                if let Some((draft,quote,text))=self.service_review.reuse_plan(){
                    controls.push(self.service_review.reuse_control(self.display.panel,ServiceReviewCommand::ConfirmReuse(draft),Text::OfflineConfirmReuse,"offline-confirm-reuse",available&&draft==rev&&self.composer.reuse_candidate(text,!quote).is_some()));
                    controls.push(self.service_review.reuse_control(self.display.panel,ServiceReviewCommand::DiscardReuse,Text::OfflineDiscardReuse,"offline-discard-reuse",true));
                }else{
                    for (quote,id,label) in [(false,"offline-edit-message",Text::OfflineEditMessage),(true,"offline-quote-message",Text::OfflineQuoteMessage)]{
                        let valid=available&&self.service_review.reuse_candidate(self.display.panel,quote,!self.composer.body_text().is_empty()).is_some_and(|text|self.composer.reuse_candidate(&text,!quote).is_some());
                        controls.push(self.service_review.reuse_control(self.display.panel,ServiceReviewCommand::PrepareReuse{draft:rev,quote},label,id,valid));
                    }
                }
            }
            if let Some(control)=self.service_review.draft_control(self.display.panel,self.composer.revision(),self.composer.body_text(),self.composer.confirming()||self.composer_token().is_none()){
                controls.push(control);
            }
            if !self.service_review.message_confirmation_matches(self.composer.revision(),self.composer.body_text(),self.composer.confirming()||self.composer_token().is_none()){
                for control in &mut controls{if control.id=="offline-write-confirm"{control.action=None;}}
            }
        }
        controls
    }
    pub fn workspace_active(&self) -> bool { self.display.panel == Panel::Explorer && self.workspace_view.active() }
    pub fn workspace_controls(&self) -> Vec<ControlSpec> {
        if self.display.panel != Panel::Explorer{return Vec::new();}let mut controls=self.workspace_view.controls();for c in &mut controls{if c.action.is_some_and(|a|!self.mapped_action_allowed(a)){c.action=None;}}controls
    }
    pub fn workspace_tabs(&self)->Vec<WorkspaceTabView>{
        if self.workspace_active(){self.workspace_view.tabs()}else{Vec::new()}
    }
    pub fn secondary_caption(&self)->String{
        if self.workspace_active()&&self.workspace_view.pinned_display().is_some(){self.workspace_view.pinned_caption(self.locale())}
        else{self.text(Text::PinnedPreview).into()}
    }
    pub fn workspace_summary(&self) -> Vec<String> {
        if self.workspace_active() { self.workspace_view.summary(self.locale()) } else { Vec::new() }
    }
    pub fn workspace_draft_token(&self) -> Option<u64> {
        if self.workspace_active() { self.workspace_view.draft_token() } else { None }
    }
    pub fn workspace_draft_hint(&self)->Text{self.workspace_view.draft_hint()}
    pub fn workspace_draft_input(&self) -> String {
        if self.workspace_draft_token().is_none(){return String::new();}
        self.workspace_view.draft_input()
    }
    pub fn workspace_draft_selection(&self, revision:u64) -> Option<String> {
        if self.workspace_draft_token()!=Some(revision){return None;}
        self.workspace_view.draft_selection(revision)
    }
    pub fn workspace_draft_key(&mut self, revision:u64, key:Key<'_>) -> bool {
        if self.workspace_draft_token()!=Some(revision)||(!self.mapped_action_allowed(Action::WorkspaceView{revision,command:WorkspaceCommand::SubmitGlobalSearch})&&key==Key::Enter&&self.workspace_view.draft_enter_reads_disk()){return false;}
        let locale=self.locale();self.workspace_view.draft_key(revision,key,locale)
    }
    pub fn workspace_ready(&self) -> bool { self.workspace_view.ready() }
    pub fn take_workspace(&mut self) -> Option<WorkspaceRequest> {
        let request=self.workspace_view.take()?;
        #[cfg(all(target_os="linux",feature="offline-db"))]
        let request={let mut r=request;if self.workspace_view.mapped_scope().is_some(){r.bind_scope(self.service_review.operation_scope());}r};
        Some(request)
    }
    pub fn complete_workspace(&mut self, completion: WorkspaceCompletion) -> bool {
        let was_write=self.workspace_view.mutation_in_flight();
        let locale = self.locale();
        let accepted=self.workspace_view.complete(completion, locale);
        if accepted{if let Some(kind)=self.workspace_view.completion_notice(was_write){self.notify(Panel::Explorer,kind);}}
        accepted
    }
    pub fn workspace_start_failed(&mut self, revision: u64) -> bool {
        let was_write=self.workspace_view.mutation_in_flight();
        let locale = self.locale();
        let accepted=self.workspace_view.start_failed(revision, locale);
        if accepted{if let Some(kind)=self.workspace_view.completion_notice(was_write){self.notify(Panel::Explorer,kind);}}
        accepted
    }
    /// Native shells arm a one-shot timer only while a mapping is active.
    pub fn active_scope_delay(&self)->Option<std::time::Duration>{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            #[cfg(feature="manual-pty")]
            if self.manual_pty.scope_pending(){return Some(std::time::Duration::from_millis(250));}
            self.service_review.active_check_delay()
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {None}
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn reconcile_active_scope(&mut self)->bool{
        if !self.service_review.mapped_revoked(){return false;}
        #[cfg(feature="manual-pty")]
        let changed=self.manual_pty.revoke_project();
        #[cfg(not(feature="manual-pty"))]
        let changed=false;
        if !self.can_deactivate_file_binding(){return changed;}
        if !self.workspace_view.unmap_files(){return changed;}
        #[cfg(feature="manual-pty")]
        if !self.manual_pty.unmap_project(){return true;}
        if !self.git_capture.unmap_project(){return true;}
        self.service_review.forget_active_files();self.update_display(self.display.panel,0,true);true
    }
    pub fn active_scope_tick(&mut self)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            let busy=self.workspace_view.mutation_in_flight()||self.git_capture.mutation_in_flight()||self.service_review.database_write_in_flight();
            #[cfg(feature="manual-pty")]
            let pty_pending=self.manual_pty.scope_pending();
            #[cfg(not(feature="manual-pty"))]
            let pty_pending=false;
            #[cfg(feature="manual-pty")]
            let terminal_changed={let current=self.service_review.mapped_current();self.manual_pty.poll_scope_action(self.display.panel,current&&!busy)};
            #[cfg(not(feature="manual-pty"))]
            let terminal_changed=false;
            let (changed,notice)=self.service_review.active_check_tick(self.display.panel,!busy&&!pty_pending&&!self.workspace_view.busy()&&!self.git_capture.busy());
            if notice.is_some(){self.notify(self.display.panel,notifications::Kind::ServiceReviewFailed);}
            #[cfg(feature="manual-pty")]
            let stopped=if self.service_review.active_scope_requires_stop(){self.manual_pty.suspend_expired_project()}else{false};
            #[cfg(not(feature="manual-pty"))]
            let stopped=false;
            let reconciled=if !busy{self.reconcile_active_scope()}else{false};
            changed||stopped||reconciled||terminal_changed
        }
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {false}
    }
    fn mapped_scope_current(&self)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.workspace_view.mapped_scope().is_none()||self.service_review.mapped_current()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {true}
    }
    fn mapped_action_allowed(&self,action:Action)->bool{
        #[cfg(feature="manual-pty")]
        if self.manual_pty.scope_pending(){
            match action{
                Action::WorkspaceView{command,..} if command.needs_fresh_scope()=>return false,
                Action::GitCapture{command,..} if !matches!(command,GitCaptureCommand::Close|GitCaptureCommand::Cancel|GitCaptureCommand::DiscardCommit|GitCaptureCommand::DiscardIndex|GitCaptureCommand::DiscardSwitch|GitCaptureCommand::BranchBack|GitCaptureCommand::DiffBack)=>return false,
                Action::ServiceReview{command:ServiceReviewCommand::RecheckActiveFiles,..}=>return false,
                _=>{}
            }
        }
        if self.mapped_scope_current(){return true;}
        match action{
            Action::WorkspaceView{command,..}=>!command.needs_fresh_scope(),
            Action::GitCapture{command,..}=>matches!(command,GitCaptureCommand::Close|GitCaptureCommand::Cancel|GitCaptureCommand::DiscardCommit|GitCaptureCommand::DiscardIndex|GitCaptureCommand::DiscardSwitch|GitCaptureCommand::BranchBack|GitCaptureCommand::DiffBack),
            #[cfg(feature="manual-pty")]
            Action::ManualPty{command,..}=>matches!(command,ManualPtyCommand::Refresh|ManualPtyCommand::Close|ManualPtyCommand::Interrupt|ManualPtyCommand::Acknowledge|ManualPtyCommand::Reset),
            _=>true,
        }
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn can_activate_file_binding(&self,binding:&db_review::FileBinding)->bool{
        if self.workspace_view.mapped_scope().is_some()||!self.workspace_view.can_switch_files(binding)||!self.git_capture.can_map_project(&binding.root,&binding.label(),binding.write_lab){return false;}
        #[cfg(feature="manual-pty")]
        if !self.manual_pty.can_map_project(&binding.root,&binding.label(),binding.write_lab){return false;}
        true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    fn can_deactivate_file_binding(&self)->bool{
        if self.service_review.active_check_pending()||!self.workspace_view.can_unmap_files()||!self.git_capture.can_unmap_project(){return false;}
        #[cfg(feature="manual-pty")]
        if !self.manual_pty.can_unmap_project(){return false;}
        true
    }
    fn mapped_terminal_blocks_git(&self)->bool{
        #[cfg(feature="manual-pty")]
        {self.manual_pty.blocks_project_mutation()}
        #[cfg(not(feature="manual-pty"))]
        {false}
    }
    pub fn git_capture_active(&self) -> bool { self.display.panel == Panel::Changes && self.git_capture.active() }
    pub fn git_capture_controls(&self) -> Vec<ControlSpec> {
        if self.display.panel != Panel::Changes{return Vec::new();}
        let mut controls=self.git_capture.controls();
        for c in &mut controls{if c.action.is_some_and(|a|!self.mapped_action_allowed(a)){c.action=None;}}
        if !self.workspace_view.can_change_worktree(){for c in &mut controls{if matches!(c.id,"git-branch-prepare"|"git-ff-prepare"|"git-branch-confirm"){c.action=None;}}}
        if self.mapped_terminal_blocks_git(){for c in &mut controls{if matches!(c.id,"git-branch-prepare"|"git-ff-prepare"|"git-branch-confirm"|"git-stage"|"git-unstage"|"git-index-confirm"|"git-branch-create"|"git-commit-begin"|"git-commit-review"|"git-commit-confirm"){c.action=None;}}}
        controls
    }
    pub fn git_capture_summary(&self) -> Vec<String> {
        if !self.git_capture_active(){return Vec::new();}
        let mut rows=self.git_capture.summary(self.locale());
        if !self.workspace_view.can_change_worktree(){rows.push(self.locale().text(Text::GitBranchEditorBlocked).into());}
        if self.mapped_terminal_blocks_git(){rows.push(self.text(Text::PtyGitBlocked).into());}
        rows
    }
    pub fn mapping_input_token(&self)->Option<u64>{self.service_review.mapping_input_token(self.display.panel)}
    pub fn mapping_input(&self)->String{self.service_review.mapping_input(self.display.panel)}
    pub fn mapping_key(&mut self,revision:u64,key:Key<'_>)->bool{self.service_review.mapping_key(self.display.panel,revision,key)}
    pub fn git_commit_token(&self)->Option<u64>{if self.git_capture_active(){self.git_capture.commit_token()}else{None}}
    pub fn git_commit_input(&self)->String{if self.git_commit_token().is_some(){self.git_capture.commit_input()}else{String::new()}}
    pub fn git_commit_key(&mut self,revision:u64,key:Key<'_>)->bool{
        if self.git_commit_token()!=Some(revision)||(key!=Key::Escape&&!self.mapped_scope_current())||(key==Key::Enter&&self.mapped_terminal_blocks_git()){return false;}
        let locale=self.locale();self.git_capture.commit_key(revision,key,locale)
    }
    pub fn git_capture_ready(&self) -> bool { self.git_capture.ready() }
    pub fn take_git_capture(&mut self) -> Option<GitCaptureRequest> {
        let request=self.git_capture.take()?;
        #[cfg(all(target_os="linux",feature="offline-db"))]
        let request={let mut r=request;if self.workspace_view.mapped_scope().is_some(){r.bind_scope(self.service_review.operation_scope());}r};
        Some(request)
    }
    pub fn complete_git_capture(&mut self, completion: GitCaptureCompletion) -> bool {
        let locale = self.locale();
        let accepted=self.git_capture.complete(completion, locale);
        if accepted&&self.git_capture.failed(){self.notify(Panel::Changes,notifications::Kind::GitReadFailed);}
        accepted
    }
    pub fn git_capture_start_failed(&mut self, revision: u64) -> bool {
        let locale = self.locale();
        let accepted=self.git_capture.start_failed(revision, locale);
        if accepted&&self.git_capture.failed(){self.notify(Panel::Changes,notifications::Kind::GitReadFailed);}
        accepted
    }
    pub fn diagnostic_ready(&self) -> bool { self.diagnostic.ready() }
    pub fn take_diagnostic(&mut self) -> Option<DiagnosticRequest> { self.diagnostic.take() }
    pub fn complete_diagnostic(&mut self, result: DiagnosticCompletion) -> bool {
        let accepted=self.diagnostic.complete(result);
        if accepted&&self.diagnostic.failed(){self.notify(self.diagnostic.origin(),notifications::Kind::DiagnosticFailed);}
        accepted
    }
    pub fn diagnostic_start_failed(&mut self, revision: u64) -> bool {
        let accepted=self.diagnostic.start_failed(revision);
        if accepted&&self.diagnostic.failed(){self.notify(self.diagnostic.origin(),notifications::Kind::DiagnosticFailed);}
        accepted
    }
    /// A derived page for native rendering only; original rows and page offsets remain authoritative.
    pub fn presentation_display(&self) -> &Display {
        match self.display.panel {
            Panel::Explorer if self.workspace_active() => self.workspace_view.display(),
            Panel::Changes if self.git_capture_active() => self.git_capture.display(),
            Panel::Changes => self.diff_view.as_ref().unwrap_or(&self.display),
            Panel::Terminal => self.terminal_view.as_ref().unwrap_or(&self.display),
            _ => &self.display,
        }
    }
    pub fn preferences(&self) -> Preferences { self.preferences }
    pub fn locale(&self) -> Locale { self.preferences.locale }
    pub fn palette(&self) -> Palette { self.preferences.theme.palette() }
    pub fn text(&self, key: Text) -> &'static str { self.locale().text(key) }
    pub fn localized_notice(&self) -> String {
        self.notice.map_or_else(String::new, |notice| notice.render(self.locale()))
    }
    /// Returns false for a boundary no-op; errors clear the previous page so
    /// another panel's contents cannot be mistaken for the requested one.
    pub fn dispatch(&mut self, action: Action) -> bool {
        if let Action::Notifications{revision,command}=action{
            // Presentation-only: no navigation, pointer/composition changes or I/O.
            return self.notifications.apply(revision,command);
        }
        let before=self.failed_pages();
        let changed=self.dispatch_inner(action);
        if changed{self.observe_failed_pages(before);}
        changed
    }
    fn dispatch_inner(&mut self, action: Action) -> bool {
         self.pointer_end();
        self.composition_cancel();
        if (self.workspace_view.mutation_in_flight()||self.git_capture.mutation_in_flight()) && !matches!(action,Action::SetLocale(_)|Action::SetTheme(_)){return false;}
        if self.service_review.database_write_in_flight()&&!matches!(action,Action::SetLocale(_)|Action::SetTheme(_)|Action::ServiceReview{command:ServiceReviewCommand::PollWrite,..}){return false;}
        if self.git_capture_active() && matches!(action, Action::Previous | Action::Next | Action::Refresh | Action::SetDiffMode(_)) { return false; }
        if self.workspace_active() && matches!(action, Action::Previous | Action::Next | Action::Refresh | Action::ToggleFolder(_) | Action::OpenFile { .. } | Action::ExplorerFilter { .. } | Action::ExplorerClear { .. } | Action::ExplorerEdge { .. } | Action::ExplorerOpen { .. } | Action::ExplorerContentOpen { .. }) { return false; }
        if !self.mapped_action_allowed(action){return false;}
        let (panel, start) = match action {
            Action::Notifications{..}=>return false,
            Action::ServiceReview{panel,revision,command}=>{
                if panel!=self.display.panel{return false;}
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if matches!(command,ServiceReviewCommand::RecheckActiveFiles|ServiceReviewCommand::PollActiveFiles){
                    if command==ServiceReviewCommand::RecheckActiveFiles&&(self.workspace_view.busy()||self.git_capture.busy()){return false;}
                    let (changed,notice)=self.service_review.apply_active_check(panel,revision,command);
                    if changed{let _=self.reconcile_active_scope();}
                    if notice.is_some(){self.notify(panel,notifications::Kind::ServiceReviewFailed);}
                    return changed;
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if (self.composer.has_draft()&&self.service_review.changes_chat_scope(panel,command))||(self.workspace_view.mapped_scope().is_some()&&(self.service_review.changes_mapped_scope(panel,command)||matches!(command,ServiceReviewCommand::ReadMappings|ServiceReviewCommand::ApplyMappings|ServiceReviewCommand::SaveMappings|ServiceReviewCommand::RemoveMapping|ServiceReviewCommand::RestrictMapping|ServiceReviewCommand::EditMappings|ServiceReviewCommand::ReviewMappingDraft))){return false;}
                #[cfg(all(target_os="linux",feature="offline-db"))]
                let before_chat=self.service_review.selected_chat_id();
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if command==ServiceReviewCommand::DeactivateFiles{
                    if !self.can_deactivate_file_binding()||!self.service_review.deactivate_files(panel,revision){return false;}
                    if !self.workspace_view.unmap_files(){return false;}
                    #[cfg(feature="manual-pty")]
                    if !self.manual_pty.unmap_project(){return false;}
                    return self.git_capture.unmap_project();
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if command==ServiceReviewCommand::VerifyFiles{
                    let Some(binding)=self.service_review.file_binding(panel)else{return false;};
                    if !self.can_activate_file_binding(binding){return false;}
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if command==ServiceReviewCommand::ActivateFiles{
                    let Some(binding)=self.service_review.file_binding(panel)else{return false;};
                    if !self.can_activate_file_binding(binding){return false;}
                    let Some(binding)=self.service_review.activate_files(panel,revision)else{return false;};
                    let root=binding.root.clone();let scope=binding.label();let write=binding.write_lab;
                    if !self.workspace_view.activate_files(binding,self.preferences.locale){return false;}
                    #[cfg(feature="manual-pty")]
                    if !self.manual_pty.map_project(root.clone(),scope.clone(),write){return false;}
                    self.git_capture.map_project(root,scope,write);
                    self.update_display(Panel::Explorer,0,true);return true;
                }
                if command==ServiceReviewCommand::ApplyAppearance{
                    let Some((theme,locale))=self.service_review.take_appearance(panel,revision)else{return false;};
                    if let Some(theme)=theme{let _=self.dispatch_inner(Action::SetTheme(theme));}
                    if let Some(locale)=locale{let _=self.dispatch_inner(Action::SetLocale(locale));}
                    return true;
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if let ServiceReviewCommand::PrepareReuse{draft,quote}=command{
                    if self.composer_token().is_none()||self.composer.revision()!=draft||self.composer.confirming(){return false;}
                    let nonempty=!self.composer.body_text().is_empty();
                    let Some(text)=self.service_review.reuse_candidate(panel,quote,nonempty)else{return false;};
                    if self.composer.reuse_candidate(&text,!quote).is_none(){return false;}
                    return self.service_review.prepare_reuse(panel,revision,draft,quote,text,nonempty);
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if let ServiceReviewCommand::ConfirmReuse(draft)=command{
                    if self.composer_token().is_none()||self.composer.revision()!=draft||self.composer.confirming(){return false;}
                    let Some((planned,quote,text))=self.service_review.reuse_plan()else{return false;};
                    if planned!=draft||self.composer.reuse_candidate(text,!quote).is_none(){return false;}
                    let Some((quote,text))=self.service_review.take_reuse(panel,revision,draft)else{return false;};
                    return self.composer.reuse(&text,!quote);
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if command==ServiceReviewCommand::ConfirmWrite&&!self.service_review.message_confirmation_matches(self.composer.revision(),self.composer.body_text(),self.composer.confirming()||self.composer_token().is_none()){
                    return false;
                }
                #[cfg(all(target_os="linux",feature="offline-db"))]
                let (changed,notice)=if let ServiceReviewCommand::PrepareMessage(draft_revision)=command{
                    if self.composer_token().is_none()||self.composer.revision()!=draft_revision{return false;}
                    self.service_review.prepare_message(panel,revision,draft_revision,self.composer.body_text(),self.composer.confirming())
                }else{self.service_review.apply(panel,revision,command)};
                #[cfg(not(all(target_os="linux",feature="offline-db")))]
                let (changed,notice)=self.service_review.apply(panel,revision,command);
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if let Some(saved)=self.service_review.take_saved_draft(){let _=self.composer.clear_saved(saved);}
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if before_chat!=self.service_review.selected_chat_id(){self.composer.reset_chat_scope();}
                if let Some(n)=notice{self.notify(panel,match n{
                    service_review::Notice::Failed=>notifications::Kind::ServiceReviewFailed,
                    service_review::Notice::MetadataChanged=>notifications::Kind::ServiceMetadataChanged,
                });}
                return changed;
            }
            Action::WorkspaceView { revision, command } => {
                if self.display.panel != Panel::Explorer { return false; }
                let locale = self.locale();
                if !self.workspace_view.apply(revision, command, locale) { return false; }
                if command == WorkspaceCommand::Close { self.update_display(Panel::Explorer, self.explorer_return_start(), true); }
                return true;
            }
            Action::GitCapture { revision, command } => {
                if self.display.panel != Panel::Changes { return false; }
                let locale = self.locale();
                if matches!(command,GitCaptureCommand::PrepareSwitch|GitCaptureCommand::PrepareFastForward|GitCaptureCommand::ConfirmSwitch)&&!self.workspace_view.can_change_worktree(){return false;}
                if self.mapped_terminal_blocks_git()&&matches!(command,GitCaptureCommand::PrepareSwitch|GitCaptureCommand::PrepareFastForward|GitCaptureCommand::ConfirmSwitch|GitCaptureCommand::PrepareStage|GitCaptureCommand::PrepareUnstage|GitCaptureCommand::ConfirmIndex|GitCaptureCommand::BeginBranch|GitCaptureCommand::BeginCommit|GitCaptureCommand::ReviewCommit|GitCaptureCommand::ConfirmCommit){return false;}
                if !self.git_capture.apply(revision, command, locale) { return false; }
                if command==GitCaptureCommand::ConfirmSwitch{self.workspace_view.leave();}
                if command == GitCaptureCommand::Close { self.update_display(Panel::Changes, 0, true); }
                return true;
            }
            Action::DiagnosticRefresh(_) | Action::DiagnosticCancel(_) | Action::HistoryCaptureRead(_) | Action::PreferencesCaptureRead(_) | Action::OperationsRead { .. } | Action::ModelInventoryRead(_) | Action::CatalogPage { .. } => {
                return self.diagnostic.apply_on(self.display.panel,action);
            }
            #[cfg(feature="manual-pty")]
            Action::ManualPty{revision,command}=>{
                #[cfg(all(target_os="linux",feature="offline-db"))]
                if self.manual_pty.is_mapped()&&command.requires_scope(){
                    if self.workspace_view.busy()||self.git_capture.busy(){return false;}
                    let Some(scope)=self.service_review.operation_scope()else{return false;};
                    return self.manual_pty.apply_scoped(self.display.panel,revision,command,scope);
                }
                return self.manual_pty.apply(self.display.panel,revision,command);
            },
            Action::PreferencesCaptureApply(revision) => {
                let Some((theme, locale)) = self.diagnostic.take_appearance(self.display.panel, revision) else { return false; };
                if let Some(theme) = theme { let _ = self.dispatch_inner(Action::SetTheme(theme)); }
                if let Some(locale) = locale { let _ = self.dispatch_inner(Action::SetLocale(locale)); }
                return true;
            }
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
                return self.dispatch_inner(Action::Select(origin));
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
                    return self.dispatch_inner(Action::Select(panel));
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
                    .is_some_and(|action|self.dispatch_inner(action));
            }
            Action::Studio { revision,command } => return self.apply_studio(revision,command),
            Action::Settings { revision,command } => return self.apply_settings(revision,command),
            Action::Compose { token,command } => return self.apply_compose(token,command),
            Action::ReviewChatReuse(token)=>return self.begin_chat_reuse(token),
            Action::ConfirmChatReuse(token)=>return self.confirm_chat_reuse(token),
            Action::CancelChatReuse(token)=>return self.cancel_chat_reuse(token),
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
                if !self.chat_selection.apply(command,&self.display.rows){return false;}
                self.chat_reuse_review=None;
                return true;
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
                self.diagnostic.invalidate_appearance_action();
                self.service_review.invalidate_appearance();
                self.preferences.locale = locale;
                self.git_capture.rebuild(locale);
                self.workspace_view.rebuild(locale);
                self.rebuild_diff_view();
                self.observe_settings_change(); self.observe_studio_change(); self.observe_context_change(); self.observe_visual_change(); self.observe_agents_change(); self.observe_library_change(); self.observe_audit_change(); self.observe_models_change(); self.observe_jobs_change(); self.observe_cluster_change(); self.observe_performance_change(); self.observe_security_change(); self.observe_providers_change(); self.observe_browser_change();
                return true;
            }
            Action::SetTheme(theme) => {
                if self.preferences.theme == theme { return false; }
                self.diagnostic.invalidate_appearance_action();
                self.service_review.invalidate_appearance();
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
            Action::OpenReplace(token)=>{
                if self.open_replace_action()!=Some(action){return false;}
                return self.keyboard_input(token,Key::Replace);
            }
            Action::ApplyReplacement{all,..}=>return self.apply_replacement_action(action,all),
            Action::ReviewConflict(token)=>{
                if self.conflict_review_action()!=Some(action){return false;}
                let Some(tab)=self.tabs.get_mut(self.source)else{return false;};
                if !tab.begin_conflict_review(token){return false;}
                self.close_review=None;return true;
            }
            Action::CancelConflict(token)=>{
                if self.conflict_cancel_action()!=Some(action){return false;}
                let Some(tab)=self.tabs.get_mut(self.source)else{return false;};
                if tab.conflict_token()!=Some(token){return false;}
                tab.cancel_conflict_review();return true;
            }
            Action::ResolveConflict{token,choice}=>{
                if self.conflict_resolve_action(choice)!=Some(action){return false;}
                let Some(tab)=self.tabs.get_mut(self.source)else{return false;};
                if let Err(error)=tab.resolve_conflict(token,choice){
                    self.set_notice(Notice::EditRejected(error));return true;
                }
                self.close_review=None;
                (Panel::Source,0)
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
                        self.set_notice(Notice::DirtyClose);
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
                        self.set_notice(Notice::EditRejected(error));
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
            Action::ExplorerContentOpen { revision,start,index }=>{
                if !self.visible_action(action) || self.display.loading || self.display.start!=start{return false;}
                let Some(plan)=self.explorer_plan.as_ref().filter(|p|p.revision==revision)else{return false;};
                let Some(hit)=plan.hit(index).cloned()else{return false;};
                if !self.tabs.can_open(hit.source){self.set_notice(Notice::TabLimit);return true;}
                let query=plan.query.clone();
                self.source=hit.source;
                self.explorer_landing=Some((hit,query));
                (Panel::Source,self.tabs.get(self.source).map_or(0,|t|t.start))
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
                        if !self.tabs.can_open(source){self.set_notice(Notice::TabLimit);return true;}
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
                    self.set_notice(Notice::TabLimit);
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
        self.diagnostic.navigate(self.display.panel,panel);
        self.service_review.navigate(self.display.panel,panel);
        #[cfg(feature="manual-pty")]
        self.manual_pty.navigate(self.display.panel,panel);
        if self.display.panel == Panel::Changes && panel != Panel::Changes { self.git_capture.leave(); }
        if self.display.panel == Panel::Explorer && panel != Panel::Explorer { self.workspace_view.leave(); }
        // Any physical page change or refresh supersedes a pending search.
        // Accepted results clear their pending key before requesting a page.
        self.cancel_history_search();
        self.tabs.cancel_replace_except(if panel==Panel::Source && !refresh{Some(self.source)}else{None});
        if refresh{self.close_review=None;}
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
        if panel != Panel::Chat || refresh { self.chat_selection.reset();self.clear_chat_review(); self.composer.dismiss_transient();self.chat_reuse_review=None; }
        else if start!=self.display.start {self.chat_selection.reset();self.chat_reuse_review=None;}
        self.diff_view = None;
        self.terminal_view = None;
        if panel != Panel::Terminal || refresh { self.clear_terminal_state(); }
        else {
            if start != self.display.start && !self.terminal_extend { self.reset_terminal_selection(); }
            if self.terminal_line_focus.is_some_and(|row|row/PAGE_SIZE*PAGE_SIZE!=start){self.terminal_line_focus=None;}
            if start!=self.display.start{self.terminal_line_input=None;}
        }
        if panel != Panel::Changes || refresh {
            self.diff_focus = None;
            self.diff_context_collapsed = false;
        }
        if panel!=Panel::Source || refresh || self.explorer_landing.as_ref().is_some_and(|(h,_)|h.source!=self.source){
            self.explorer_landing=None;
        }
        if panel==Panel::Explorer && refresh && self.explorer_filter()==ExplorerFilter::Content{
            let Some(revision)=self.explorer_revision.checked_add(1)else{
                self.reads.cancel();self.display=Display::empty(panel,0);self.display.error=Some("revision exhausted".into());return;
            };
            let query=self.explorer_plan.as_ref().map_or("",|p|p.query.as_str());
            if let Ok(plan)=ExplorerPlan::build(query,ExplorerFilter::Content,revision){
                self.explorer_revision=revision;
                self.explorer_plan=Some(Arc::new(plan.with_buffers(self.tabs.content_snapshots())));
                start=0;
            }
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
        if panel==Panel::Chat&&self.service_review.offline_chat_configured(){
            // Offline history has its own verified rows and controls. Do not load
            // or display fixture messages, even if the fixture file is available.
            self.reads.cancel();self.chat=None;self.diff=None;self.terminal_index=None;
            self.display=Display::empty(Panel::Chat,0);return;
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
        let ready=ready.and_then(|()|{
            if panel==Panel::Explorer{
                if let Some(plan)=self.explorer_plan.as_mut(){
                    if plan.filter==ExplorerFilter::Content && plan.content.is_none(){Arc::make_mut(plan).resolve(&self.root,None)?;}
                }
            }
            if panel==Panel::Source{start=self.consume_explorer_landing(start);}
            Ok(())
        });
        if panel==Panel::Source && ready.is_err(){self.explorer_landing=None;}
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
        let (rows, has_more) = match &tab.content {
            Content::Text(buffer) => {
                let count=buffer.line_count();
                if start>=count{return Err(invalid("editor page outside buffer"));}
                let token=tab.token();
                let collapsed=if interactive{tab.collapsed.as_slice()}else{&[]};
                let end=start.saturating_add(PAGE_SIZE).min(count);
                let mut rows=Vec::with_capacity(end-start);
                for index in start..end{
                    let line=index+1;
                    if tab.syntax.hiding(collapsed,line){continue;}
                    let (offset,value)=buffer.visible_line(line).ok_or_else(||invalid("missing indexed editor line"))?;
                    let mut row=plain_row(index,value.to_owned())?;
                    let matches=if interactive{
                        tab.search.as_ref().map_or_else(Vec::new,|search|{
                            let first=search.matches.partition_point(|m|m.line<line);
                            search.matches[first..].iter().take_while(|m|m.line==line)
                                .map(|m|offset+m.start..offset+m.end).collect()
                        })
                    }else{Vec::new()};
                    let mut code=tab.syntax.line(line,offset,value,interactive.then_some(tab.selection),&matches,collapsed);
                    if !interactive{code.fold_end=None;}
                    if interactive{
                        let marker=if tab.selected_line==Some(line){"▶ "}else if !matches.is_empty(){"· "}else{"  "};
                        row.text=format!("{marker}{}",row.text);
                        row.action=Some(Action::GoToLine{token,line});
                        if code.fold_end.is_some(){
                            row.fold_action=Some(Action::ToggleFold{token,line,collapsed:code.collapsed});
                        }
                    }
                    row.code=Some(code);
                    rows.push(row);
                }
                let more=if interactive{tab.adjacent_visible_page(start,true).is_some()}else{end<count};
                (rows,more)
            }
            Content::Unsupported=>(Vec::new(),false),
            Content::Paged=>return source_disk_page(&self.root,source,start,None),
        };
        Ok(Display { panel: Panel::Source, start, rows: std::sync::Arc::new(rows), has_more, error: None, source_name: Some(source.name()), loading: false })
    }


}

/// Require an explicit directory argument. Do not silently use a real project.
fn parse_model_args(mut args:impl Iterator<Item=std::ffi::OsString>)->io::Result<(PathBuf,Option<PathBuf>,Option<u8>)>{
    let root=PathBuf::from(args.next().ok_or_else(||invalid("usage: <binary> <generated-fixture-directory> [--session-dir <existing-directory> [--session-slot <0..31>]] [--workspace-view <absolute-root> <absolute-control-dir> [--workspace-write-lab]] [--git-status-capture <file>] [--catalog-capture <chats-file> <workspaces-file> <projects-file> <workspace-id>] [--history-capture <messages-file> <chat-id> <after-sequence>] [--preferences-capture <theme-file> <language-file> <scope-kind> <scope-id>] [--operations-capture <model-list> <model-usage> <policy> <job-summary> <job-list>] [--model-store-view <absolute-existing-store-root>] [--human-pty-lab <absolute-executable> <sha256> <absolute-cwd> | --project-human-pty-lab <absolute-executable> <sha256> (manual-pty feature)] [--service-review <absolute-manifest-or--> <absolute-provider-review-or-->] [--planning-review <absolute-context-or-dash> <absolute-agents-or-dash>] [--project-git|--project-git-write-lab <absolute-trusted-git>] [--project-files|--project-files-write-lab <workspace-id> <project-id-or--> <absolute-root> <absolute-control-dir> ... | --project-files-config|--project-files-config-write-lab|--project-files-config-edit-lab <absolute-private-file>] [--offline-db|--offline-db-write-lab <absolute-instance-dir> <workspace-id> <chat-id> <after-sequence> (Linux offline-db feature)] [--diagnostic-dir <private-directory> [--diagnostic-replay <run-id> <client-id>]]"))?);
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
    model_from_startup_args(std::env::args_os().skip(1).collect())
}
fn model_from_startup_args(args: Vec<std::ffi::OsString>) -> io::Result<Model> {
    let (args, replay_scope) = diagnostic_view::split_replay_args(args)?;
    let (args, diagnostic_dir) = diagnostic_view::split_startup_args(args)?;
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let (args, offline_db) = db_review::split_startup_args(args)?;
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let mapping_file=args.windows(2).find(|a|a[0]=="--project-files-config"||a[0]=="--project-files-config-write-lab"||a[0]=="--project-files-config-edit-lab").map(|a|PathBuf::from(&a[1]));
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let mapping_write_lab=args.iter().any(|a|a=="--project-files-config-write-lab");
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let mapping_edit_lab=args.iter().any(|a|a=="--project-files-config-edit-lab");
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let (args, file_bindings) = db_review::split_file_bindings(args)?;
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let (args, project_git) = git_capture::split_project_git(args)?;
    let (args, planning_review) = service_review::split_planning_args(args)?;
    let (args, service_review) = service_review::split_startup_args(args)?;
    #[cfg(feature="manual-pty")]
    let (args, pty_config) = manual_pty::split_startup_args(args)?;
    let (args, inventory) = model_inventory::split_startup_args(args)?;
    let (args, operations) = operations_capture::split_startup_args(args)?;
    let (args, preferences_capture) = preferences_capture::split_startup_args(args)?;
    let (args, history) = history_capture::split_startup_args(args)?;
    let (args, catalog) = catalog_capture::split_startup_args(args)?;
    let (args, git_capture_file) = git_capture::split_startup_args(args)?;
    let (args, workspace_config) = workspace_view::split_startup_args(args)?;
    #[cfg(all(target_os="linux",feature="offline-db"))]
    if (!file_bindings.is_empty()||mapping_file.is_some())&&(offline_db.is_none()||workspace_config.is_some()){return Err(invalid("project files require offline-db and cannot be combined with standalone workspace-view"));}
    #[cfg(all(target_os="linux",feature="offline-db",feature="manual-pty"))]
    if pty_config.as_ref().is_some_and(|c|c.mapped())&&file_bindings.is_empty()&&mapping_file.is_none(){return Err(invalid("project PTY requires explicit project file mappings"));}
    #[cfg(all(feature="manual-pty",not(all(target_os="linux",feature="offline-db"))))]
    if pty_config.as_ref().is_some_and(|c|c.mapped()){return Err(invalid("project PTY requires Linux offline-db"));}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    if project_git.is_some()&&((file_bindings.is_empty()&&mapping_file.is_none())||git_capture_file.is_some()){return Err(invalid("project Git requires explicit project files and cannot be combined with Git capture"));}
    let (root,dir,slot)=parse_model_args(args.into_iter())?;
    #[cfg(all(target_os="linux",feature="offline-db"))]
    if let Some(config)=offline_db.as_ref(){db_review::validate_binding_isolation(&file_bindings,config.path(),&root,dir.as_deref())?;}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    let mapping_source=match (mapping_file,offline_db.as_ref()){
        (Some(path),Some(config))=>Some(db_review::MappingSource{path,instance:std::fs::canonicalize(config.path())?,fixtures:std::fs::canonicalize(&root)?,session:dir.as_deref().map(std::fs::canonicalize).transpose()?}),
        _=>None,
    };
    let mut model=Model::new(root)?;
    if let Some(dir)=dir{
        model.enable_background_reads();
        model.attach_session_slot(&dir,slot)?;
    }
    if let Some(capture) = catalog { model.diagnostic.configure_catalog(capture); }
    if let Some(capture) = history { model.diagnostic.configure_history(capture); }
    if let Some(capture) = preferences_capture { model.diagnostic.configure_preferences(capture); }
    if let Some(capture) = operations { model.diagnostic.configure_operations(capture); }
    if let Some(request) = inventory { model.diagnostic.configure_inventory(request); }
    if let Some(config)=service_review{model.service_review.configure(config);}
    if let Some(config)=planning_review{model.service_review.configure_planning(config);}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    if let Some(config)=offline_db{model.service_review.configure_db(config);model.service_review.configure_files(file_bindings);if let Some(source)=mapping_source{model.service_review.configure_mapping_source(source);if mapping_write_lab{model.service_review.enable_mapping_write_lab();}if mapping_edit_lab{model.service_review.enable_mapping_edit_lab();}}}
    #[cfg(feature="manual-pty")]
    if let Some(config)=pty_config{model.manual_pty.configure(config);}
    if let Some(dir) = diagnostic_dir {
        model.diagnostic.configure(dir);
        if let Some(scope) = replay_scope { model.diagnostic.configure_replay(scope); }
    }
    if let Some(file) = git_capture_file { model.git_capture.configure(file); }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    if let Some((binary,write))=project_git{model.git_capture.configure_project_git(binary,write);}
    if let Some((root, control, write)) = workspace_config {
        model.workspace_view.configure(root, control);
        if write {model.workspace_view.enable_write_lab();}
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
#[path = "model_tests.rs"]
mod tests;

#[cfg(test)]
mod integrated_startup_tests {
    use super::*;
    use std::ffi::OsString;
    #[test]
    fn all_review_sources_configure_passively_in_documented_order() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        std::fs::write(root.join("COMPLETE.txt"), "synthetic-fixtures-v1\n")?;
        let mut args = vec![root.as_os_str().to_owned()];
        args.extend(["--catalog-capture","unused-chats","unused-workspaces","unused-projects","w",
            "--history-capture","unused-history","chat","0",
            "--preferences-capture","unused-theme","unused-language","global","global",
            "--operations-capture","unused-models","unused-usage","unused-policy","unused-summary","unused-jobs",
            "--model-store-view"].into_iter().map(OsString::from));
        args.push(root.join("missing-store").into_os_string());
        #[cfg(feature="manual-pty")]
        args.extend([OsString::from("--human-pty-lab"), root.join("missing.exe").into_os_string(),
            OsString::from("a".repeat(64)),root.join("missing-cwd").into_os_string()]);
        args.extend([OsString::from("--service-review"),root.join("manifest").into_os_string(),root.join("provider").into_os_string(),
            OsString::from("--planning-review"),root.join("context").into_os_string(),root.join("agents").into_os_string(),
            OsString::from("--diagnostic-dir"),root.join("missing-ipc").into_os_string(),
            OsString::from("--diagnostic-replay"),OsString::from("run"),OsString::from("client")]);
        let mut model=model_from_startup_args(args)?;
        for panel in [Panel::Chat,Panel::Library,Panel::Settings,Panel::Models,Panel::Providers,
            Panel::Jobs,Panel::Cluster,Panel::Studio,Panel::Context,Panel::Agents,Panel::Audit] {
            assert!(model.dispatch(Action::Select(panel)));
            assert!(model.diagnostic_visible());
            assert!(!model.diagnostic_ready());
            assert!(!model.diagnostic_controls().is_empty());
        }
        #[cfg(feature="manual-pty")]
        {
            assert!(model.dispatch(Action::Select(Panel::Terminal)));
            assert!(model.manual_pty_visible());
            assert!(model.manual_pty_draft().is_none());
        }
        assert!(!root.join("missing-store").exists());
        assert!(!root.join("missing-ipc").exists());
        assert!(!root.join("manifest").exists());
        Ok(())
    }
    #[test]
    fn duplicate_or_out_of_order_review_flags_rejected_before_io() -> io::Result<()> {
        let dir=tempfile::tempdir()?;
        let p=dir.path().join("missing-root").into_os_string();
        let file=dir.path().join("missing").into_os_string();
        let review=OsString::from("--service-review");
        let plan=OsString::from("--planning-review");
        let dash=OsString::from("-");
        for args in [
            vec![p.clone(),review.clone(),file.clone(),dash.clone(),review.clone(),file.clone(),dash.clone()],
            vec![p.clone(),plan,file.clone(),dash.clone(),review,file,dash],
        ] {
            let Err(error)=model_from_startup_args(args) else{panic!("invalid args accepted");};
            assert_eq!(error.kind(),io::ErrorKind::InvalidInput);
        }
        assert!(!dir.path().join("missing-root").exists());
        Ok(())
    }
}
