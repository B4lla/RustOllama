//! Explicit offline lab catalog metadata captures. Never authority, a live database,
//! or a source of actionable workspace/chat identifiers.
use crate::{Locale, Panel};
use std::{ffi::OsString, fs::{self, File, Metadata}, io::{self, Read}, path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering}};

const MAX_ROWS: usize = 16; // existing lab-list-* command page size
const MAX_BYTES: usize = 8192;
const PAGE: usize = 4;

#[derive(Clone)]
pub(crate) struct CatalogCapture {
    chats: PathBuf, workspaces: PathBuf, projects: PathBuf, workspace: String,
}
#[derive(Clone)]
pub(crate) enum CatalogRequest {
    Chats(PathBuf),
    History(crate::history_capture::HistoryCapture),
    Preferences(crate::preferences_capture::Capture),
    Operations(crate::operations_capture::Request),
    ModelInventory(crate::model_inventory::Request),
    Library { workspaces: PathBuf, projects: PathBuf, workspace: String },
}
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Failure { Io, UnsafeFile, Changed, Limit, Invalid, Cancelled, Busy }
#[derive(Clone, Copy)]
enum Kind<'a> { Chats, Workspaces, Projects(&'a str) }
#[derive(Debug, PartialEq, Eq)]
enum Row {
    Chat { id: String, created_ms: u64 },
    Workspace { id: String, retired: bool },
    Project { id: String, workspace: String, retired: bool },
}
impl Row {
    fn id(&self) -> &str {
        match self { Self::Chat { id, .. } | Self::Workspace { id, .. } | Self::Project { id, .. } => id }
    }
}
pub(crate) struct Snapshot { rows: Vec<Row>, chats: usize, workspaces: usize, projects: usize, scope: Option<String>, history: Option<crate::history_capture::Snapshot>, preferences: Option<crate::preferences_capture::Snapshot>, operations: Option<crate::operations_capture::Snapshot>, inventory: Option<crate::model_inventory::Snapshot> }

pub(crate) fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 &&
        id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
pub(crate) fn split_startup_args(mut args: Vec<OsString>) -> io::Result<(Vec<OsString>, Option<CatalogCapture>)> {
    let positions: Vec<_> = args.iter().enumerate()
        .filter_map(|(i, a)| (a == "--catalog-capture").then_some(i)).collect();
    if positions.is_empty() { return Ok((args, None)); }
    let i = positions[0];
    let invalid = || io::Error::new(io::ErrorKind::InvalidInput,
        "--catalog-capture requires chat, workspace, project files and workspace ID before optional diagnostics");
    if positions.len() != 1 || i == 0 || i.checked_add(5) != Some(args.len()) { return Err(invalid()); }
    let tail = args.split_off(i);
    let [_, chats, workspaces, projects, workspace] = tail.as_slice() else { return Err(invalid()); };
    let path = |value: &OsString| -> io::Result<PathBuf> {
        if value.is_empty() || value.to_string_lossy().starts_with("--") { return Err(invalid()); }
        Ok(PathBuf::from(value))
    };
    let workspace = workspace.to_str().filter(|id| valid_id(id)).ok_or_else(invalid)?.to_owned();
    Ok((args, Some(CatalogCapture { chats: path(chats)?, workspaces: path(workspaces)?,
        projects: path(projects)?, workspace })))
}
pub(crate) fn supports(panel: Panel) -> bool { matches!(panel, Panel::Chat | Panel::Library) }
impl CatalogCapture {
    pub(crate) fn request(&self, panel: Panel) -> Option<CatalogRequest> {
        match panel {
            Panel::Chat => Some(CatalogRequest::Chats(self.chats.clone())),
            Panel::Library => Some(CatalogRequest::Library {
                workspaces: self.workspaces.clone(), projects: self.projects.clone(), workspace: self.workspace.clone(),
            }),
            _ => None,
        }
    }
}

