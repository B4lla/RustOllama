//! Local human-owned JSONL adapter for the shared reviewed workbench.
//! Offline by default; optional Windows graphical transport configured at launch.
//! No daemon authentication, active rendering, or approval minting from stdin.
use crate::browser_local::{failure, read_file, root, sha};
use ai_context_engine::browser_session::{BrowserContext, HumanReview};
use ai_context_engine::{Activity, Binding, Budget};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::reviewed::workbench::ContextSelection;
use ai_tool_broker::web_policy::browser::{
    local_view::{MAX_FILE_BYTES, Panel, RenderKind},
    reviewed::{MAX_RECEIPT_BYTES, workbench::Workbench},
};
use ai_tool_broker::{Action, Decision, Policy, Rule};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;
use std::time::Instant;

#[cfg(windows)]
mod owned;
#[cfg(windows)]
pub(crate) use owned::owned_session;

const MAX_COMMAND: usize = 4096;
const MAX_REQUESTS: u64 = 512;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    revision: u64,
    command: Command,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Tabs {},
    OpenTab {},
    SelectTab {
        tab: u64,
    },
    CloseTab {
        tab: u64,
    },
    Back {},
    Forward {},
    Reset {},
    ImportPage {
        path: String,
        sha256: String,
    },
    ImportSearch {
        path: String,
        sha256: String,
    },
    ImportLocal {
        path: String,
        kind: String,
        sha256: String,
    },
    ReloadPage {
        path: String,
        sha256: String,
    },
    ReloadSearch {
        path: String,
        sha256: String,
    },
    ReloadLocal {
        path: String,
        kind: String,
        sha256: String,
    },
    OpenResult {
        index: usize,
        path: String,
        sha256: String,
    },
    SelectResult {
        index: usize,
    },
    Page {
        start: usize,
        count: usize,
    },
    FindSource {
        query: String,
    },
    Excerpt {
        start: usize,
        count: usize,
    },
    Fragments {
        query: String,
    },
    Fragment {
        index: usize,
    },
    OnlinePage {
        url: String,
        media: String,
    },
    OnlineSearch {
        endpoint: String,
        query: String,
    },
    OnlineResult {
        index: usize,
    },
    OnlineReload {},
    OwnedLocalhost {
        port: u16,
        route: String,
        pid: u32,
        started_utc_ticks: u64,
        sha256: String,
    },
    ReloadLocalhost {
        sha256: String,
    },
    DiscoverLocalhost {},
    AccessState {},
    DisableRemote {},
    DisableContext {},
    PreviewFrame {
        start: usize,
    },
    StaticFrame {},
    IsolatedHtmlFrame {},
    ContextAddLines {
        start: usize,
        count: usize,
    },
    ContextAddFragment {
        index: usize,
    },
    ContextItems {},
    ContextRemove {
        snapshot: String,
        ids: Vec<String>,
    },
    ContextClear {
        snapshot: String,
    },
}

fn checked_file(root: &Path, path: &str, hash: &str, limit: usize) -> io::Result<Vec<u8>> {
    let _ = sha(hash)?;
    read_file(root, path, limit)
}

fn kind(label: &str) -> io::Result<RenderKind> {
    RenderKind::from_label(label).ok_or_else(|| failure("unknown inert document kind"))
}

// The session owner chooses this transport at startup, not through JSONL.
trait Transport {
    fn remote_enabled(&self) -> bool {
        false
    }
    fn disable_remote(&mut self) {}
    fn access_state(&self) -> Value {
        json!({"schema":1,"type":"browser_session_access",
            "remote":if self.remote_enabled() {"ask"} else {"denied"},
            "loopback":if self.context_enabled() {"review_required"} else {"denied"},
            "context":if self.context_review_enabled() {"ask_local_only"} else {"denied"},
            "site_permissions":"denied","provider_export":false})
    }
    fn discover(&mut self, _: &Path) -> io::Result<Value> {
        Err(failure("workspace discovery not enabled"))
    }
    fn context_enabled(&self) -> bool {
        false
    }
    fn context_review_enabled(&self) -> bool {
        self.context_enabled()
    }
    fn disable_context(&mut self) {}
    fn confirm_context(&mut self, _: HumanReview<'_>) -> io::Result<bool> {
        Err(failure("context confirmation not enabled"))
    }
    fn loopback(&mut self, _: u16, _: &str, _: u32, _: u64, _: &str) -> io::Result<Panel> {
        Err(failure("owned localhost not enabled"))
    }
    fn page(&mut self, url: &str, media: &str) -> io::Result<Vec<u8>>;
    fn search(&mut self, endpoint: &str, query: &str) -> io::Result<Vec<u8>>;
}
struct Offline;
impl Transport for Offline {
    fn page(&mut self, _: &str, _: &str) -> io::Result<Vec<u8>> {
        Err(failure("online workbench not enabled"))
    }
    fn search(&mut self, _: &str, _: &str) -> io::Result<Vec<u8>> {
        Err(failure("online workbench not enabled"))
    }
}

