//! Local human-owned JSONL adapter for the shared reviewed workbench.
//! No daemon authentication, network access, execution, or approval minting.
use crate::browser_local::{failure, read_file, root, sha};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::{
    local_view::{MAX_FILE_BYTES, RenderKind},
    reviewed::{MAX_RECEIPT_BYTES, workbench::Workbench},
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};
use std::path::Path;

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
    Tabs,
    OpenTab,
    SelectTab { tab: u64 },
    CloseTab { tab: u64 },
    Back,
    Forward,
    Reset,
    ImportPage { path: String, sha256: String },
    ImportSearch { path: String, sha256: String },
    ImportLocal { path: String, kind: String, sha256: String },
    ReloadPage { path: String, sha256: String },
    ReloadSearch { path: String, sha256: String },
    ReloadLocal { path: String, kind: String, sha256: String },
    OpenResult { index: usize, path: String, sha256: String },
    SelectResult { index: usize },
    Page { start: usize, count: usize },
    FindSource { query: String },
    Excerpt { start: usize, count: usize },
    Fragments { query: String },
    Fragment { index: usize },
}

fn checked_file(root: &Path, path: &str, hash: &str, limit: usize) -> io::Result<Vec<u8>> {
    let _ = sha(hash)?;
    read_file(root, path, limit)
}

fn kind(label: &str) -> io::Result<RenderKind> {
    RenderKind::from_label(label).ok_or_else(|| failure("unknown inert document kind"))
}

fn dispatch(
    model: &mut Workbench, scope: &Scope, root: &Path, request: Request,
) -> io::Result<Value> {
    use Command::*;
    let rev = request.revision;
    // Reject stale commands before any file I/O, including failed imports.
    if rev != model.revision() {
        return Err(failure("stale browser revision"));
    }
    let next = match request.command {
        Tabs => return model.tabs_view(scope, rev),
        Page { start, count } => return model.page(scope, rev, start, count),
        FindSource { query } => return model.find_source(scope, rev, &query),
        Excerpt { start, count } => return model.excerpt(scope, rev, start, count),
        Fragments { query } => return model.fragments(scope, rev, &query),
        Fragment { index } => return model.fragment(scope, rev, index),
        SelectResult { index } => return model.select_result(scope, rev, index),
        OpenTab => model.open_tab(scope, rev)?,
        SelectTab { tab } => model.select_tab(scope, rev, tab)?,
        CloseTab { tab } => model.close_tab(scope, rev, tab)?,
        Back => model.back(scope, rev)?,
        Forward => model.forward(scope, rev)?,
        Reset => model.close(scope, rev)?,
        ImportPage { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.import_page(scope, rev, &bytes, &sha256)?
        }
        ImportSearch { path, sha256 } => {
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.import_search(scope, rev, &bytes, &sha256)?
        }
        ImportLocal { path, kind: label, sha256 } => {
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
        ReloadLocal { path, kind: label, sha256 } => {
            let kind = kind(&label)?;
            let bytes = checked_file(root, &path, &sha256, MAX_FILE_BYTES)?;
            model.reload_local(scope, rev, &path, kind, &bytes, &sha256)?
        }
        OpenResult { index, path, sha256 } => {
            // Validate selection before reading a separately reviewed receipt.
            model.select_result(scope, rev, index)?;
            let bytes = checked_file(root, &path, &sha256, MAX_RECEIPT_BYTES)?;
            model.open_result_page(scope, rev, index, &bytes, &sha256)?
        }
    };
    model.tabs_view(scope, next)
}

pub(crate) fn session(
    root_arg: &OsStr, mut input: impl BufRead, mut output: impl Write,
) -> io::Result<()> {
    let root = root(Path::new(root_arg))?;
    // The stdin owner is a local operator, not a remote principal.
    let scope = Scope {
        owner: OwnerId::parse("local-operator").map_err(|_| failure("invalid lab scope"))?,
        workspace: WorkspaceId::parse("f11-lab").map_err(|_| failure("invalid lab scope"))?,
        project: None,
        conversation: Some(ConversationId::parse("reviewed-workbench")
            .map_err(|_| failure("invalid lab scope"))?),
    };
    let mut model = Workbench::new(scope.clone());
    let mut line = Vec::new();
    for seq in 1..=MAX_REQUESTS {
        line.clear();
        let size = (&mut input).take(MAX_COMMAND as u64 + 1).read_until(b'\n', &mut line)?;
        if size == 0 {
            return Ok(());
        }
        if size > MAX_COMMAND {
            return Err(failure("workbench request exceeds size limit"));
        }
        let response = match serde_json::from_slice::<Request>(&line) {
            Ok(request) => match dispatch(&mut model, &scope, &root, request) {
                Ok(value) => json!({"schema":1,"seq":seq,"ok":true,"revision":model.revision(),"result":value}),
                Err(_) => json!({"schema":1,"seq":seq,"ok":false,"revision":model.revision(),"error":"request_rejected"}),
            },
            Err(_) => json!({"schema":1,"seq":seq,"ok":false,"revision":model.revision(),"error":"invalid_request"}),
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
    fn mixed_session_revisions_history_and_exact_source() -> Result<(), Box<dyn std::error::Error>> {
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
        let responses: Vec<Value> = String::from_utf8(out)?.lines()
            .map(serde_json::from_str).collect::<Result<_, _>>()?;
        assert_eq!(responses.len(), 13);
        assert_eq!(responses[2]["result"]["match_lines"], json!([1]));
        assert_eq!(responses[3]["result"]["text"], source);
        assert_eq!(responses[3]["result"]["excerpt_sha256"], hash(source.as_bytes()));
        assert_eq!(responses[5]["result"]["view"]["origin"]["path"], "index.html");
        assert_eq!(responses[6]["ok"], false);
        assert_eq!(responses[7]["result"]["view"]["origin"]["url"], "https://example.com/a");
        assert_eq!(responses[8]["result"]["active_tab"], 2);
        assert_eq!(responses[9]["result"]["active_tab"], 1);
        assert_eq!(responses[10]["revision"], 6);
        assert_eq!(responses[10]["ok"], false);
        assert_eq!(responses[11]["result"]["active_tab"], 2);
        assert_eq!(responses[12]["error"], "invalid_request");
        Ok(())
    }
}
