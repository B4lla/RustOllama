//! Transport-independent LSP client for an explicitly authorized server.
//! No process launch, network, automatic installation or server-initiated writes.
use super::{Error, MAX_FILE, Result, as_text, digest};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    io::{BufRead, Write},
};

const MAX_FRAME: usize = 8 * MAX_FILE;
const MAX_HEADER: usize = 4096;
const MAX_PENDING: usize = 64;
const MAX_DOCS: usize = 8;

pub fn write_lsp_frame(out: &mut impl Write, message: &Value) -> Result<()> {
    let bytes = serde_json::to_vec(message)?;
    if bytes.len() > MAX_FRAME {
        return Err(Error::Limit);
    }
    write!(out, "Content-Length: {}\r\n\r\n", bytes.len())?;
    out.write_all(&bytes)?;
    out.flush()?;
    Ok(())
}

pub fn read_lsp_frame(input: &mut impl BufRead) -> Result<Value> {
    let mut header = Vec::new();
    while !header.ends_with(b"\r\n\r\n") {
        if header.len() >= MAX_HEADER {
            return Err(Error::Limit);
        }
        let mut byte = [0];
        input.read_exact(&mut byte)?;
        header.push(byte[0]);
    }
    let text = std::str::from_utf8(&header).map_err(|_| Error::Unsupported)?;
    let mut length = None;
    for line in text[..text.len() - 4].split("\r\n") {
        let (key, value) = line.split_once(':').ok_or(Error::Unsupported)?;
        if key.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            if length.is_some() || value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Error::Unsupported);
            }
            length = Some(value.parse::<usize>().map_err(|_| Error::Limit)?);
        } else if !key.eq_ignore_ascii_case("Content-Type") {
            return Err(Error::Unsupported);
        }
    }
    let len = length.ok_or(Error::Unsupported)?;
    if len == 0 || len > MAX_FRAME {
        return Err(Error::Limit);
    }
    let mut bytes = vec![0; len];
    input.read_exact(&mut bytes)?;
    let value: Value = serde_json::from_slice(&bytes)?;
    if !value.is_object() || value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(Error::Unsupported);
    }
    Ok(value)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LspPosition {
    pub line: u32,
    pub character: u32,
}

// An LSP line may end with LF, CRLF or CR. Return content end and
// the following line's start (None for the last line).
fn line_bounds(text: &str, start: usize) -> (usize, Option<usize>) {
    match text[start..].find(['\r', '\n']) {
        None => (text.len(), None),
        Some(relative) => {
            let end = start + relative;
            let width = if text[end..].starts_with("\r\n") {
                2
            } else {
                1
            };
            (end, Some(end + width))
        }
    }
}

/// UTF-16 offsets; CRLF and surrogate-pair interiors are rejected.
pub fn byte_to_position(text: &str, offset: usize) -> Result<LspPosition> {
    if text.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    as_text(text.as_bytes())?;
    if offset > text.len() || !text.is_char_boundary(offset) {
        return Err(Error::Conflict);
    }
    let mut start = 0;
    let mut line = 0_u32;
    loop {
        let (end, following) = line_bounds(text, start);
        if offset <= end {
            return Ok(LspPosition {
                line,
                character: text[start..offset].encode_utf16().count() as u32,
            });
        }
        let next = following.ok_or(Error::Conflict)?;
        if offset < next {
            return Err(Error::Conflict);
        }
        start = next;
        line += 1;
    }
}