#[cfg(windows)]
struct Graphical<'a> {
    exe: &'a OsStr,
    hash: &'a OsStr,
    remote_enabled: bool,
    context_review_enabled: bool,
}
#[cfg(windows)]
impl Transport for Graphical<'_> {
    fn remote_enabled(&self) -> bool {
        self.remote_enabled
    }
    fn disable_remote(&mut self) {
        self.remote_enabled = false;
    }
    fn discover(&mut self, root: &Path) -> io::Result<Value> {
        crate::browser_remote::discover_workspace(self.exe, self.hash, root)
    }
    fn context_enabled(&self) -> bool {
        true
    }
    fn context_review_enabled(&self) -> bool {
        self.context_review_enabled
    }
    fn disable_context(&mut self) {
        self.context_review_enabled = false;
    }
    fn confirm_context(&mut self, review: HumanReview<'_>) -> io::Result<bool> {
        crate::browser_remote::confirm_context(self.exe, self.hash, review)
    }
    fn loopback(
        &mut self,
        port: u16,
        route: &str,
        pid: u32,
        started: u64,
        hash: &str,
    ) -> io::Result<Panel> {
        let review = crate::browser_loopback::Review::new(
            OsStr::new(&port.to_string()),
            OsStr::new(route),
            OsStr::new(hash),
        )?;
        let owner = crate::browser_owner::OwnerCheck::new(
            self.exe,
            self.hash,
            OsStr::new(&pid.to_string()),
            OsStr::new(&started.to_string()),
        )?;
        review.capture_owned(&owner)
    }
    fn page(&mut self, url: &str, media: &str) -> io::Result<Vec<u8>> {
        if !self.remote_enabled {
            return Err(failure("remote access revoked"));
        }
        let html = match media {
            "text/html" => true,
            "text/plain" => false,
            _ => return Err(failure("unsupported page media")),
        };
        let mut bytes = Vec::new();
        crate::browser_remote::run(OsStr::new(url), self.exe, self.hash, html, true, &mut bytes)?;
        Ok(bytes)
    }
    fn search(&mut self, endpoint: &str, query: &str) -> io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        if !self.remote_enabled {
            return Err(failure("remote access revoked"));
        }
        crate::browser_remote::search(
            OsStr::new(endpoint),
            OsStr::new(query),
            self.exe,
            self.hash,
            true,
            &mut bytes,
        )?;
        Ok(bytes)
    }
}

fn field<'a>(value: &'a Value, name: &str) -> io::Result<&'a str> {
    value[name]
        .as_str()
        .ok_or_else(|| failure("missing reviewed source identity"))
}

fn receipt_hash(bytes: &[u8]) -> io::Result<String> {
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(failure("transport receipt exceeds limit"));
    }
    use std::fmt::Write as _;
    let mut hash = String::with_capacity(64);
    for b in ai_tool_broker::web_policy::browser::local_view::digest(bytes) {
        let _ = write!(hash, "{b:02x}");
    }
    Ok(hash)
}

fn page_receipt(
    transport: &mut impl Transport,
    url: &str,
    media: &str,
) -> io::Result<(Vec<u8>, String)> {
    use ai_tool_broker::web_policy::browser::reviewed::receipt;
    receipt::validate_url(url)?;
    if !matches!(media, "text/html" | "text/plain") {
        return Err(failure("unsupported page media"));
    }
    let bytes = transport.page(url, media)?;
    let hash = receipt_hash(&bytes)?;
    let (_, origin) = receipt::parse(&bytes, &hash)?;
    if field(origin.metadata(), "url")? != url || field(origin.metadata(), "media")? != media {
        return Err(failure("transport page identity mismatch"));
    }
    Ok((bytes, hash))
}

