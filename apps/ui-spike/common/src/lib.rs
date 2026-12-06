//! Shared, read-only view model for F00a's two native candidates.
//! Only generated synthetic fixtures are supported. No product DB, IPC or processes.
use std::{
    fs::{self, File},
    io::{self, BufRead, BufReader, Read},
    path::{Path, PathBuf},
};
use ai_performance::{DIFF_LINES, FILE_COUNT, MESSAGE_COUNT, SOURCE_BYTES, TERMINAL_LINES};

pub const PAGE_SIZE: usize = 100;
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LINE_BYTES: usize = 4096;
const MAX_SOURCE_LINES: usize = SOURCE_BYTES; // minimum one byte per physical line

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Panel { Overview, Chat, Explorer, Source, Changes, Terminal }

pub const PANELS: [Panel; 6] = [
    Panel::Overview, Panel::Chat, Panel::Explorer, Panel::Source, Panel::Changes, Panel::Terminal,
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
        }
    }

    pub const fn description(self) -> &'static str {
        match self {
            Self::Overview => "No runtime, browser, provider or terminal process is started.",
            Self::Chat => "Persisted synthetic JSONL messages; Markdown shown as source.",
            Self::Explorer => "Paged fixture file metadata; no recursive eager tree.",
            Self::Source => "Read-only source lines, not an editable buffer.",
            Self::Changes => "Unified diff source; no patch application.",
            Self::Terminal => "Recorded ANSI fixture; no PTY or command execution.",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action { Select(Panel), Previous, Next, Refresh }

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Row {
    pub index: usize,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub panel: Panel,
    pub start: usize,
    pub rows: Vec<Row>,
    pub has_more: bool,
    pub error: Option<String>,
}

impl Display {
    fn empty(panel: Panel, start: usize) -> Self {
        Self { panel, start, rows: Vec::new(), has_more: false, error: None }
    }

    pub fn can_previous(&self) -> bool { self.start != 0 }
    pub fn can_next(&self) -> bool { self.has_more && self.error.is_none() }

    pub fn status(&self) -> String {
        if let Some(error) = &self.error {
            return format!("Fixture unavailable: {error}");
        }
        if self.panel == Panel::Overview { return "Idle · choose a panel".to_owned(); }
        if self.rows.is_empty() { return "No rows".to_owned(); }
        format!("Rows {}–{}{}", self.start + 1, self.start + self.rows.len(),
            if self.has_more { " · more available" } else { " · end" })
    }
}

/// A single current page, no hidden copies of other panels. File I/O is
/// synchronous in the spike, not a production UI-thread design.
pub struct Model {
    root: PathBuf,
    display: Display,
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
        Ok(Self { root, display: Display::empty(Panel::Overview, 0) })
    }

    pub fn display(&self) -> &Display { &self.display }

    /// Returns false for a boundary no-op; errors clear the previous page so
    /// another panel's contents cannot be mistaken for the requested one.
    pub fn dispatch(&mut self, action: Action) -> bool {
        let (panel, start) = match action {
            Action::Select(panel) if panel != self.display.panel => (panel, 0),
            Action::Select(_) => return false,
            Action::Previous if self.display.can_previous() =>
                (self.display.panel, self.display.start.saturating_sub(PAGE_SIZE)),
            Action::Next if self.display.can_next() =>
                (self.display.panel, self.display.start + PAGE_SIZE),
            Action::Refresh => (self.display.panel, self.display.start),
            _ => return false,
        };
        self.display = match self.load(panel, start) {
            Ok(page) => page,
            Err(error) => {
                let mut page = Display::empty(panel, start);
                // Only an error kind is exposed; avoid leaking local paths.
                page.error = Some(format!("{}", error.kind()));
                page
            }
        };
        true
    }

    fn load(&self, panel: Panel, start: usize) -> io::Result<Display> {
        let (rows, has_more) = match panel {
            Panel::Overview => (Vec::new(), false),
            Panel::Explorer => explorer_page(&self.root, start)?,
            Panel::Chat => self.text_page("messages.jsonl", start, MESSAGE_COUNT, message_row)?,
            Panel::Source => self.text_page("large.rs", start, MAX_SOURCE_LINES, plain_row)?,
            Panel::Changes => self.text_page("changes.diff", start, DIFF_LINES + 3, plain_row)?,
            Panel::Terminal => self.text_page("terminal.ansi", start, TERMINAL_LINES, terminal_row)?,
        };
        Ok(Display { panel, start, rows, has_more, error: None })
    }

    fn text_page(&self, name: &str, start: usize, max_rows: usize,
        decode: fn(usize, String) -> io::Result<Row>) -> io::Result<(Vec<Row>, bool)> {
        let file = regular_file(&self.root.join(name), MAX_FILE_BYTES)?;
        read_page(BufReader::new(file.take(MAX_FILE_BYTES + 1)), start, max_rows, decode)
    }
}