pub fn position_to_byte(text: &str, pos: LspPosition) -> Result<usize> {
    if text.len() > MAX_FILE {
        return Err(Error::Limit);
    }
    as_text(text.as_bytes())?;
    let mut start = 0;
    for _ in 0..pos.line {
        start = line_bounds(text, start).1.ok_or(Error::Conflict)?;
    }
    let (end, _) = line_bounds(text, start);
    let line = &text[start..end];
    let mut units = 0_u32;
    for (byte, ch) in line.char_indices() {
        if units == pos.character {
            return Ok(start + byte);
        }
        units += ch.len_utf16() as u32;
        if units > pos.character {
            return Err(Error::Conflict);
        }
    }
    if units == pos.character {
        Ok(end)
    } else {
        Err(Error::Conflict)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LspState {
    New,
    Initializing,
    AwaitingInitialized,
    Ready,
    ShuttingDown,
    Stopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LspReply {
    Initialized,
    Shutdown,
    Result {
        id: u64,
        method: String,
        uri: String,
        version: i32,
        value: Value,
    },
    ServerError {
        id: u64,
        value: Value,
    },
    Stale {
        id: u64,
    },
    Diagnostics {
        uri: String,
        version: i32,
        diagnostics: Value,
    },
    IgnoredNotification,
    RejectServerRequest {
        response: Value,
    },
}
struct Document {
    version: i32,
    sha256: String,
    text: String,
}
struct Pending {
    method: String,
    document: Option<(String, i32)>,
}

pub struct LspClient {
    state: LspState,
    next_id: u64,
    next_version: i32,
    pending: BTreeMap<u64, Pending>,
    docs: BTreeMap<String, Document>,
    full_sync: bool,
    completion: bool,
    definition: bool,
    hover: bool,
}

impl Default for LspClient {
    fn default() -> Self {
        Self {
            state: LspState::New,
            next_id: 1,
            next_version: 1,
            pending: BTreeMap::new(),
            docs: BTreeMap::new(),
            full_sync: false,
            completion: false,
            definition: false,
            hover: false,
        }
    }
}

fn notification(method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","method":method,"params":params})
}

fn uri_ok(uri: &str) -> bool {
    uri.starts_with("file:///")
        && uri.len() <= 4096
        && !uri.chars().any(|c| c.is_control() || c.is_whitespace())
}

fn enabled(v: Option<&Value>) -> bool {
    v.is_some_and(|v| v.as_bool() == Some(true) || v.is_object())
}

impl LspClient {
    pub fn state(&self) -> LspState {
        self.state
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        document: Option<(String, i32)>,
    ) -> Result<Value> {
        if self.pending.len() >= MAX_PENDING {
            return Err(Error::Limit);
        }
        let id = self.next_id;
        self.next_id = id.checked_add(1).ok_or(Error::Limit)?;
        self.pending.insert(
            id,
            Pending {
                method: method.into(),
                document,
            },
        );
        Ok(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
    }

    pub fn initialize(&mut self, root_uri: &str) -> Result<Value> {
        if self.state != LspState::New || !uri_ok(root_uri) {
            return Err(Error::Conflict);
        }
        let message = self.request(
            "initialize",
            json!({
                "processId":null,"rootUri":root_uri,
                "capabilities":{"general":{"positionEncodings":["utf-16"]},
                "textDocument":{"publishDiagnostics":{"versionSupport":true}}}
            }),
            None,
        )?;
        self.state = LspState::Initializing;
        Ok(message)
    }

    pub fn initialized(&mut self) -> Result<Value> {
        if self.state != LspState::AwaitingInitialized {
            return Err(Error::Conflict);
        }
        self.state = LspState::Ready;
        Ok(notification("initialized", json!({})))
    }

    pub fn open(&mut self, uri: &str, language_id: &str, text: String) -> Result<Value> {
        if self.state != LspState::Ready
            || !self.full_sync
            || !uri_ok(uri)
            || language_id.is_empty()
            || language_id.len() > 64
            || self.docs.contains_key(uri)
        {
            return Err(Error::Conflict);
        }
        if text.len() > MAX_FILE || self.docs.len() >= MAX_DOCS {
            return Err(Error::Limit);
        }
        as_text(text.as_bytes())?;
        let version = self.next_version;
        self.next_version = version.checked_add(1).ok_or(Error::Limit)?;
        let message = notification(
            "textDocument/didOpen",
            json!({"textDocument":{
            "uri":uri,"languageId":language_id,"version":version,"text":text}}),
        );
        self.docs.insert(
            uri.into(),
            Document {
                version,
                sha256: digest(text.as_bytes()),
                text,
            },
        );
        Ok(message)
    }

    pub fn change(&mut self, uri: &str, expected: &str, text: String) -> Result<Value> {
        if self.state != LspState::Ready || !self.full_sync {
            return Err(Error::Conflict);
        }
        if text.len() > MAX_FILE {
            return Err(Error::Limit);
        }
        as_text(text.as_bytes())?;
        let doc = self.docs.get_mut(uri).ok_or(Error::Conflict)?;
        if doc.sha256 != expected {
            return Err(Error::Conflict);
        }
        let version = self.next_version;
        self.next_version = version.checked_add(1).ok_or(Error::Limit)?;
        let message = notification(
            "textDocument/didChange",
            json!({"textDocument":{"uri":uri,"version":version},
            "contentChanges":[{"text":text}]}),
        );
        *doc = Document {
            version,
            sha256: digest(text.as_bytes()),
            text,
        };
        Ok(message)
    }

    pub fn query(&mut self, method: &str, uri: &str, expected: &str, byte: usize) -> Result<Value> {
        if self.state != LspState::Ready
            || !match method {
                "textDocument/completion" => self.completion,
                "textDocument/definition" => self.definition,
                "textDocument/hover" => self.hover,
                _ => false,
            }
        {
            return Err(Error::Unsupported);
        }
        let doc = self.docs.get(uri).ok_or(Error::Conflict)?;
        if doc.sha256 != expected {
            return Err(Error::Conflict);
        }
        let pos = byte_to_position(&doc.text, byte)?;
        self.request(
            method,
            json!({"textDocument":{"uri":uri},"position":pos}),
            Some((uri.into(), doc.version)),
        )
    }

    pub fn close(&mut self, uri: &str) -> Result<Value> {
        if self.state != LspState::Ready || self.docs.remove(uri).is_none() {
            return Err(Error::Conflict);
        }
        Ok(notification(
            "textDocument/didClose",
            json!({"textDocument":{"uri":uri}}),
        ))
    }

    pub fn cancel(&mut self, id: u64) -> Result<Value> {
        if self.pending.get(&id).is_none_or(|p| p.document.is_none()) {
            return Err(Error::Conflict);
        }
        self.pending.remove(&id);
        Ok(notification("$/cancelRequest", json!({"id":id})))
    }

    pub fn shutdown(&mut self) -> Result<Value> {
        if self.state != LspState::Ready || !self.docs.is_empty() || !self.pending.is_empty() {
            return Err(Error::Conflict);
        }
        let message = self.request("shutdown", Value::Null, None)?;
        self.state = LspState::ShuttingDown;
        Ok(message)
    }

    pub fn exit(&self) -> Result<Value> {
        if self.state != LspState::Stopped {
            return Err(Error::Conflict);
        }
        Ok(json!({"jsonrpc":"2.0","method":"exit"}))
    }

    /// Transport failure makes the whole session unusable; no replay.
    pub fn fail(&mut self) {
        self.state = LspState::Failed;
        self.pending.clear();
        self.docs.clear();
    }

    pub fn receive(&mut self, value: Value) -> Result<LspReply> {
        if value.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Err(Error::Unsupported);
        }
        if let Some(method) = value.get("method").and_then(Value::as_str) {
            if let Some(id) = value.get("id") {
                if !(id.is_string() || id.is_i64() || id.is_u64()) {
                    return Err(Error::Unsupported);
                }
                return Ok(LspReply::RejectServerRequest {
                    response: json!({"jsonrpc":"2.0","id":id,
                    "error":{"code":-32601,"message":"Unsupported server request"}}),
                });
            }
            if method == "textDocument/publishDiagnostics" && self.state == LspState::Ready {
                let p = value.get("params").ok_or(Error::Unsupported)?;
                let uri = p
                    .get("uri")
                    .and_then(Value::as_str)
                    .ok_or(Error::Unsupported)?;
                let version = p.get("version").and_then(Value::as_i64);
                if let Some(doc) = self.docs.get(uri) {
                    if version == Some(i64::from(doc.version)) {
                        let diagnostics = p
                            .get("diagnostics")
                            .filter(|v| v.is_array())
                            .ok_or(Error::Unsupported)?;
                        return Ok(LspReply::Diagnostics {
                            uri: uri.into(),
                            version: doc.version,
                            diagnostics: diagnostics.clone(),
                        });
                    }
                }
            }
            return Ok(LspReply::IgnoredNotification);
        }
        let id = value
            .get("id")
            .and_then(Value::as_u64)
            .ok_or(Error::Unsupported)?;
        let (result, error) = (value.get("result"), value.get("error"));
        if result.is_some() == error.is_some() {
            return Err(Error::Unsupported);
        }
        let Some(p) = self.pending.remove(&id) else {
            return Ok(LspReply::Stale { id });
        };
        if let Some((uri, version)) = &p.document {
            if self.docs.get(uri).is_none_or(|d| d.version != *version) {
                return Ok(LspReply::Stale { id });
            }
        }
        if let Some(error) = error {
            if p.document.is_none() {
                self.fail();
            }
            return Ok(LspReply::ServerError {
                id,
                value: error.clone(),
            });
        }
        let result = result.ok_or(Error::Unsupported)?;
        match p.method.as_str() {
            "initialize" => {
                let Some(c) = result.get("capabilities").filter(|v| v.is_object()) else {
                    self.fail();
                    return Err(Error::Unsupported);
                };
                if c.get("positionEncoding")
                    .is_some_and(|v| v.as_str() != Some("utf-16"))
                {
                    self.fail();
                    return Err(Error::Unsupported);
                }
                let sync = c.get("textDocumentSync");
                self.full_sync = sync.is_some_and(|v| {
                    v.as_i64() == Some(1)
                        || (v.get("change").and_then(Value::as_i64) == Some(1)
                            && v.get("openClose").and_then(Value::as_bool) == Some(true))
                });
                self.completion = enabled(c.get("completionProvider"));
                self.definition = enabled(c.get("definitionProvider"));
                self.hover = enabled(c.get("hoverProvider"));
                self.state = LspState::AwaitingInitialized;
                Ok(LspReply::Initialized)
            }
            "shutdown" => {
                if !result.is_null() {
                    self.fail();
                    return Err(Error::Unsupported);
                }
                self.state = LspState::Stopped;
                Ok(LspReply::Shutdown)
            }
            _ => {
                let (uri, version) = p.document.ok_or(Error::Conflict)?;
                Ok(LspReply::Result {
                    id,
                    method: p.method,
                    uri,
                    version,
                    value: result.clone(),
                })
            }
        }
    }
}