fn field<'a>(token: &'a str, prefix: &str) -> Result<&'a str, Failure> {
    token.strip_prefix(prefix).filter(|v| !v.is_empty()).ok_or(Failure::Invalid)
}
fn id(token: &str, prefix: &str) -> Result<String, Failure> {
    let value = field(token, prefix)?;
    if !valid_id(value) { return Err(Failure::Invalid); }
    Ok(value.to_owned())
}
fn retired(token: &str) -> Result<bool, Failure> {
    match field(token, "retired=")? { "true" => Ok(true), "false" => Ok(false), _ => Err(Failure::Invalid) }
}
fn timestamp(token: &str) -> Result<u64, Failure> {
    let value = field(token, "created_ms=")?;
    if value.len() > 19 || !value.bytes().all(|b| b.is_ascii_digit()) { return Err(Failure::Invalid); }
    value.parse::<u64>().ok().filter(|&n| n <= i64::MAX as u64).ok_or(Failure::Invalid)
}
fn parse(raw: &[u8], kind: Kind<'_>) -> Result<Vec<Row>, Failure> {
    if raw.len() > MAX_BYTES { return Err(Failure::Limit); }
    if !raw.is_empty() && !raw.ends_with(b"\n") { return Err(Failure::Invalid); }
    let text = std::str::from_utf8(raw).map_err(|_| Failure::Invalid)?;
    let mut rows: Vec<Row> = Vec::new();
    for line in text.lines() {
        if rows.len() == MAX_ROWS { return Err(Failure::Limit); }
        // Exact existing CLI output, no bodies, escape sequences, extra fields or shell parsing.
        let fields: Vec<_> = line.split(' ').collect();
        let row = match (kind, fields.as_slice()) {
            (Kind::Chats, [chat, created]) => Row::Chat { id: id(chat, "chat=")?, created_ms: timestamp(created)? },
            (Kind::Workspaces, [workspace, flag]) => Row::Workspace { id: id(workspace, "workspace=")?, retired: retired(flag)? },
            (Kind::Projects(scope), [project, workspace, flag]) => {
                let workspace = id(workspace, "workspace=")?;
                if workspace != scope { return Err(Failure::Invalid); }
                Row::Project { id: id(project, "project=")?, workspace, retired: retired(flag)? }
            }
            _ => return Err(Failure::Invalid),
        };
        // CLI keyset pagination emits strictly ascending opaque ASCII IDs.
        if rows.last().is_some_and(|last| last.id() >= row.id()) { return Err(Failure::Invalid); }
        rows.push(row);
    }
    Ok(rows)
}

