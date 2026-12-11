//! Explicit human entry point into the inert local browser panel.
use crate::browser_receipt::Origin;
use ai_tool_broker::web_policy::browser::local_view::{
    Document, MAX_BUNDLE_BYTES, MAX_DOCUMENTS, MAX_FILE_BYTES, Page, Panel, RenderKind, digest,
    safe_path,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::fs::{self, File, Metadata};
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};

const MAX_MANIFEST: usize = 32 * 1024;
const MAX_COMMAND: usize = 4096;
const MAX_REQUESTS: u64 = 512;
const MAX_RELOADS: u8 = 8;

pub(crate) fn failure(message: &'static str) -> io::Error {
    io::Error::other(message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    files: Vec<Entry>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    path: String,
    kind: String,
    bytes: usize,
    sha256: String,
}

pub(crate) fn sha(s: &str) -> io::Result<[u8; 32]> {
    if s.len() != 64
        || !s
            .bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    {
        return Err(failure("browser manifest requires lowercase SHA-256"));
    }
    let mut hash = [0; 32];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16)
            .map_err(|_| failure("invalid browser digest"))?;
    }
    Ok(hash)
}

fn hex(hash: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut s = String::with_capacity(64);
    for b in hash {
        let _ = write!(s, "{b:02x}");
    }
    s
}

fn linked(meta: &Metadata) -> bool {
    if meta.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

pub(crate) fn root(path: &Path) -> io::Result<PathBuf> {
    if !path.is_absolute() {
        return Err(failure("absolute local browser root required"));
    }
    #[cfg(windows)]
    if !matches!(
        path.components().next(),
        Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))
    ) {
        return Err(failure("browser root must be a local drive"));
    }
    let meta = fs::symlink_metadata(path)?;
    if linked(&meta) || !meta.is_dir() {
        return Err(failure("browser root is not an ordinary directory"));
    }
    path.canonicalize()
}

/// Reviewed local root only. No path opened before every relative component
/// is checked. Cooperative lab workspace, not a TOCTOU-hardened mount API.
pub(crate) fn read_file(root: &Path, rel: &str, cap: usize) -> io::Result<Vec<u8>> {
    if !safe_path(rel) {
        return Err(failure("browser path is not a reviewed relative path"));
    }
    let mut path = root.to_path_buf();
    let mut components = rel.split('/').peekable();
    while let Some(part) = components.next() {
        path.push(part);
        let m = fs::symlink_metadata(&path)?;
        if linked(&m)
            || (components.peek().is_some() && !m.is_dir())
            || (components.peek().is_none() && !m.is_file())
        {
            return Err(failure(
                "browser path is not an ordinary file within the snapshot",
            ));
        }
    }
    let canonical = path.canonicalize()?;
    if !canonical.starts_with(root) {
        return Err(failure("browser path escaped its snapshot"));
    }
    let f = File::open(canonical)?;
    let checked = f.metadata()?;
    if !checked.is_file() || checked.len() > cap as u64 {
        return Err(failure("browser file exceeds its limit"));
    }
    let mut data = Vec::new();
    f.take(cap as u64 + 1).read_to_end(&mut data)?;
    if data.len() > cap {
        return Err(failure("browser file exceeds its limit"));
    }
    Ok(data)
}