/// Require an explicit directory argument. Do not silently use a real project.
pub fn model_from_args() -> io::Result<Model> {
    let mut args = std::env::args_os().skip(1);
    let root = args.next().ok_or_else(|| invalid("usage: <binary> <generated-fixture-directory>"))?;
    if args.next().is_some() { return Err(invalid("expected one fixture directory")); }
    Model::new(PathBuf::from(root))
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
fn read_page(mut reader: impl BufRead, start: usize, max_rows: usize,
    decode: fn(usize, String) -> io::Result<Row>) -> io::Result<(Vec<Row>, bool)> {
    if start >= max_rows { return Err(invalid("page outside fixture bounds")); }
    let mut bytes = Vec::with_capacity(MAX_LINE_BYTES + 1);
    for _ in 0..start {
        if !next_line(&mut reader, &mut bytes)? { return Err(invalid("missing preceding fixture rows")); }
    }
    let mut rows = Vec::with_capacity(PAGE_SIZE);
    for index in start..start.saturating_add(PAGE_SIZE).min(max_rows) {
        if !next_line(&mut reader, &mut bytes)? { return Ok((rows, false)); }
        let line = std::str::from_utf8(&bytes).map_err(|_| invalid("invalid fixture UTF-8"))?;
        rows.push(decode(index, line.to_owned())?);
    }
    let has_more = next_line(&mut reader, &mut bytes)?;
    if has_more && start + rows.len() >= max_rows {
        return Err(invalid("unexpected extra fixture rows"));
    }
    Ok((rows, has_more))
}

fn plain_row(index: usize, text: String) -> io::Result<Row> {
    Ok(Row { index, text: format!("{:05}  {text}", index + 1) })
}

fn message_row(index: usize, line: String) -> io::Result<Row> {
    let data: serde_json::Value = serde_json::from_str(&line).map_err(|_| invalid("invalid message JSON"))?;
    if data["id"].as_u64() != u64::try_from(index).ok() {
        return Err(invalid("unexpected message identity"));
    }
    let role = data["role"].as_str().filter(|v| matches!(*v, "user" | "assistant"))
        .ok_or_else(|| invalid("unknown message role"))?;
    let text = data["text"].as_str().ok_or_else(|| invalid("missing message text"))?;
    Ok(Row { index, text: format!("{role} · {}\n{text}", index + 1) })
}

fn terminal_row(index: usize, line: String) -> io::Result<Row> {
    // v1 fixture has only these two SGR escapes; reject other controls rather
    // than interpreting terminal commands or silently claiming ANSI emulation.
    let text = line.replace("\x1b[32m", "").replace("\x1b[0m", "");
    if text.chars().any(char::is_control) { return Err(invalid("unsupported fixture control")); }
    plain_row(index, text)
}

fn explorer_page(root: &Path, start: usize) -> io::Result<(Vec<Row>, bool)> {
    if start >= FILE_COUNT { return Err(invalid("file page outside fixture bounds")); }
    let tree = root.join("tree");
    regular_dir(&tree)?;
    let end = (start + PAGE_SIZE).min(FILE_COUNT);
    let mut rows = Vec::with_capacity(PAGE_SIZE);
    for index in start..end {
        let dir = format!("dir-{:03}", index / 100);
        let name = format!("file-{:03}.rs", index % 100);
        let folder = tree.join(&dir);
        regular_dir(&folder)?;
        let metadata = fs::symlink_metadata(folder.join(&name))?;
        if !metadata.file_type().is_file() { return Err(invalid("invalid explorer fixture entry")); }
        rows.push(Row { index, text: format!("{dir}/{name} · {} B", metadata.len()) });
    }
    Ok((rows, end < FILE_COUNT))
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
    fn message_text_and_known_ansi() -> io::Result<()> {
        let row = message_row(0, r#"{"id":0,"role":"user","text":"código 日本語\nline 2"}"#.to_owned())?;
        assert_eq!(row.text, "user · 1\ncódigo 日本語\nline 2");
        assert_eq!(terminal_row(0, "\x1b[32mINFO\x1b[0m".to_owned())?.text, "00001  INFO");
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
        fs::write(root.join("changes.diff"), "line\n".repeat(101))?;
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

    #[test]
    fn explorer_checks_real_entries_and_missing_file() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let folder = root.join("tree/dir-099");
        fs::create_dir_all(&folder)?;
        for index in 0..100 { fs::write(folder.join(format!("file-{index:03}.rs")), "fixture")?; }
        let (rows, more) = explorer_page(root, 9900)?;
        assert_eq!(rows.len(), 100);
        assert_eq!(rows[99].index, 9999);
        assert!(!more);
        fs::remove_file(folder.join("file-099.rs"))?;
        assert!(explorer_page(root, 9900).is_err());
        Ok(())
    }
}
