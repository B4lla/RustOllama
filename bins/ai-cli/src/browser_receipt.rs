//! Import a human-reviewed offline remote receipt. Digest consistency is not
//! authenticity: the receipt is not a signed network or authorization record.
use crate::browser_local::{failure, read_file, root, run_panel_with_origin, sha};
use ai_domain::{ConversationId, OwnerId, WorkspaceId};
use ai_tool_broker::Scope;
use ai_tool_broker::web_policy::browser::local_view::{Document, Panel, RenderKind, digest};
use ai_tool_broker::web_policy::{Limits, RemotePolicy};
use serde::Deserialize;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::{self, BufRead, Write};
use std::path::Path;

const MAX_BODY: usize = 256 * 1024;
const MAX_RECEIPT: usize = 4 * 1024 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    schema: u32,
    #[serde(rename = "type")]
    kind: String,
    trust: String,
    media: String,
    url: String,
    sha256: String,
    text: String,
    http_bytes: usize,
    body_bytes: usize,
    transport_evidence: String,
    extraction: Option<Extraction>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Extraction {
    status: String,
    more: bool,
    runs: Vec<Run>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Run {
    text: String,
    start_byte: usize,
    end_byte: usize,
    sha256: String,
}

struct Fragment {
    run: Run,
    line: usize,
}

pub(crate) struct Origin {
    pub(crate) metadata: Value,
    fragments: Vec<Fragment>,
}

impl Origin {
    pub(crate) fn matches(&self, query: &str) -> Result<Value, &'static str> {
        if query.len() > 128 || query.chars().any(char::is_control) {
            return Err("invalid_query");
        }
        let mut hits = Vec::new();
        let mut more = false;
        for (index, fragment) in self.fragments.iter().enumerate() {
            if !fragment.run.text.contains(query) {
                continue;
            }
            if hits.len() == 32 {
                more = true;
                break;
            }
            hits.push(json!({
                "index":index,"line":fragment.line,"start_byte":fragment.run.start_byte,
                "end_byte":fragment.run.end_byte,"sha256":fragment.run.sha256
            }));
        }
        Ok(json!({"hits":hits,"more":more}))
    }

    pub(crate) fn fragment(&self, index: usize) -> Result<Value, &'static str> {
        let f = self.fragments.get(index).ok_or("invalid_range")?;
        Ok(json!({
            "schema":1,"type":"imported_remote_fragment","trust":"untrusted_data",
            "origin":self.metadata,"index":index,"line":f.line,
            "start_byte":f.run.start_byte,"end_byte":f.run.end_byte,
            "excerpt_sha256":f.run.sha256,"text":f.run.text
        }))
    }
}

pub(crate) fn validate_url(url: &str) -> io::Result<()> {
    let host = url
        .strip_prefix("https://")
        .and_then(|u| u.split_once('/'))
        .map(|(h, _)| h)
        .ok_or_else(|| failure("invalid imported receipt URL"))?;
    let invalid = |_| failure("invalid imported receipt URL");
    let scope = Scope {
        owner: OwnerId::parse("local-operator").map_err(invalid)?,
        workspace: WorkspaceId::parse("f11-lab").map_err(invalid)?,
        project: None,
        conversation: Some(ConversationId::parse("remote-text").map_err(invalid)?),
    };
    let mut policy = RemotePolicy::new(
        scope.clone(),
        vec![host.to_owned()],
        Limits {
            redirects: 0,
            wire_bytes: 1,
            decoded_bytes: 1,
        },
    )
    .map_err(|_| failure("invalid imported receipt URL"))?;
    policy.set_enabled(true);
    policy
        .check_target(&scope, url, 0)
        .map_err(|_| failure("invalid imported receipt URL"))?;
    Ok(())
}