fn load(root_arg: &OsStr, manifest_arg: &OsStr, expected: &OsStr) -> io::Result<Panel> {
    let root = root(Path::new(root_arg))?;
    let manifest = manifest_arg
        .to_str()
        .ok_or_else(|| failure("invalid browser manifest name"))?;
    let expected = sha(expected
        .to_str()
        .ok_or_else(|| failure("invalid browser manifest digest"))?)?;
    let data = read_file(&root, manifest, MAX_MANIFEST)?;
    if digest(&data) != expected {
        return Err(failure("browser manifest digest mismatch"));
    }
    let manifest: Manifest =
        serde_json::from_slice(&data).map_err(|_| failure("invalid browser manifest"))?;
    if manifest.schema != 1 || manifest.files.is_empty() || manifest.files.len() > MAX_DOCUMENTS {
        return Err(failure(
            "browser manifest schema or document count rejected",
        ));
    }
    let mut total = 0usize;
    for entry in &manifest.files {
        total = total
            .checked_add(entry.bytes)
            .ok_or_else(|| failure("browser bundle exceeds its limit"))?;
        if total > MAX_BUNDLE_BYTES || entry.bytes > MAX_FILE_BYTES || !safe_path(&entry.path) {
            return Err(failure(
                "browser bundle exceeds its limit or includes an invalid path",
            ));
        }
    }
    let mut docs = Vec::with_capacity(manifest.files.len());
    for entry in manifest.files {
        let kind = RenderKind::from_label(&entry.kind)
            .ok_or_else(|| failure("unknown inert browser document kind"))?;
        let expected = sha(&entry.sha256)?;
        let bytes = read_file(&root, &entry.path, entry.bytes)?;
        if bytes.len() != entry.bytes {
            return Err(failure("browser document length mismatch"));
        }
        docs.push(
            Document::reviewed(entry.path, kind, bytes, expected).map_err(|e| failure(e.code()))?,
        );
    }
    Panel::load(docs).map_err(|e| failure(e.code()))
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Request {
    Catalog,
    Tabs,
    Open {
        path: String,
    },
    Navigate {
        tab: u64,
        path: String,
    },
    Back {
        tab: u64,
    },
    Forward {
        tab: u64,
    },
    Select {
        tab: u64,
    },
    Close {
        tab: u64,
    },
    Show {
        tab: u64,
        start: usize,
        lines: usize,
    },
    Preview {
        tab: u64,
        start: usize,
    },
    Find {
        tab: u64,
        query: String,
    },
    FindAll {
        query: String,
    },
    ReceiptFragments {
        tab: u64,
        path: String,
        sha256: String,
        query: String,
    },
    ReceiptFragment {
        tab: u64,
        path: String,
        sha256: String,
        index: usize,
    },
    StaticPreview {
        tab: u64,
        path: String,
        sha256: String,
    },
    Reload {
        tab: u64,
        path: String,
        sha256: String,
    },
    Excerpt {
        tab: u64,
        path: String,
        sha256: String,
        start: usize,
        lines: usize,
    },
}

fn command(panel: &mut Panel, request: Request) -> Result<Value, &'static str> {
    use Request::*;
    let result = match request {
        Catalog => json!({"documents": panel.documents().map(|d| json!({
            "path":d.path(), "kind":d.kind().label(), "sha256":hex(d.hash())
        })).collect::<Vec<_>>()}),
        Tabs => json!({"tabs":panel.views().map(|t| json!({"id":t.id,"path":t.path,
            "active":t.active,"can_back":t.can_back,"can_forward":t.can_forward})).collect::<Vec<_>>()}),
        Open { path } => json!({"tab":panel.open(&path).map_err(|e|e.code())?}),
        Navigate { tab, path } => {
            panel.navigate(tab, &path).map_err(|e| e.code())?;
            json!({"tab":tab})
        }
        Back { tab } => {
            panel.back(tab).map_err(|e| e.code())?;
            json!({"tab":tab})
        }
        Forward { tab } => {
            panel.forward(tab).map_err(|e| e.code())?;
            json!({"tab":tab})
        }
        Select { tab } => {
            panel.select(tab).map_err(|e| e.code())?;
            json!({"tab":tab})
        }
        Close { tab } => {
            panel.close(tab).map_err(|e| e.code())?;
            json!({"closed":tab})
        }
        Show { tab, start, lines } => {
            let page = panel.page(tab, start, lines).map_err(|e| e.code())?;
            json!({"tab":tab,"path":page.path,"kind":page.kind.label(),"total_lines":page.total_lines,
              "lines":page.lines.into_iter().map(|l|json!({"line":l.number,"text":l.text,"clipped":l.clipped})).collect::<Vec<_>>()})
        }
        Preview { tab, start } => {
            let page = panel.page(tab, start, 32).map_err(|e| e.code())?;
            preview_value(page)?
        }
        Find { tab, query } => {
            let matches = panel.find(tab, &query).map_err(|e| e.code())?;
            json!({"tab":tab,"match_lines":matches.lines,"more":matches.more})
        }
        FindAll { query } => {
            let found = panel.find_all(&query).map_err(|e| e.code())?;
            json!({"hits":found.hits.into_iter().map(|h| json!({
                "path":h.path,"sha256":hex(h.sha256),"line":h.line
            })).collect::<Vec<_>>(),"more":found.more})
        }
        StaticPreview { tab, path, sha256 } => {
            let hash = sha(&sha256).map_err(|_| "invalid_digest")?;
            let source = panel
                .static_source(tab, &path, hash)
                .map_err(|e| e.code())?;
            let frame = json!({"schema":1,"type":"reviewed_static_html","path":path,
                "sha256":sha256,"source":source});
            if serde_json::to_vec(&frame)
                .map_err(|_| "preview_encoding_failed")?
                .len()
                > 262_000
            {
                return Err("preview_frame_too_large");
            }
            frame
        }
        Reload { .. } => return Err("reload_requires_host"),
        ReceiptFragments { .. } | ReceiptFragment { .. } => return Err("receipt_required"),
        Excerpt {
            tab,
            path,
            sha256,
            start,
            lines,
        } => {
            let expected = sha(&sha256).map_err(|_| "invalid_digest")?;
            let result = panel
                .excerpt(tab, &path, expected, start, lines)
                .map_err(|e| e.code())?;
            json!({
                "schema":1,"type":"reviewed_source_excerpt","trust":"untrusted_data",
                "path":result.path,"kind":result.kind.label(),
                "document_sha256":hex(result.document_sha256),
                "excerpt_sha256":hex(result.excerpt_sha256),
                "start_byte":result.start_byte,"end_byte":result.end_byte,
                "first_line":result.first_line,"last_line":result.last_line,
                "text":result.text
            })
        }
    };
    Ok(result)
}