fn search_receipt(
    transport: &mut impl Transport,
    endpoint: &str,
    query: &str,
) -> io::Result<(Vec<u8>, String)> {
    use ai_tool_broker::web_policy::browser::reviewed::search;
    let url = search::search_url(endpoint, query)?;
    let bytes = transport.search(endpoint, query)?;
    let hash = receipt_hash(&bytes)?;
    let value = search::parse(&bytes, &hash)?.view();
    let origin = &value["origin"];
    if field(origin, "endpoint")? != endpoint
        || field(origin, "query")? != query
        || field(origin, "url")? != url
    {
        return Err(failure("transport search identity mismatch"));
    }
    Ok((bytes, hash))
}

fn dispatch(
    model: &mut Workbench,
    scope: &Scope,
    root: &Path,
    request: Request,
    transport: &mut impl Transport,
) -> io::Result<Value> {
    use Command::*;
    let rev = request.revision;
    // Reject stale commands before any file I/O, including failed imports.
    if rev != model.revision() {
        return Err(failure("stale browser revision"));
    }
    let next = match request.command {
        ContextAddLines { .. }
        | ContextAddFragment { .. }
        | ContextItems {}
        | ContextRemove { .. }
        | ContextClear { .. } => {
            return Err(failure("context command requires session host"));
        }
        DiscoverLocalhost {} => return transport.discover(root),
        AccessState {} => return Ok(transport.access_state()),
        DisableRemote {} => {
            transport.disable_remote();
            return Ok(transport.access_state());
        }
        DisableContext {} => {
            model.cancel_context(scope, rev)?;
            transport.disable_context();
            return Ok(transport.access_state());
        }
        Tabs {} => return model.tabs_view(scope, rev),
        PreviewFrame { start } => return model.preview_frame(scope, rev, start),
        StaticFrame {} => return model.static_frame(scope, rev),
        IsolatedHtmlFrame {} => return model.isolated_html_frame(scope, rev),
        Page { start, count } => return model.page(scope, rev, start, count),
        FindSource { query } => return model.find_source(scope, rev, &query),
        Excerpt { start, count } => return model.excerpt(scope, rev, start, count),
        Fragments { query } => return model.fragments(scope, rev, &query),
        Fragment { index } => return model.fragment(scope, rev, index),
        SelectResult { index } => return model.select_result(scope, rev, index),
        OpenTab {} => model.open_tab(scope, rev)?,
        SelectTab { tab } => model.select_tab(scope, rev, tab)?,
        CloseTab { tab } => model.close_tab(scope, rev, tab)?,
        Back {} => model.back(scope, rev)?,
        Forward {} => model.forward(scope, rev)?,
        Reset {} => model.close(scope, rev)?,
        ImportPage { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.import_page(scope, rev, &bytes, &sha256)?
        }
        ImportSearch { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.import_search(scope, rev, &bytes, &sha256)?
        }
        ImportLocal {
            path,
            kind: label,
            sha256,
        } => {
            let kind = kind(&label)?;
            let bytes = checked_file(root, &path, &sha256, MAX_FILE_BYTES)?;
            model.import_local(scope, rev, &path, kind, &bytes, &sha256)?
        }
        ReloadPage { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.reload_page(scope, rev, &bytes, &sha256)?
        }
        ReloadSearch { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.reload_search(scope, rev, &bytes, &sha256)?
        }
        ReloadLocal {
            path,
            kind: label,
            sha256,
        } => {
            let kind = kind(&label)?;
            let bytes = checked_file(root, &path, &sha256, MAX_FILE_BYTES)?;
            model.reload_local(scope, rev, &path, kind, &bytes, &sha256)?
        }
        OwnedLocalhost {
            port,
            route,
            pid,
            started_utc_ticks,
            sha256,
        } => {
            let panel = transport.loopback(port, &route, pid, started_utc_ticks, &sha256)?;
            model.import_loopback(scope, rev, panel, port, pid, started_utc_ticks)?
        }
        ReloadLocalhost { sha256 } => {
            let view = model.view(scope, rev)?;
            let origin = &view["origin"];
            if origin["type"] != "imported_loopback_source" {
                return Err(failure("no owned localhost source to reload"));
            }
            let port = origin["port"]
                .as_u64()
                .and_then(|n| u16::try_from(n).ok())
                .ok_or_else(|| failure("missing loopback port"))?;
            let pid = origin["pid"]
                .as_u64()
                .and_then(|n| u32::try_from(n).ok())
                .ok_or_else(|| failure("missing loopback owner"))?;
            let started = origin["started_utc_ticks"]
                .as_u64()
                .ok_or_else(|| failure("missing loopback owner start"))?;
            let panel = transport.loopback(port, field(origin, "path")?, pid, started, &sha256)?;
            model.reload_loopback(scope, rev, panel, port, pid, started)?
        }
        OnlinePage { url, media } => {
            let (bytes, hash) = page_receipt(transport, &url, &media)?;
            model.import_page(scope, rev, &bytes, &hash)?
        }
        OnlineSearch { endpoint, query } => {
            let (bytes, hash) = search_receipt(transport, &endpoint, &query)?;
            model.import_search(scope, rev, &bytes, &hash)?
        }
        OnlineResult { index } => {
            let selection = model.select_result(scope, rev, index)?;
            let url = field(&selection["result"], "url")?;
            let (bytes, hash) = page_receipt(transport, url, "text/html")?;
            model.open_result_page(scope, rev, index, &bytes, &hash)?
        }
        OnlineReload {} => {
            let view = model.view(scope, rev)?;
            let origin = &view["origin"];
            match view["type"].as_str() {
                Some("imported_page_review") if origin["type"] == "imported_remote_receipt" => {
                    let (bytes, hash) =
                        page_receipt(transport, field(origin, "url")?, field(origin, "media")?)?;
                    model.reload_page(scope, rev, &bytes, &hash)?
                }
                Some("imported_search_results") => {
                    let (bytes, hash) = search_receipt(
                        transport,
                        field(origin, "endpoint")?,
                        field(origin, "query")?,
                    )?;
                    model.reload_search(scope, rev, &bytes, &hash)?
                }
                _ => return Err(failure("no reviewed remote source to reload")),
            }
        }
        OpenResult {
            index,
            path,
            sha256,
        } => {
            // Validate selection before reading a separately reviewed receipt.
            model.select_result(scope, rev, index)?;
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.open_result_page(scope, rev, index, &bytes, &sha256)?
        }
    };
    model.tabs_view(scope, next)
}

