//! Shared presentation tokens and typed bilingual catalog. No toolkit dependency.
use crate::Panel;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Locale { #[default] En, Es }
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Theme { #[default] Light, Dark }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Preferences { pub locale: Locale, pub theme: Theme }

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Text {
    Overview,
    Chat,
    Explorer,
    Source,
    Changes,
    Terminal,
    Workbench,
    Previous,
    Next,
    Refresh,
    LargeFixture,
    Comment,
    Undo,
    Redo,
    Discard,
    FindFixture,
    FindEdit,
    FindConst,
    PreviousMatch,
    NextMatch,
    ClearFind,
    FirstLine,
    LastLine,
    SideBySide,
    Stacked,
    PinActive,
    SwapPanes,
    CloseSplit,
    PinnedPreview,
    Context,
    NotMeasured,
    NoProduct,
    TerminalOnly,
    Offline,
    GpuiTitle,
    FloemTitle,
    Light,
    Dark,
    English,
    Spanish,
    CloseTab,
    LayoutTools, ToggleNavigation, ToggleContext, NavNarrower, NavWider, ContextNarrower, ContextWider, PrimarySmaller, PrimaryLarger, ResetLayout, Navigation, PrimaryPane, NewWindow, WindowFailed,
    SaveSession, SessionDisabled, SessionReady, SessionRestored, SessionPartial,
    SessionSaved, SessionDirty, SessionBusy, SessionFull, SessionFailed,
    OverviewHelp,
    ChatHelp,
    CursorByte, SelectedBytes, KeyboardEditor, KeyboardHint, FoldedLines, LexicalLimited, LoadingPage,
    ChatUser, ChatAssistant, ChatRendered, ChatSource, ChatFirst, ChatLast, ChatTotal, ChatFallback, ChatCopy,
    ExplorerHelp,
    SourceHelp,
    ChangesHelp,
    TerminalHelp,
    Idle,
    Empty,
    More,
    End,
    Rows,
    Retained,
    Unavailable,
    Modified,
    Unmodified,
    LargeReadOnly,
    Unsupported,
    External,
    NotLoaded,
    DirtyClose,
    TabLimit,
    EditRejected,
    Find,
    NoMatches,
    Line,
    Bytes,
    SelectedLine,
    FirstNavigable,
    Hunks,
    ChangeBlocks,
    DiffColumns,
    DiffUnified, DiffSideBySide, DiffFiles, DiffPreviousFile, DiffNextFile, DiffCopyPage, DiffBefore, DiffAfter,
    TerminalMain, TerminalBuild, TerminalTest, TerminalFirst, TerminalLast, TerminalRange, TerminalSelected, TerminalClearSelection, TerminalCopyPage, TerminalCopySelection, TerminalSearchHint,
    PrevBlock,
    NextBlock,
    PrevHunk,
    NextHunk,
}
impl Text {
    pub const fn get(self, locale: Locale) -> &'static str {
        match (self, locale) {
            (Self::DiffUnified, Locale::En) => "Unified",
            (Self::DiffUnified, Locale::Es) => "Unificado",
            (Self::DiffSideBySide, Locale::En) => "Side by side",
            (Self::DiffSideBySide, Locale::Es) => "Lado a lado",
            (Self::DiffFiles, Locale::En) => "Files",
            (Self::DiffFiles, Locale::Es) => "Archivos",
            (Self::DiffPreviousFile, Locale::En) => "Previous file",
            (Self::DiffPreviousFile, Locale::Es) => "Archivo anterior",
            (Self::DiffNextFile, Locale::En) => "Next file",
            (Self::DiffNextFile, Locale::Es) => "Archivo siguiente",
            (Self::DiffCopyPage, Locale::En) => "Copy original page",
            (Self::DiffCopyPage, Locale::Es) => "Copiar página original",
            (Self::DiffBefore, Locale::En) => "Before",
            (Self::DiffBefore, Locale::Es) => "Antes",
            (Self::DiffAfter, Locale::En) => "After",
            (Self::DiffAfter, Locale::Es) => "Después",
            (Self::TerminalMain, Locale::En) => "Main log",
            (Self::TerminalMain, Locale::Es) => "Registro principal",
            (Self::TerminalBuild, Locale::En) => "Build log",
            (Self::TerminalBuild, Locale::Es) => "Registro de compilación",
            (Self::TerminalTest, Locale::En) => "Test log",
            (Self::TerminalTest, Locale::Es) => "Registro de pruebas",
            (Self::TerminalFirst, Locale::En) => "Start of log",
            (Self::TerminalFirst, Locale::Es) => "Inicio del registro",
            (Self::TerminalLast, Locale::En) => "End of log",
            (Self::TerminalLast, Locale::Es) => "Fin del registro",
            (Self::TerminalRange, Locale::En) => "Select range",
            (Self::TerminalRange, Locale::Es) => "Seleccionar rango",
            (Self::TerminalSelected, Locale::En) => "Selected lines",
            (Self::TerminalSelected, Locale::Es) => "Líneas seleccionadas",
            (Self::TerminalClearSelection, Locale::En) => "Clear selection",
            (Self::TerminalClearSelection, Locale::Es) => "Quitar selección",
            (Self::TerminalCopyPage, Locale::En) => "Copy plain page",
            (Self::TerminalCopyPage, Locale::Es) => "Copiar página sin ANSI",
            (Self::TerminalCopySelection, Locale::En) => "Copy selected lines",
            (Self::TerminalCopySelection, Locale::Es) => "Copiar líneas seleccionadas",
            (Self::TerminalSearchHint, Locale::En) => "Type search · Enter to find · Esc to clear",
            (Self::TerminalSearchHint, Locale::Es) => "Escribe búsqueda · Intro para buscar · Esc para limpiar",
            (Self::LoadingPage, Locale::En) => "Loading fixture page…",
            (Self::LoadingPage, Locale::Es) => "Cargando página de prueba…",
            (Self::FoldedLines, Locale::En) => "hidden lines",
            (Self::FoldedLines, Locale::Es) => "líneas ocultas",
            (Self::LexicalLimited, Locale::En) => "Plain syntax fallback",
            (Self::LexicalLimited, Locale::Es) => "Sintaxis sin colorear",
            (Self::CursorByte, Locale::En) => "Cursor byte",
            (Self::CursorByte, Locale::Es) => "Byte del cursor",
            (Self::SelectedBytes, Locale::En) => "Selected bytes",
            (Self::SelectedBytes, Locale::Es) => "Bytes seleccionados",
            (Self::KeyboardEditor, Locale::En) => "Focus keyboard editor",
            (Self::KeyboardEditor, Locale::Es) => "Activar editor por teclado",
            (Self::KeyboardHint, Locale::En) => "Ctrl/Command+F find · +G line · +[ / +] indent · Tab leaves",
            (Self::KeyboardHint, Locale::Es) => "Ctrl/Command+F buscar · +G línea · +[ / +] sangría · Tab sale",
            (Self::ChatUser, Locale::En) => "User",
            (Self::ChatUser, Locale::Es) => "Usuario",
            (Self::ChatAssistant, Locale::En) => "Assistant",
            (Self::ChatAssistant, Locale::Es) => "Asistente",
            (Self::ChatRendered, Locale::En) => "Rendered",
            (Self::ChatRendered, Locale::Es) => "Formateado",
            (Self::ChatSource, Locale::En) => "Source text",
            (Self::ChatSource, Locale::Es) => "Texto original",
            (Self::ChatFirst, Locale::En) => "First page",
            (Self::ChatFirst, Locale::Es) => "Primera página",
            (Self::ChatLast, Locale::En) => "Last page",
            (Self::ChatLast, Locale::Es) => "Última página",
            (Self::ChatTotal, Locale::En) => "Messages",
            (Self::ChatTotal, Locale::Es) => "Mensajes",
            (Self::ChatCopy, Locale::En) => "Copy original",
            (Self::ChatCopy, Locale::Es) => "Copiar original",
            (Self::ChatFallback, Locale::En) => "Source shown: unsupported or oversized formatting",
            (Self::ChatFallback, Locale::Es) => "Texto original: formato no soportado o fuera de límites",
            (Self::Hunks, Locale::En) => "hunks",
            (Self::Hunks, Locale::Es) => "bloques de diff",
            (Self::ChangeBlocks, Locale::En) => "change groups",
            (Self::ChangeBlocks, Locale::Es) => "grupos de cambios",
            (Self::DiffColumns, Locale::En) => "Old / new line",
            (Self::DiffColumns, Locale::Es) => "Línea anterior / nueva",
            (Self::PrevBlock, Locale::En) => "Previous change group",
            (Self::PrevBlock, Locale::Es) => "Grupo anterior",
            (Self::NextBlock, Locale::En) => "Next change group",
            (Self::NextBlock, Locale::Es) => "Grupo siguiente",
            (Self::PrevHunk, Locale::En) => "Previous hunk",
            (Self::PrevHunk, Locale::Es) => "Bloque anterior",
            (Self::NextHunk, Locale::En) => "Next hunk",
            (Self::NextHunk, Locale::Es) => "Bloque siguiente",
            (Self::Overview, Locale::En) => "Overview",
            (Self::Overview, Locale::Es) => "Inicio",
            (Self::Chat, Locale::En) => "Chat",
            (Self::Chat, Locale::Es) => "Chat",
            (Self::Explorer, Locale::En) => "Explorer",
            (Self::Explorer, Locale::Es) => "Explorador",
            (Self::Source, Locale::En) => "Source",
            (Self::Source, Locale::Es) => "Código",
            (Self::Changes, Locale::En) => "Changes",
            (Self::Changes, Locale::Es) => "Cambios",
            (Self::Terminal, Locale::En) => "Terminal",
            (Self::Terminal, Locale::Es) => "Terminal",
            (Self::Workbench, Locale::En) => "Workbench",
            (Self::Workbench, Locale::Es) => "Área de trabajo",
            (Self::Previous, Locale::En) => "Previous",
            (Self::Previous, Locale::Es) => "Anterior",
            (Self::Next, Locale::En) => "Next",
            (Self::Next, Locale::Es) => "Siguiente",
            (Self::Refresh, Locale::En) => "Refresh",
            (Self::Refresh, Locale::Es) => "Actualizar",
            (Self::LargeFixture, Locale::En) => "Large fixture",
            (Self::LargeFixture, Locale::Es) => "Archivo grande",
            (Self::Comment, Locale::En) => "Insert fixture comment",
            (Self::Comment, Locale::Es) => "Insertar comentario de prueba",
            (Self::Undo, Locale::En) => "Undo",
            (Self::Undo, Locale::Es) => "Deshacer",
            (Self::Redo, Locale::En) => "Redo",
            (Self::Redo, Locale::Es) => "Rehacer",
            (Self::Discard, Locale::En) => "Discard edits",
            (Self::Discard, Locale::Es) => "Descartar cambios",
            (Self::FindFixture, Locale::En) => "Find fixture",
            (Self::FindFixture, Locale::Es) => "Buscar fixture",
            (Self::FindEdit, Locale::En) => "Find edit",
            (Self::FindEdit, Locale::Es) => "Buscar edición",
            (Self::FindConst, Locale::En) => "Find const",
            (Self::FindConst, Locale::Es) => "Buscar const",
            (Self::PreviousMatch, Locale::En) => "Previous match",
            (Self::PreviousMatch, Locale::Es) => "Coincidencia anterior",
            (Self::NextMatch, Locale::En) => "Next match",
            (Self::NextMatch, Locale::Es) => "Coincidencia siguiente",
            (Self::ClearFind, Locale::En) => "Clear find",
            (Self::ClearFind, Locale::Es) => "Limpiar búsqueda",
            (Self::FirstLine, Locale::En) => "First line",
            (Self::FirstLine, Locale::Es) => "Primera línea",
            (Self::LastLine, Locale::En) => "Last line",
            (Self::LastLine, Locale::Es) => "Última línea",
            (Self::SideBySide, Locale::En) => "Side by side",
            (Self::SideBySide, Locale::Es) => "Lado a lado",
            (Self::Stacked, Locale::En) => "Stacked",
            (Self::Stacked, Locale::Es) => "Apilados",
            (Self::PinActive, Locale::En) => "Pin active",
            (Self::PinActive, Locale::Es) => "Fijar archivo activo",
            (Self::SwapPanes, Locale::En) => "Swap panes",
            (Self::SwapPanes, Locale::Es) => "Intercambiar paneles",
            (Self::CloseSplit, Locale::En) => "Close split",
            (Self::CloseSplit, Locale::Es) => "Cerrar división",
            (Self::PinnedPreview, Locale::En) => "Pinned preview · read-only",
            (Self::PinnedPreview, Locale::Es) => "Vista fijada · solo lectura",
            (Self::Context, Locale::En) => "Context / fixture",
            (Self::Context, Locale::Es) => "Contexto / datos de prueba",
            (Self::NotMeasured, Locale::En) => "Tokens / GPU / usage: not measured",
            (Self::NotMeasured, Locale::Es) => "Tokens / GPU / uso: sin medir",
            (Self::NoProduct, Locale::En) => "No product actions enabled",
            (Self::NoProduct, Locale::Es) => "Sin acciones de producto habilitadas",
            (Self::TerminalOnly, Locale::En) => "Terminal playback only",
            (Self::TerminalOnly, Locale::Es) => "Solo reproducción de terminal",
            (Self::Offline, Locale::En) => "Offline · memory-only laboratory",
            (Self::Offline, Locale::Es) => "Sin conexión · laboratorio en memoria",
            (Self::GpuiTitle, Locale::En) => "Rust AI · GPUI candidate · synthetic fixtures",
            (Self::GpuiTitle, Locale::Es) => "Rust AI · candidato GPUI · datos sintéticos",
            (Self::FloemTitle, Locale::En) => "Rust AI · Floem candidate · synthetic fixtures",
            (Self::FloemTitle, Locale::Es) => "Rust AI · candidato Floem · datos sintéticos",
            (Self::Light, Locale::En) => "Light",
            (Self::Light, Locale::Es) => "Claro",
            (Self::Dark, Locale::En) => "Dark",
            (Self::Dark, Locale::Es) => "Oscuro",
            (Self::English, Locale::En) => "English",
            (Self::English, Locale::Es) => "Inglés",
            (Self::Spanish, Locale::En) => "Spanish",
            (Self::Spanish, Locale::Es) => "Español",
            (Self::LayoutTools, Locale::En) => "Layout",
            (Self::LayoutTools, Locale::Es) => "Diseño",
            (Self::ToggleNavigation, Locale::En) => "Toggle navigation",
            (Self::ToggleNavigation, Locale::Es) => "Cambiar navegación",
            (Self::ToggleContext, Locale::En) => "Toggle context",
            (Self::ToggleContext, Locale::Es) => "Mostrar/ocultar contexto",
            (Self::NavNarrower, Locale::En) => "Navigation −",
            (Self::NavNarrower, Locale::Es) => "Navegación −",
            (Self::NavWider, Locale::En) => "Navigation +",
            (Self::NavWider, Locale::Es) => "Navegación +",
            (Self::ContextNarrower, Locale::En) => "Context −",
            (Self::ContextNarrower, Locale::Es) => "Contexto −",
            (Self::ContextWider, Locale::En) => "Context +",
            (Self::ContextWider, Locale::Es) => "Contexto +",
            (Self::PrimarySmaller, Locale::En) => "Primary −",
            (Self::PrimarySmaller, Locale::Es) => "Principal −",
            (Self::PrimaryLarger, Locale::En) => "Primary +",
            (Self::PrimaryLarger, Locale::Es) => "Principal +",
            (Self::ResetLayout, Locale::En) => "Reset layout",
            (Self::ResetLayout, Locale::Es) => "Restablecer diseño",
            (Self::Navigation, Locale::En) => "Navigation",
            (Self::Navigation, Locale::Es) => "Navegación",
            (Self::PrimaryPane, Locale::En) => "Primary",
            (Self::PrimaryPane, Locale::Es) => "Principal",
            (Self::NewWindow, Locale::En) => "New window",
            (Self::NewWindow, Locale::Es) => "Nueva ventana",
            (Self::WindowFailed, Locale::En) => "Cannot open another window",
            (Self::WindowFailed, Locale::Es) => "No se pudo abrir otra ventana",
            (Self::SaveSession, Locale::En) => "Save layout",
            (Self::SaveSession, Locale::Es) => "Guardar diseño",
            (Self::SessionDisabled, Locale::En) => "Session storage off",
            (Self::SessionDisabled, Locale::Es) => "Sesiones desactivadas",
            (Self::SessionReady, Locale::En) => "Session storage ready · layout only",
            (Self::SessionReady, Locale::Es) => "Sesión disponible · solo diseño",
            (Self::SessionRestored, Locale::En) => "Layout restored",
            (Self::SessionRestored, Locale::Es) => "Diseño restaurado",
            (Self::SessionPartial, Locale::En) => "Layout partly restored · fixture changed",
            (Self::SessionPartial, Locale::Es) => "Diseño restaurado parcialmente · fixture cambiado",
            (Self::SessionSaved, Locale::En) => "Layout saved · no document contents",
            (Self::SessionSaved, Locale::Es) => "Diseño guardado · sin contenido de documentos",
            (Self::SessionDirty, Locale::En) => "Resolve unsaved edits before saving layout",
            (Self::SessionDirty, Locale::Es) => "Resuelve los cambios sin guardar antes de guardar el diseño",
            (Self::SessionBusy, Locale::En) => "Wait for a ready, error-free page",
            (Self::SessionBusy, Locale::Es) => "Espera a que la página esté disponible y sin errores",
            (Self::SessionFull, Locale::En) => "Checkpoint limit reached · rotate directory manually",
            (Self::SessionFull, Locale::Es) => "Límite de checkpoints · cambia el directorio manualmente",
            (Self::SessionFailed, Locale::En) => "Layout save failed · prior checkpoints kept",
            (Self::SessionFailed, Locale::Es) => "Error al guardar · checkpoints anteriores conservados",
            (Self::CloseTab, Locale::En) => "Close tab",
            (Self::CloseTab, Locale::Es) => "Cerrar pestaña",
            (Self::OverviewHelp, Locale::En) => "No runtime, browser, provider or terminal process is started.",
            (Self::OverviewHelp, Locale::Es) => "No se inicia ningún runtime, navegador, proveedor ni proceso de terminal.",
            (Self::ChatHelp, Locale::En) => "Indexed synthetic JSONL messages; rendered Markdown or source.",
            (Self::ChatHelp, Locale::Es) => "Mensajes JSONL sintéticos indexados; Markdown o texto original.",
            (Self::ExplorerHelp, Locale::En) => "Expandable fixture folders; metadata for the current page only.",
            (Self::ExplorerHelp, Locale::Es) => "Carpetas expandibles; solo metadatos de la página actual.",
            (Self::SourceHelp, Locale::En) => "Fixture source tabs; memory-only edits, no save.",
            (Self::SourceHelp, Locale::Es) => "Pestañas de código de prueba; cambios en memoria, sin guardado.",
            (Self::ChangesHelp, Locale::En) => "Unified diff source; no patch application.",
            (Self::ChangesHelp, Locale::Es) => "Diff unificado; no se aplican parches.",
            (Self::TerminalHelp, Locale::En) => "Recorded ANSI fixture; no PTY or command execution.",
            (Self::TerminalHelp, Locale::Es) => "Registro ANSI de prueba; sin PTY ni ejecución de comandos.",
            (Self::Idle, Locale::En) => "Idle · choose a panel",
            (Self::Idle, Locale::Es) => "En espera · elige un panel",
            (Self::Empty, Locale::En) => "No rows",
            (Self::Empty, Locale::Es) => "Sin filas",
            (Self::More, Locale::En) => "more available",
            (Self::More, Locale::Es) => "más disponibles",
            (Self::End, Locale::En) => "end",
            (Self::End, Locale::Es) => "fin",
            (Self::Rows, Locale::En) => "Rows",
            (Self::Rows, Locale::Es) => "Filas",
            (Self::Retained, Locale::En) => "Rows retained",
            (Self::Retained, Locale::Es) => "Filas retenidas",
            (Self::Unavailable, Locale::En) => "Fixture unavailable",
            (Self::Unavailable, Locale::Es) => "Datos de prueba no disponibles",
            (Self::Modified, Locale::En) => "Modified in memory",
            (Self::Modified, Locale::Es) => "Modificado en memoria",
            (Self::Unmodified, Locale::En) => "Unmodified buffer",
            (Self::Unmodified, Locale::Es) => "Buffer sin modificar",
            (Self::LargeReadOnly, Locale::En) => "Large source · read-only",
            (Self::LargeReadOnly, Locale::Es) => "Archivo grande · solo lectura",
            (Self::Unsupported, Locale::En) => "Unsupported/binary source · preview disabled",
            (Self::Unsupported, Locale::Es) => "Archivo no compatible/binario · vista deshabilitada",
            (Self::External, Locale::En) => "external change; buffer preserved",
            (Self::External, Locale::Es) => "cambio externo; buffer conservado",
            (Self::NotLoaded, Locale::En) => "Source not loaded",
            (Self::NotLoaded, Locale::Es) => "Código no cargado",
            (Self::DirtyClose, Locale::En) => "Undo or explicitly discard edits before closing.",
            (Self::DirtyClose, Locale::Es) => "Deshaz o descarta los cambios antes de cerrar.",
            (Self::TabLimit, Locale::En) => "Tab limit reached; close a clean tab first.",
            (Self::TabLimit, Locale::Es) => "Límite de pestañas; cierra una sin cambios.",
            (Self::EditRejected, Locale::En) => "Edit rejected",
            (Self::EditRejected, Locale::Es) => "Edición rechazada",
            (Self::Find, Locale::En) => "Find",
            (Self::Find, Locale::Es) => "Buscar",
            (Self::NoMatches, Locale::En) => "no matches",
            (Self::NoMatches, Locale::Es) => "sin coincidencias",
            (Self::Line, Locale::En) => "line",
            (Self::Line, Locale::Es) => "línea",
            (Self::Bytes, Locale::En) => "bytes",
            (Self::Bytes, Locale::Es) => "bytes",
            (Self::SelectedLine, Locale::En) => "Selected line",
            (Self::SelectedLine, Locale::Es) => "Línea seleccionada",
            (Self::FirstNavigable, Locale::En) => "first {count} navigable",
            (Self::FirstNavigable, Locale::Es) => "primeras {count} navegables",
        }
    }
}

impl Locale {
    pub const fn text(self, key: Text) -> &'static str { key.get(self) }
    pub const fn panel(self, panel: Panel) -> &'static str {
        self.text(match panel {
            Panel::Overview => Text::Overview, Panel::Chat => Text::Chat,
            Panel::Explorer => Text::Explorer, Panel::Source => Text::Source,
            Panel::Changes => Text::Changes, Panel::Terminal => Text::Terminal,
        })
    }
    pub const fn description(self, panel: Panel) -> &'static str {
        self.text(match panel {
            Panel::Overview => Text::OverviewHelp, Panel::Chat => Text::ChatHelp,
            Panel::Explorer => Text::ExplorerHelp, Panel::Source => Text::SourceHelp,
            Panel::Changes => Text::ChangesHelp, Panel::Terminal => Text::TerminalHelp,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    pub canvas: u32,
    pub surface: u32,
    pub control: u32,
    pub selected: u32,
    pub text: u32,
    pub muted: u32,
    pub disabled: u32,
    pub border: u32,
    pub accent: u32,
    pub danger: u32,
    pub added: u32,
    pub removed: u32,
    pub added_bg: u32,
    pub removed_bg: u32,
    pub terminal_yellow: u32,
}
impl Theme {
    pub const fn palette(self) -> Palette {
        match self {
            Self::Light => Palette {
                canvas: 0xf3f2ef, surface: 0xffffff, control: 0xeae8e5,
                selected: 0xe4d8cf, text: 0x242321, muted: 0x595652,
                disabled: 0x77736f, border: 0xd5d1cb, accent: 0x804632, danger: 0x982e36,
                added: 0x185c32, removed: 0x982e36, added_bg: 0xe7f4e9, removed_bg: 0xfbe9e9, terminal_yellow: 0x795000,
            },
            Self::Dark => Palette {
                canvas: 0x191a1c, surface: 0x222326, control: 0x303236,
                selected: 0x47372f, text: 0xf0efed, muted: 0xb9b7b3,
                disabled: 0x93918e, border: 0x494b50, accent: 0xe7a78c, danger: 0xffa0a5,
                added: 0xa2e6b3, removed: 0xffa0a5, added_bg: 0x213a2b, removed_bg: 0x442b30, terminal_yellow: 0xf5d27a,
            },
        }
    }
}

// Logical pixel units, not OS DPI overrides.
pub const SPACE_SMALL: f32 = 4.;
pub const SPACE: f32 = 8.;
pub const PADDING: f32 = 12.;
pub const NAV_WIDTH: f32 = 150.;
pub const CONTEXT_WIDTH: f32 = 205.;
pub const CONTROL_RADIUS: f32 = 6.;

#[cfg(test)]
mod tests {
    use super::*;
    fn luminance(rgb: u32) -> f64 {
        fn channel(value: u32) -> f64 {
            let v = f64::from(value) / 255.;
            if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
        }
        0.2126 * channel((rgb >> 16) & 255)
            + 0.7152 * channel((rgb >> 8) & 255) + 0.0722 * channel(rgb & 255)
    }
    fn contrast(a: u32, b: u32) -> f64 {
        let (a,b) = (luminance(a), luminance(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }
    #[test]
    fn text_pairs_target_wcag_aa() {
        for theme in [Theme::Light, Theme::Dark] {
            let p = theme.palette();
            for surface in [p.canvas, p.surface, p.control, p.selected] {
                assert!(contrast(p.text, surface) >= 4.5);
            }
            assert!(contrast(p.added, p.added_bg) >= 4.5);
            assert!(contrast(p.removed, p.removed_bg) >= 4.5);
            for foreground in [p.added, p.removed, p.terminal_yellow] {
                assert!(contrast(foreground, p.surface) >= 4.5);
            }
            for surface in [p.canvas, p.surface] {
                for foreground in [p.muted, p.accent, p.danger] {
                    assert!(contrast(foreground, surface) >= 4.5);
                }
            }
        }
    }
    #[test]
    fn catalog_has_nonempty_strings_in_both_languages() {
        for key in [Text::Overview, Text::Chat, Text::Explorer, Text::Source, Text::Changes, Text::Terminal, Text::Workbench, Text::Previous, Text::Next, Text::Refresh, Text::LargeFixture, Text::Comment, Text::Undo, Text::Redo, Text::Discard, Text::FindFixture, Text::FindEdit, Text::FindConst, Text::PreviousMatch, Text::NextMatch, Text::ClearFind, Text::FirstLine, Text::LastLine, Text::SideBySide, Text::Stacked, Text::PinActive, Text::SwapPanes, Text::CloseSplit, Text::PinnedPreview, Text::Context, Text::NotMeasured, Text::NoProduct, Text::TerminalOnly, Text::Offline, Text::GpuiTitle, Text::FloemTitle, Text::Light, Text::Dark, Text::English, Text::Spanish, Text::CloseTab, Text::LayoutTools, Text::ToggleNavigation, Text::ToggleContext, Text::NavNarrower, Text::NavWider, Text::ContextNarrower, Text::ContextWider, Text::PrimarySmaller, Text::PrimaryLarger, Text::ResetLayout, Text::Navigation, Text::PrimaryPane, Text::NewWindow, Text::WindowFailed, Text::OverviewHelp, Text::ChatHelp, Text::CursorByte, Text::SelectedBytes, Text::KeyboardEditor, Text::KeyboardHint, Text::FoldedLines, Text::LexicalLimited, Text::LoadingPage, Text::ChatUser, Text::ChatAssistant, Text::ChatRendered, Text::ChatSource, Text::ChatFirst, Text::ChatLast, Text::ChatTotal, Text::ChatFallback, Text::ChatCopy, Text::ExplorerHelp, Text::SourceHelp, Text::ChangesHelp, Text::TerminalHelp, Text::Idle, Text::Empty, Text::More, Text::End, Text::Rows, Text::Retained, Text::Unavailable, Text::Modified, Text::Unmodified, Text::LargeReadOnly, Text::Unsupported, Text::External, Text::NotLoaded, Text::DirtyClose, Text::TabLimit, Text::EditRejected, Text::Find, Text::NoMatches, Text::Line, Text::Bytes, Text::SelectedLine, Text::FirstNavigable, Text::Hunks, Text::ChangeBlocks, Text::DiffColumns, Text::DiffUnified, Text::DiffSideBySide, Text::DiffFiles, Text::DiffPreviousFile, Text::DiffNextFile, Text::DiffCopyPage, Text::DiffBefore, Text::DiffAfter, Text::TerminalMain, Text::TerminalBuild, Text::TerminalTest, Text::TerminalFirst, Text::TerminalLast, Text::TerminalRange, Text::TerminalSelected, Text::TerminalClearSelection, Text::TerminalCopyPage, Text::TerminalCopySelection, Text::TerminalSearchHint, Text::PrevBlock, Text::NextBlock, Text::PrevHunk, Text::NextHunk] {
            assert!(!key.get(Locale::En).is_empty());
            assert!(!key.get(Locale::Es).is_empty());
        }
        assert_eq!(Locale::Es.panel(Panel::Source), "Código");
        assert_eq!(Preferences::default().locale, Locale::En);
    }
}