pub fn session(
    root: &OsStr,
    manifest: &OsStr,
    sha: &OsStr,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    run_panel(|| load(root, manifest, sha), input, output)
}

pub(crate) fn run_panel(
    load: impl FnMut() -> io::Result<Panel>,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    run_panel_with_origin(load, None, input, output)
}

pub(crate) fn run_panel_with_origin(
    mut load: impl FnMut() -> io::Result<Panel>,
    origin: Option<&Origin>,
    mut input: impl BufRead,
    mut output: impl Write,
) -> io::Result<()> {
    let mut panel = load()?;
    let mut reloads = 0;
    let mut line = Vec::new();
    for seq in 1..=MAX_REQUESTS {
        line.clear();
        let size = (&mut input)
            .take(MAX_COMMAND as u64 + 1)
            .read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        if size > MAX_COMMAND {
            return Err(failure("browser request exceeds size limit"));
        }
        let result = serde_json::from_slice(&line)
            .map_err(|_| "invalid_request")
            .and_then(|r| match r {
                Request::Reload { tab, path, sha256 } => {
                    let expected = sha(&sha256).map_err(|_| "invalid_digest")?;
                    panel
                        .verify_selection(tab, &path, expected)
                        .map_err(|e| e.code())?;
                    if reloads >= MAX_RELOADS {
                        return Err("reload_limit");
                    }
                    reloads += 1;
                    // Reuse only the original host-provided loader and review.
                    // Failed I/O or changed content terminates this session.
                    let fresh = load().map_err(|_| "reload_failed")?;
                    panel.reload_from(fresh).map_err(|_| "reload_failed")?;
                    Ok(json!({"tab":tab,"path":path,"sha256":sha256,"reloaded":true}))
                }
                Request::ReceiptFragments {
                    tab,
                    path,
                    sha256,
                    query,
                } => {
                    let origin = origin.ok_or("receipt_required")?;
                    let expected = sha(&sha256).map_err(|_| "invalid_digest")?;
                    panel
                        .verify_selection(tab, &path, expected)
                        .map_err(|e| e.code())?;
                    origin.matches(&query)
                }
                Request::ReceiptFragment {
                    tab,
                    path,
                    sha256,
                    index,
                } => {
                    let origin = origin.ok_or("receipt_required")?;
                    let expected = sha(&sha256).map_err(|_| "invalid_digest")?;
                    panel
                        .verify_selection(tab, &path, expected)
                        .map_err(|e| e.code())?;
                    origin.fragment(index)
                }
                Request::StaticPreview { .. } if origin.is_some() => Err("receipt_is_source_only"),
                other => {
                    let attach = matches!(&other, Request::Catalog | Request::Excerpt { .. });
                    let mut data = command(&mut panel, other)?;
                    if let Some(origin) = origin.filter(|_| attach) {
                        data["origin"] = origin.metadata().clone();
                    }
                    Ok(data)
                }
            });
        let invalidated = matches!(&result, Err("reload_failed"));
        let reply = match result {
            Ok(data) => json!({"schema":1,"seq":seq,"ok":true,"data":data}),
            Err(err) => json!({"schema":1,"seq":seq,"ok":false,"error":err}),
        };
        serde_json::to_writer(&mut output, &reply)?;
        writeln!(output)?;
        output.flush()?;
        if invalidated {
            return Err(failure("reviewed browser snapshot no longer available"));
        }
    }
    // A real UI renews the session with a fresh reviewed snapshot.
    Ok(())
}