fn parse(bytes: &[u8], expected: [u8; 32], reviewed_hash: &str) -> io::Result<(Panel, Origin)> {
    if digest(bytes) != expected {
        return Err(failure("remote receipt digest mismatch"));
    }
    let r: Receipt =
        serde_json::from_slice(bytes).map_err(|_| failure("invalid remote receipt schema"))?;
    let html = match (r.kind.as_str(), r.media.as_str()) {
        ("reviewed_remote_plain_text", "text/plain") => false,
        ("reviewed_remote_html_source", "text/html") => true,
        _ => return Err(failure("unsupported remote receipt media")),
    };
    let hash = sha(&r.sha256)?;
    if r.schema != 1
        || r.trust != "untrusted_data"
        || r.body_bytes != r.text.len()
        || r.body_bytes > MAX_BODY
        || r.http_bytes <= r.body_bytes
        || r.http_bytes - r.body_bytes > 8192
        || digest(r.text.as_bytes()) != hash
        || sha(&r.transport_evidence)? == [0; 32]
    {
        return Err(failure(
            "remote receipt metadata or source integrity mismatch",
        ));
    }
    validate_url(&r.url)?;
    let path = if html { "remote.html" } else { "remote.txt" };
    let mut fragments = Vec::new();
    let (status, more) = match (html, r.extraction) {
        (false, None) => ("not_applicable".to_owned(), false),
        (true, Some(e)) => {
            if e.runs.len() > 64
                || !matches!(
                    e.status.as_str(),
                    "lexical_source_only" | "unsupported_markup"
                )
                || e.status == "unsupported_markup" && (!e.runs.is_empty() || e.more)
            {
                return Err(failure("invalid reported extraction"));
            }
            let mut end = 0;
            for run in e.runs {
                if run.start_byte < end
                    || run.start_byte >= run.end_byte
                    || run.end_byte - run.start_byte > 8192
                    || r.text.get(run.start_byte..run.end_byte) != Some(run.text.as_str())
                    || digest(run.text.as_bytes()) != sha(&run.sha256)?
                {
                    return Err(failure("reported fragment integrity mismatch"));
                }
                end = run.end_byte;
                let line = r.text.as_bytes()[..run.start_byte]
                    .iter()
                    .filter(|&&b| b == b'\n')
                    .count()
                    + 1;
                fragments.push(Fragment { run, line });
            }
            (e.status, e.more)
        }
        _ => return Err(failure("remote receipt extraction/media mismatch")),
    };
    let metadata = json!({
        "type":"imported_remote_receipt","trust":"untrusted_data",
        "authenticity":"not_authenticated","url":r.url,"media":r.media,"path":path,
        "receipt_sha256":reviewed_hash,"document_sha256":r.sha256,
        "reported_transport_evidence":r.transport_evidence,"extraction_status":status,
        "reported_more":more,"fragment_count":fragments.len()
    });
    let doc = Document::reviewed(
        path.to_owned(),
        if html {
            RenderKind::CodeSource
        } else {
            RenderKind::Text
        },
        r.text.into_bytes(),
        hash,
    )
    .map_err(|e| failure(e.code()))?;
    let panel = Panel::load(vec![doc]).map_err(|e| failure(e.code()))?;
    Ok((
        panel,
        Origin {
            metadata,
            fragments,
        },
    ))
}

pub(crate) fn session(
    root_arg: &OsStr,
    receipt: &OsStr,
    expected: &OsStr,
    input: impl BufRead,
    output: impl Write,
) -> io::Result<()> {
    let root = root(Path::new(root_arg))?;
    let receipt = receipt
        .to_str()
        .ok_or_else(|| failure("invalid receipt name"))?;
    let reviewed = expected
        .to_str()
        .ok_or_else(|| failure("invalid receipt hash"))?;
    let expected = sha(reviewed)?;
    let load = || {
        let bytes = read_file(&root, receipt, MAX_RECEIPT)?;
        parse(&bytes, expected, reviewed)
    };
    let (_, origin) = load()?;
    // Each load, including explicit reload, rechecks the exact receipt bytes.
    // No URL in the receipt is ever used to open a socket.
    run_panel_with_origin(
        || load().map(|(panel, _)| panel),
        Some(&origin),
        input,
        output,
    )
}