pub(crate) fn session(root_arg: &OsStr, input: impl BufRead, output: impl Write) -> io::Result<()> {
    run_session(root_arg, input, output, &mut Offline)
}

#[cfg(windows)]
pub(crate) fn online_session(
    root_arg: &OsStr,
    exe: &OsStr,
    hash: &OsStr,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    // Bind the executable at startup; the transport rechecks it before effects.
    crate::browser_owner::reviewed_exe(exe, hash)?;
    run_session(
        root_arg,
        input,
        output,
        &mut Graphical {
            exe,
            hash,
            remote_enabled: true,
            context_review_enabled: true,
        },
    )
}

fn hex_hash(hash: [u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for b in hash {
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn context_view(context: &BrowserContext, scope: &Scope) -> io::Result<Value> {
    let snapshot = context.snapshot();
    let items = context
        .items(scope, snapshot)?
        .into_iter()
        .map(|item| {
            json!({
                "id":item.id,"sha256":hex_hash(item.content),"bytes":item.bytes,
                "category":"tool_result","confidentiality":"local_only","tokens":"unknown"
            })
        })
        .collect::<Vec<_>>();
    Ok(json!({"schema":1,"type":"local_browser_context_inventory",
        "binding":"laboratory_no_model","snapshot":hex_hash(snapshot),"items":items,
        "provider_export_authorized":false,"model_invoked":false}))
}

fn session_dispatch(
    model: &mut Workbench,
    scope: &Scope,
    root: &Path,
    request: Request,
    transport: &mut impl Transport,
    context: &mut Option<BrowserContext>,
    started: Instant,
) -> io::Result<Value> {
    if request.revision != model.revision() {
        return Err(failure("stale browser revision"));
    }
    let selection = match &request.command {
        Command::ContextRemove { snapshot, ids } => {
            let context = context
                .as_mut()
                .ok_or_else(|| failure("context not enabled"))?;
            let removed = context.remove(
                model,
                scope,
                request.revision,
                sha(snapshot)?,
                ids,
                Activity::Idle,
            )?;
            let mut inventory = context_view(context, scope)?;
            inventory["removed"] = json!(removed);
            return Ok(inventory);
        }
        Command::ContextClear { snapshot } => {
            let context = context
                .as_mut()
                .ok_or_else(|| failure("context not enabled"))?;
            let removed = context.clear(
                model,
                scope,
                request.revision,
                sha(snapshot)?,
                Activity::Idle,
            )?;
            let mut inventory = context_view(context, scope)?;
            inventory["removed"] = json!(removed);
            return Ok(inventory);
        }
        Command::ContextItems {} => {
            let context = context
                .as_ref()
                .ok_or_else(|| failure("context not enabled"))?;
            return context_view(context, scope);
        }
        Command::ContextAddLines { start, count } => ContextSelection::Lines {
            start: *start,
            count: *count,
        },
        Command::ContextAddFragment { index } => ContextSelection::Fragment(*index),
        _ => return dispatch(model, scope, root, request, transport),
    };
    if !transport.context_review_enabled() {
        return Err(failure("context review revoked"));
    }
    let context = context
        .as_mut()
        .ok_or_else(|| failure("context not enabled"))?;
    let policy = Policy::new(vec![Rule {
        scope: scope.clone(),
        action: Action::Read,
        decision: Decision::Ask,
        fingerprint: None,
    }]);
    let policy_revision =
        ai_tool_broker::web_policy::browser::local_view::digest(b"f11-context-local-lab-ask-v1");
    let clock = || started.elapsed().as_millis().min(u128::from(u64::MAX)) as u64;
    let id = context.review_and_append(
        model,
        scope,
        request.revision,
        selection,
        policy_revision,
        &policy,
        Activity::Idle,
        clock,
        |review| transport.confirm_context(review),
    )?;
    let mut inventory = context_view(context, scope)?;
    inventory["added"] = json!(id);
    Ok(inventory)
}

fn run_session(
    root_arg: &OsStr,
    mut input: impl BufRead,
    mut output: impl Write,
    transport: &mut impl Transport,
) -> io::Result<()> {
    let root = root(Path::new(root_arg))?;
    // The stdin owner is a local operator, not a remote principal.
    let scope = Scope {
        owner: OwnerId::parse("local-operator").map_err(|_| failure("invalid lab scope"))?,
        workspace: WorkspaceId::parse("f11-lab").map_err(|_| failure("invalid lab scope"))?,
        project: None,
        conversation: Some(
            ConversationId::parse("reviewed-workbench")
                .map_err(|_| failure("invalid lab scope"))?,
        ),
    };
    let mut model = Workbench::new(scope.clone());
    // Deliberately a lab binding, never a claim about a real model/tokenizer.
    let mut context = if transport.context_enabled() {
        use ai_tool_broker::web_policy::browser::local_view::digest;
        Some(BrowserContext::new(
            scope.clone(),
            Binding {
                model: digest(b"f11-no-runtime"),
                tokenizer: digest(b"f11-no-tokenizer"),
                template_and_tools: digest(b"f11-no-template"),
            },
            Budget {
                window: 4096,
                output_reserve: 512,
                margin: 128,
            },
            Vec::new(),
        )?)
    } else {
        None
    };
    let started = Instant::now();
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
            return Err(failure("workbench request exceeds size limit"));
        }
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => match session_dispatch(
                &mut model,
                &scope,
                &root,
                request,
                transport,
                &mut context,
                started,
            ) {
                Ok(value) => {
                    json!({"schema":1,"seq":seq,"ok":true,"revision":model.revision(),"result":value})
                }
                Err(_) => {
                    json!({"schema":1,"seq":seq,"ok":false,"revision":model.revision(),"error":"request_rejected"})
                }
            },
            Err(_) => {
                json!({"schema":1,"seq":seq,"ok":false,"revision":model.revision(),"error":"invalid_request"})
            }
        };
        serde_json::to_writer(&mut output, &response)?;
        writeln!(output)?;
        output.flush()?;
    }
    // End the bounded session; dropping it releases all reviewed snapshots.
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use ai_tool_broker::web_policy::browser::local_view::digest;
    use std::{fmt::Write as _, fs, io::Cursor};

    fn hash(bytes: &[u8]) -> String {
        let mut hex = String::new();
        for b in digest(bytes) {
            let _ = write!(hex, "{b:02x}");
        }
        hex
    }

    #[test]
    fn mixed_session_revisions_history_and_exact_source() -> Result<(), Box<dyn std::error::Error>>
    {
        let dir = tempfile::tempdir()?;
        let source = "<p>café</p>";
        fs::write(dir.path().join("index.html"), source)?;
        let remote = serde_json::to_vec(&json!({
            "schema":1,"type":"reviewed_remote_plain_text","trust":"untrusted_data",
            "media":"text/plain","url":"https://example.com/a","text":"remote",
            "sha256":hash(b"remote"),"http_bytes":106,"body_bytes":6,
            "transport_evidence":"1".repeat(64)
        }))?;
        fs::write(dir.path().join("remote.json"), &remote)?;
        let commands = [
            json!({"revision":0,"command":{"op":"tabs"}}),
            json!({"revision":0,"command":{"op":"import_local","path":"index.html","kind":"code_source","sha256":hash(source.as_bytes())}}),
            json!({"revision":1,"command":{"op":"find_source","query":"café"}}),
            json!({"revision":1,"command":{"op":"excerpt","start":1,"count":1}}),
            json!({"revision":1,"command":{"op":"import_page","path":"remote.json","sha256":hash(&remote)}}),
            json!({"revision":2,"command":{"op":"back"}}),
            json!({"revision":2,"command":{"op":"forward"}}),
            json!({"revision":3,"command":{"op":"forward"}}),
            json!({"revision":4,"command":{"op":"open_tab"}}),
            json!({"revision":5,"command":{"op":"select_tab","tab":1}}),
            json!({"revision":6,"command":{"op":"import_local","path":"../escape.html","kind":"code_source","sha256":hash(source.as_bytes())}}),
            json!({"revision":6,"command":{"op":"close_tab","tab":1}}),
            json!({"revision":7,"command":{"op":"tabs","unexpected":true}}),
        ];
        let mut input = Vec::new();
        for command in commands {
            serde_json::to_writer(&mut input, &command)?;
            input.push(b'\n');
        }
        let mut out = Vec::new();
        session(dir.path().as_os_str(), Cursor::new(input), &mut out)?;
        let responses: Vec<Value> = String::from_utf8(out)?
            .lines()
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()?;
        assert_eq!(responses.len(), 13);
        assert_eq!(responses[2]["result"]["match_lines"], json!([1]));
        assert_eq!(responses[3]["result"]["text"], source);
        assert_eq!(
            responses[3]["result"]["excerpt_sha256"],
            hash(source.as_bytes())
        );
        assert_eq!(
            responses[5]["result"]["view"]["origin"]["path"],
            "index.html"
        );
        assert_eq!(responses[6]["ok"], false);
        assert_eq!(
            responses[7]["result"]["view"]["origin"]["url"],
            "https://example.com/a"
        );
        assert_eq!(responses[8]["result"]["active_tab"], 2);
        assert_eq!(responses[9]["result"]["active_tab"], 1);
        assert_eq!(responses[10]["revision"], 6);
        assert_eq!(responses[10]["ok"], false);
        assert_eq!(responses[11]["result"]["active_tab"], 2);
        assert_eq!(responses[12]["error"], "invalid_request");
        Ok(())
    }

    struct Fake {
        calls: usize,
        wrong_url: bool,
        deny: bool,
    }

    impl Transport for Fake {
        fn page(&mut self, url: &str, media: &str) -> io::Result<Vec<u8>> {
            self.calls += 1;
            if self.deny {
                return Err(failure("denied"));
            }
            let text = if media == "text/html" {
                "<p>text</p>"
            } else {
                "text"
            };
            Ok(serde_json::to_vec(&json!({
                "schema":1,"type":if media == "text/html" {"reviewed_remote_html_source"} else {"reviewed_remote_plain_text"},
                "trust":"untrusted_data","media":media,
                "url":if self.wrong_url {"https://example.org/other"} else {url},
                "text":text,"sha256":hash(text.as_bytes()),"body_bytes":text.len(),
                "http_bytes":text.len()+100,"transport_evidence":"1".repeat(64),
                "extraction":if media == "text/html" {json!({"status":"lexical_source_only","more":false,"runs":[]})} else {Value::Null}
            }))?)
        }

        fn search(&mut self, endpoint: &str, query: &str) -> io::Result<Vec<u8>> {
            self.calls += 1;
            let provider =
                json!({"results":[{"url":"https://example.com/a","title":"A"}]}).to_string();
            Ok(serde_json::to_vec(&json!({
                "schema":1,"type":"reviewed_search_results","provider":"searxng","trust":"untrusted_data",
                "endpoint":endpoint,"query":query,
                "url":ai_tool_broker::web_policy::browser::reviewed::search::search_url(endpoint, query)?,
                "sha256":hash(provider.as_bytes()),"body_bytes":provider.len(),
                "http_bytes":provider.len()+100,"transport_evidence":"1".repeat(64),
                "provider_json":provider,"results":[{"provider_index":0,"url":"https://example.com/a","title":"A","snippet":"","trust":"untrusted_data","page_fetched":false}],"more":false
            }))?)
        }
    }

    #[test]
    fn online_commands_bind_selection_and_reload_without_implicit_navigation()
    -> Result<(), Box<dyn std::error::Error>> {
        let dir = tempfile::tempdir()?;
        let scope = Scope {
            owner: OwnerId::parse("owner").map_err(|_| failure("owner"))?,
            workspace: WorkspaceId::parse("ws").map_err(|_| failure("ws"))?,
            project: None,
            conversation: Some(ConversationId::parse("chat").map_err(|_| failure("chat"))?),
        };
        let mut model = Workbench::new(scope.clone());
        let mut transport = Fake {
            calls: 0,
            wrong_url: false,
            deny: false,
        };
        let invoke = |model: &mut Workbench, transport: &mut Fake, value: Value| {
            dispatch(
                model,
                &scope,
                dir.path(),
                serde_json::from_value(value)?,
                transport,
            )
        };
        assert!(
            invoke(
                &mut model,
                &mut transport,
                json!({"revision":1,"command":{"op":"online_reload"}})
            )
            .is_err()
        );
        assert_eq!(transport.calls, 0);
        invoke(
            &mut model,
            &mut transport,
            json!({"revision":0,"command":{"op":"online_search","endpoint":"https://search.example.com/search","query":"rust"}}),
        )?;
        assert!(
            invoke(
                &mut model,
                &mut transport,
                json!({"revision":1,"command":{"op":"online_result","index":3}})
            )
            .is_err()
        );
        assert_eq!(transport.calls, 1);
        transport.wrong_url = true;
        assert!(
            invoke(
                &mut model,
                &mut transport,
                json!({"revision":1,"command":{"op":"online_result","index":0}})
            )
            .is_err()
        );
        assert_eq!(model.revision(), 1);
        transport.wrong_url = false;
        invoke(
            &mut model,
            &mut transport,
            json!({"revision":1,"command":{"op":"online_result","index":0}}),
        )?;
        transport.deny = true;
        assert!(
            invoke(
                &mut model,
                &mut transport,
                json!({"revision":2,"command":{"op":"online_reload"}})
            )
            .is_err()
        );
        assert_eq!(model.revision(), 2);
        transport.deny = false;
        let view = invoke(
            &mut model,
            &mut transport,
            json!({"revision":2,"command":{"op":"online_reload"}}),
        )?;
        assert_eq!(view["view"]["origin"]["url"], "https://example.com/a");
        assert_eq!(view["tabs"][0]["can_back"], true);
        invoke(
            &mut model,
            &mut transport,
            json!({"revision":3,"command":{"op":"back"}}),
        )?;
        assert_eq!(model.view(&scope, 4)?["type"], "imported_search_results");
        assert_eq!(transport.calls, 5);
        let mut offline = Offline;
        assert!(
            dispatch(
                &mut model,
                &scope,
                dir.path(),
                Request {
                    revision: 4,
                    command: Command::OnlineReload {}
                },
                &mut offline
            )
            .is_err()
        );
        assert_eq!(model.revision(), 4);
        Ok(())
    }
}