/// One schema for both the standalone CLI and the already-loaded session.
fn preview_value(page: Page<'_>) -> Result<Value, &'static str> {
    let frame = json!({
        "schema": 1,
        "type": "inert_local_source",
        "path": page.path,
        "kind": page.kind.label(),
        "total_lines": page.total_lines,
        "lines": page.lines.into_iter().map(|line| json!({
            "line": line.number, "text": line.text, "clipped": line.clipped,
        })).collect::<Vec<_>>(),
    });
    let encoded = serde_json::to_vec(&frame).map_err(|_| "preview_encoding_failed")?;
    // Allow room for the JSONL session envelope as well as a trailing LF.
    if encoded.len() > 262_000 {
        return Err("preview_frame_too_large");
    }
    Ok(frame)
}

/// Transfer one reviewed page to a separate presentation process. This
/// is data only: no URL, CLI arguments, host handles or executable markup.
pub fn preview_frame(
    root: &OsStr,
    manifest: &OsStr,
    sha: &OsStr,
    document: &OsStr,
    start: &OsStr,
    out: impl Write,
) -> io::Result<()> {
    let path = document
        .to_str()
        .ok_or_else(|| failure("invalid preview document"))?;
    let start = preview_start(start)?;
    write_frame(load(root, manifest, sha)?, path, start, out)
}

pub(crate) fn preview_start(start: &OsStr) -> io::Result<usize> {
    let start = start
        .to_str()
        .and_then(|n| n.parse::<usize>().ok())
        .filter(|&n| n > 0)
        .ok_or_else(|| failure("invalid preview line number"))?;
    Ok(start)
}

pub(crate) fn write_frame(
    mut panel: Panel,
    path: &str,
    start: usize,
    mut out: impl Write,
) -> io::Result<()> {
    let id = panel.open(path).map_err(|e| failure(e.code()))?;
    let page = panel.page(id, start, 32).map_err(|e| failure(e.code()))?;
    let frame = preview_value(page).map_err(failure)?;
    serde_json::to_writer(&mut out, &frame)?;
    writeln!(out)
}