fn regular(meta: &Metadata) -> bool {
    if !meta.file_type().is_file() { return false; }
    #[cfg(windows)] {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 { return false; }
    }
    true
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    if !regular(a) || !regular(b) || a.len() != b.len() { return false; }
    if !matches!((a.modified(), b.modified()), (Ok(x), Ok(y)) if x == y) { return false; }
    #[cfg(unix)] {
        use std::os::unix::fs::MetadataExt;
        if (a.dev(), a.ino(), a.ctime(), a.ctime_nsec()) != (b.dev(), b.ino(), b.ctime(), b.ctime_nsec()) { return false; }
    }
    true
}
pub(crate) fn check(flag: &AtomicBool) -> Result<(), Failure> {
    if flag.load(Ordering::Acquire) { Err(Failure::Cancelled) } else { Ok(()) }
}
pub(crate) fn read_bytes(path: &Path, max_bytes: usize, flag: &AtomicBool) -> Result<Vec<u8>, Failure> {
    check(flag)?;
    let before = fs::symlink_metadata(path).map_err(|_| Failure::Io)?;
    if !regular(&before) { return Err(Failure::UnsafeFile); }
    if before.len() > max_bytes as u64 { return Err(Failure::Limit); }
    let mut file = File::open(path).map_err(|_| Failure::Io)?;
    if !same(&before, &file.metadata().map_err(|_| Failure::Io)?) { return Err(Failure::Changed); }
    let mut bytes = Vec::new();
    let mut buf = [0; 1024];
    loop {
        check(flag)?;
        let n = file.read(&mut buf).map_err(|_| Failure::Io)?;
        if n == 0 { break; }
        if n > max_bytes.saturating_sub(bytes.len()) { return Err(Failure::Limit); }
        bytes.extend_from_slice(&buf[..n]);
    }
    if bytes.len() as u64 != before.len()
        || !same(&before, &file.metadata().map_err(|_| Failure::Io)?)
        || !same(&before, &fs::symlink_metadata(path).map_err(|_| Failure::Io)?) { return Err(Failure::Changed); }
    check(flag)?;
    Ok(bytes)
}
fn read(path: &Path, kind: Kind<'_>, flag: &AtomicBool) -> Result<Vec<Row>, Failure> {
    parse(&read_bytes(path, MAX_BYTES, flag)?, kind)
}
impl CatalogRequest {
    pub(crate) fn run(self, flag: &AtomicBool) -> Result<Snapshot, Failure> {
        let snapshot = match self {
            Self::History(capture) => Snapshot { rows: Vec::new(), chats: 0, workspaces: 0, projects: 0, scope: None,
                history: Some(capture.run(flag)?), preferences: None, operations: None, inventory: None },
            Self::Preferences(capture) => Snapshot { rows: Vec::new(), chats: 0, workspaces: 0, projects: 0, scope: None,
                history: None, preferences: Some(capture.run(flag)?), operations: None, inventory: None },
            Self::Operations(request) => Snapshot { rows: Vec::new(), chats: 0, workspaces: 0, projects: 0, scope: None,
                history: None, preferences: None, operations: Some(request.run(flag)?), inventory: None },
            Self::ModelInventory(request) => Snapshot { rows: Vec::new(), chats: 0, workspaces: 0, projects: 0, scope: None,
                history: None, preferences: None, operations: None, inventory: Some(request.run(flag)?) },
            Self::Chats(path) => {
                let rows = read(&path, Kind::Chats, flag)?;
                Snapshot { chats: rows.len(), rows, workspaces: 0, projects: 0, scope: None, history: None, preferences: None, operations: None, inventory: None }
            }
            Self::Library { workspaces, projects, workspace } => {
                let mut rows = read(&workspaces, Kind::Workspaces, flag)?;
                let count = rows.len();
                let projects = read(&projects, Kind::Projects(&workspace), flag)?;
                let project_count = projects.len();
                rows.extend(projects);
                Snapshot { rows, chats: 0, workspaces: count, projects: project_count, scope: Some(workspace), history: None, preferences: None, operations: None, inventory: None }
            }
        };
        check(flag)?;
        Ok(snapshot)
    }
}
fn tr(locale: Locale, en: &'static str, es: &'static str) -> &'static str {
    match locale { Locale::En => en, Locale::Es => es }
}
pub(crate) fn failure_text(locale: Locale, failure: Failure) -> &'static str {
    match failure {
        Failure::Io => tr(locale, "Capture I/O failed", "Fallo de E/S de la captura"),
        Failure::UnsafeFile => tr(locale, "Expected regular capture file", "Se requiere un archivo de captura regular"),
        Failure::Changed => tr(locale, "Capture changed during read", "La captura cambió durante la lectura"),
        Failure::Limit => tr(locale, "Capture exceeds page or byte limit", "La captura excede los límites de página o bytes"),
        Failure::Invalid => tr(locale, "Invalid catalog capture", "Captura de catálogo inválida"),
        Failure::Cancelled => tr(locale, "Capture cancelled", "Captura cancelada"),
        Failure::Busy => tr(locale, "Store busy; retry explicitly", "Almacén ocupado; reintenta explícitamente"),
    }
}
pub(crate) fn header(locale: Locale) -> &'static str {
    tr(locale, "Offline catalog capture · unverified origin", "Captura offline de catálogo · origen no verificado")
}
impl Snapshot {
    pub(crate) fn appearance(&self) -> Option<(Option<crate::Theme>, Option<Locale>)> {
        self.preferences.as_ref()?.appearance()
    }
    pub(crate) fn next(&self, start: usize) -> Option<usize> {
        if let Some(history) = &self.history { return history.next(start); }
        if let Some(operations) = &self.operations { return operations.next(start); }
        if let Some(inventory) = &self.inventory { return inventory.next(start); }
        start.checked_add(PAGE).filter(|&n| n < self.rows.len())
    }
    pub(crate) fn previous(&self, start: usize) -> Option<usize> {
        if let Some(history) = &self.history { return history.previous(start); }
        if let Some(operations) = &self.operations { return operations.previous(start); }
        if let Some(inventory) = &self.inventory { return inventory.previous(start); }
        (start >= PAGE && start < self.rows.len() && start % PAGE == 0).then(|| start - PAGE)
    }
    pub(crate) fn lines(&self, locale: Locale, start: usize) -> Vec<String> {
        if let Some(history) = &self.history { return history.lines(locale, start); }
        if let Some(preferences) = &self.preferences { return preferences.lines(locale); }
        if let Some(operations) = &self.operations { return operations.lines(locale, start); }
        if let Some(inventory) = &self.inventory { return inventory.lines(locale, start); }
        let mut lines = vec![header(locale).into()];
        if let Some(scope) = &self.scope {
            lines.push(format!("{}: {}; {}: {}; {}: {scope}", tr(locale, "Captured workspaces", "Espacios capturados"),
                self.workspaces, tr(locale, "Captured projects", "Proyectos capturados"), self.projects,
                tr(locale, "Project scope", "Ámbito de proyectos")));
        } else {
            lines.push(format!("{}: {}", tr(locale, "Captured conversations", "Conversaciones capturadas"), self.chats));
        }
        let end = start.saturating_add(PAGE).min(self.rows.len());
        let shown = self.rows.get(start..end).unwrap_or_default();
        if shown.is_empty() { lines.push(tr(locale, "No records in supplied capture.", "Sin registros en la captura aportada.").into()); }
        else {
            lines.push(format!("{} {}–{} / {}", tr(locale, "Capture rows", "Filas de captura"), start+1, end, self.rows.len()));
            for row in shown {
                let flag = |retired: bool| if retired { tr(locale, "retired", "retirado") } else { tr(locale, "not retired", "no retirado") };
                lines.push(match row {
                    Row::Chat { id, created_ms } => format!("{} {id} · {} {created_ms}", tr(locale, "Conversation", "Conversación"), tr(locale, "Created (Unix ms)", "Creación (Unix ms)")),
                    Row::Workspace { id, retired } => format!("{} {id} · {}", tr(locale, "Workspace", "Espacio"), flag(*retired)),
                    Row::Project { id, workspace, retired } => format!("{} {id} · {} {workspace} · {}", tr(locale, "Project", "Proyecto"), tr(locale, "Workspace", "Espacio"), flag(*retired)),
                });
            }
        }
        lines.push(tr(locale, "Not live, complete or authenticated; no opening, mutation or transcript access.",
            "No es en vivo, completo ni autenticado; sin apertura, cambios ni acceso a mensajes.").into());
        lines
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_cli_records_and_crlf_are_supported() {
        assert_eq!(parse(b"chat=c-1 created_ms=0\r\nchat=c_2 created_ms=12\n", Kind::Chats).map(|r| r.len()), Ok(2));
        assert_eq!(parse(b"workspace=w retired=false\n", Kind::Workspaces).map(|r| r.len()), Ok(1));
        assert_eq!(parse(b"project=p workspace=w retired=true\n", Kind::Projects("w")).map(|r| r.len()), Ok(1));
        assert_eq!(parse(b"", Kind::Chats).map(|r| r.len()), Ok(0));
    }
    #[test]
    fn rejects_wrong_scope_extra_fields_controls_duplicates_and_unsorted_rows() {
        for raw in [b"chat=c created_ms=1 body=secret\n".as_slice(), b"chat=c created_ms=1", b"chat=c created_ms=-1\n",
            b"chat=c created_ms=9223372036854775808\n", b"chat=c\x1b created_ms=1\n",
            b"chat=c created_ms=1\nchat=c created_ms=2\n", b"chat=z created_ms=1\nchat=a created_ms=2\n", b"\xff\n"] {
            assert_eq!(parse(raw, Kind::Chats), Err(Failure::Invalid));
        }
        assert_eq!(parse(b"project=p workspace=other retired=false\n", Kind::Projects("w")), Err(Failure::Invalid));
        assert_eq!(parse(b"workspace=w retired=1\n", Kind::Workspaces), Err(Failure::Invalid));
    }
    #[test]
    fn bounds_rows_bytes_and_id_length() {
        let lines = (0..17).map(|n| format!("chat=c{n:02} created_ms=0\n")).collect::<String>();
        assert_eq!(parse(lines.as_bytes(), Kind::Chats), Err(Failure::Limit));
        assert_eq!(parse(&vec![b'x'; MAX_BYTES+1], Kind::Chats), Err(Failure::Limit));
        let long = format!("chat={} created_ms=0\n", "a".repeat(129));
        assert_eq!(parse(long.as_bytes(), Kind::Chats), Err(Failure::Invalid));
    }
    #[test]
    fn args_require_explicit_paths_and_bounded_scope() -> io::Result<()> {
        let args = |values: &[&str]| values.iter().map(OsString::from).collect();
        let (rest, scope) = split_startup_args(args(&["fixtures", "--catalog-capture", "c", "w", "p", "w1"]))?;
        assert_eq!(rest, vec![OsString::from("fixtures")]);
        let Some(scope) = scope else { panic!("missing scope"); };
        assert!(scope.request(Panel::Chat).is_some());
        assert!(scope.request(Panel::Library).is_some());
        assert!(scope.request(Panel::Audit).is_none());
        assert!(split_startup_args(args(&["fixtures", "--catalog-capture", "c", "w", "p", "../w"])).is_err());
        assert!(split_startup_args(args(&["fixtures", "--catalog-capture", "c", "w", "p"])).is_err());
        Ok(())
    }
    #[test]
    fn reads_only_requested_files_and_pages_without_implying_inventory() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let chats = dir.path().join("chats");
        fs::write(&chats, (0..6).map(|n| format!("chat=c{n} created_ms=0\n")).collect::<String>())?;
        let flag = AtomicBool::new(false);
        let snapshot = CatalogRequest::Chats(chats).run(&flag).map_err(|_| io::Error::other("capture failed"))?;
        assert_eq!(snapshot.next(0), Some(4));
        assert_eq!(snapshot.previous(4), Some(0));
        assert_eq!(snapshot.next(4), None);
        let first = snapshot.lines(Locale::En, 0).join(" ");
        let second = snapshot.lines(Locale::Es, 4).join(" ");
        assert!(first.contains("c0")); assert!(!first.contains("c4")); assert!(second.contains("c5"));
        assert!(first.contains("Not live, complete or authenticated"));
        Ok(())
    }
    #[test]
    fn library_rejects_partial_or_wrong_scope_and_cancel_precedes_io() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let w = dir.path().join("w"); let p = dir.path().join("p");
        fs::write(&w, "workspace=w retired=false\n")?;
        fs::write(&p, "project=p workspace=wrong retired=false\n")?;
        let request = CatalogRequest::Library { workspaces: w, projects: p.clone(), workspace: "w".into() };
        let flag = AtomicBool::new(false);
        assert!(matches!(request.clone().run(&flag), Err(Failure::Invalid)));
        fs::write(&p, "project=p workspace=w retired=false\n")?;
        let snapshot = request.clone().run(&flag).map_err(|_| io::Error::other("capture failed"))?;
        assert!(snapshot.lines(Locale::En, 0).join(" ").contains("Captured projects: 1"));
        flag.store(true, Ordering::Release);
        assert!(matches!(request.run(&flag), Err(Failure::Cancelled)));
        Ok(())
    }
    #[cfg(unix)]
    #[test]
    fn refuses_final_symlink() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let real = dir.path().join("real"); let link = dir.path().join("link");
        fs::write(&real, "")?;
        std::os::unix::fs::symlink(real, &link)?;
        assert!(matches!(CatalogRequest::Chats(link).run(&AtomicBool::new(false)), Err(Failure::UnsafeFile)));
        Ok(())
    }
}
