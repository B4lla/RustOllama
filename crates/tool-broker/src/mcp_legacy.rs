//! Explicit Streamable HTTP MCP 2025 handshake profile. No automatic
//! downgrade, GET SSE, reconnection, server requests or tool invocation.
use crate::{
    Action, Request,
    connectors::ConnectorManager,
    mcp_discovery::{self, Snapshot, Target},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub mod close;
pub type Hash = [u8; 32];
const TTL: u64 = 300_000;
const PAGE: usize = 256 * 1024;
const TOTAL: usize = 2 * 1024 * 1024;
const TOOLS: usize = 256;
const PAGES: usize = 16;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    June2025,
    November2025,
}
impl Version {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::June2025 => "2025-06-18",
            Self::November2025 => "2025-11-25",
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Expired,
    Capacity,
    Parse,
    Unsupported,
    Duplicate,
    Incomplete,
    Manager,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Initialize,
    Initialized,
    Tools,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Initialize,
    Initialized,
    Tools,
    Complete,
    Failed,
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn valid_session(s: &str) -> bool {
    !s.is_empty() && s.len() <= 256 && s.bytes().all(|b| (33..=126).contains(&b))
}
/// Session ID is deliberately not Debug or serializable. Only transport
/// inside this crate can access it, not model-facing review surfaces.
pub struct Page {
    target: Target,
    version: Version,
    epoch: Hash,
    step: Step,
    id: Option<u64>,
    session: Option<String>,
    body: Vec<u8>,
    request: Request,
}
impl Page {
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn endpoint(&self) -> &str {
        &self.target.endpoint
    }
    pub fn version(&self) -> Version {
        self.version
    }
    pub fn step(&self) -> Step {
        self.step
    }
    pub fn id(&self) -> Option<u64> {
        self.id
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub(crate) fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }
}
#[derive(Deserialize)]
struct Envelope {
    jsonrpc: String,
    id: u64,
    result: Option<Value>,
    error: Option<Value>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Initialized {
    protocol_version: String,
    capabilities: Value,
    server_info: ServerInfo,
}
#[derive(Deserialize)]
struct ServerInfo {
    name: String,
    version: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ToolPage {
    tools: Vec<WireTool>,
    next_cursor: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTool {
    name: String,
    description: Option<String>,
    input_schema: Value,
}
pub struct Session {
    target: Target,
    version: Version,
    epoch: Hash,
    issued: u64,
    last: u64,
    deadline: u64,
    stage: Stage,
    session: Option<String>,
    cursor: Option<String>,
    seen: BTreeSet<String>,
    pages: usize,
    bytes: usize,
    tools: BTreeMap<String, (Option<String>, Vec<u8>)>,
}
impl Session {
    /// Host must select exactly one legacy version before dispatch. Old
    /// observations are withdrawn; failures never fall back to another.
    pub fn start(
        manager: &mut ConnectorManager,
        target: Target,
        version: Version,
        epoch: Hash,
        now: u64,
        deadline: u64,
        confirmed: bool,
    ) -> Result<Self, Error> {
        if !confirmed || manager.scope() != &target.scope || !target.valid() || epoch == [0; 32] {
            return Err(Error::Denied);
        }
        if deadline.checked_sub(now).is_none_or(|n| n == 0 || n > TTL) {
            return Err(Error::Expired);
        }
        if !manager.installed().any(|m| m == &target.manifest) {
            return Err(Error::Stale);
        }
        manager
            .disconnect(&target.binding.key)
            .map_err(|_| Error::Manager)?;
        Ok(Self {
            target,
            version,
            epoch,
            issued: now,
            last: now,
            deadline,
            stage: Stage::Initialize,
            session: None,
            cursor: None,
            seen: BTreeSet::new(),
            pages: 0,
            bytes: 0,
            tools: BTreeMap::new(),
        })
    }
    fn check(&self, live: &Target, now: u64) -> Result<(), Error> {
        if live != &self.target || now < self.last {
            return Err(Error::Stale);
        }
        if now >= self.deadline {
            return Err(Error::Expired);
        }
        if matches!(self.stage, Stage::Complete | Stage::Failed) {
            return Err(Error::Incomplete);
        }
        Ok(())
    }
    pub fn next(&self, live: &Target, now: u64) -> Result<Page, Error> {
        self.check(live, now)?;
        let (step, id, body) = match self.stage {
            Stage::Initialize => (
                Step::Initialize,
                Some(1),
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":self.version.as_str(),"capabilities":{},"clientInfo":{"name":"Rust AI","version":env!("CARGO_PKG_VERSION")}}}),
            ),
            Stage::Initialized => (
                Step::Initialized,
                None,
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            ),
            Stage::Tools => {
                if self.pages >= PAGES {
                    return Err(Error::Capacity);
                }
                let id = self.pages as u64 + 2;
                let mut params = json!({});
                if let Some(c) = &self.cursor {
                    params["cursor"] = json!(c);
                }
                (
                    Step::Tools,
                    Some(id),
                    json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params}),
                )
            }
            _ => return Err(Error::Incomplete),
        };
        let body = serde_json::to_vec(&body).map_err(|_| Error::Parse)?;
        let mut h = Sha256::new();
        h.update(b"f17-mcp-legacy-step-v1");
        self.target.feed(&mut h);
        h.update(self.epoch);
        h.update(self.issued.to_le_bytes());
        h.update(self.deadline.to_le_bytes());
        field(&mut h, self.version.as_str().as_bytes());
        h.update([step as u8]);
        h.update(id.unwrap_or(0).to_le_bytes());
        if let Some(s) = &self.session {
            h.update([1]);
            h.update(hash(s.as_bytes()));
        } else {
            h.update([0]);
        }
        h.update(hash(&body));
        let request = Request {
            scope: self.target.scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        };
        Ok(Page {
            target: self.target.clone(),
            version: self.version,
            epoch: self.epoch,
            step,
            id,
            session: self.session.clone(),
            body,
            request,
        })
    }
    pub fn validate_page(&self, p: &Page, live: &Target, now: u64) -> Result<(), Error> {
        let q = self.next(live, now)?;
        if p.target != *live
            || p.version != q.version
            || p.epoch != q.epoch
            || p.step != q.step
            || p.id != q.id
            || p.session != q.session
            || p.body != q.body
            || p.request != q.request
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Fixture/host transport handoff: header must be the actual verified
    /// response header. Real HTTPS adapter supplies it directly.
    pub fn accept(
        &mut self,
        p: Page,
        status: u16,
        session_header: Option<&str>,
        raw: &[u8],
        live: &Target,
        now: u64,
        verified: bool,
    ) -> Result<bool, Error> {
        if !verified {
            return Err(Error::Denied);
        }
        self.validate_page(&p, live, now)?;
        let result = self.ingest(p.step, p.id, status, session_header, raw, now);
        if result.is_err() {
            self.stage = Stage::Failed;
            self.session = None;
        }
        result
    }
    fn ingest(
        &mut self,
        step: Step,
        id: Option<u64>,
        status: u16,
        header: Option<&str>,
        raw: &[u8],
        now: u64,
    ) -> Result<bool, Error> {
        let total = self.bytes.checked_add(raw.len()).ok_or(Error::Capacity)?;
        if raw.len() > PAGE || total > TOTAL {
            return Err(Error::Capacity);
        }
        if header.is_some_and(|s| !valid_session(s)) {
            return Err(Error::Invalid);
        }
        if step != Step::Initialize && header.is_some() && header != self.session.as_deref() {
            return Err(Error::Stale);
        }
        if step == Step::Initialized {
            if status != 202 || !raw.is_empty() {
                return Err(Error::Unsupported);
            }
            self.stage = Stage::Tools;
            self.last = now;
            return Ok(false);
        }
        if status != 200 {
            return Err(Error::Unsupported);
        }
        let envelope: Envelope = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if envelope.jsonrpc != "2.0" || Some(envelope.id) != id || envelope.error.is_some() {
            return Err(Error::Unsupported);
        }
        let result = envelope.result.ok_or(Error::Parse)?;
        if step == Step::Initialize {
            let init: Initialized = serde_json::from_value(result).map_err(|_| Error::Parse)?;
            if init.protocol_version != self.version.as_str()
                || !init.capabilities.get("tools").is_some_and(Value::is_object)
                || init.server_info.name.trim().is_empty()
                || init.server_info.name.len() > 128
                || init.server_info.name.chars().any(char::is_control)
                || init.server_info.version.trim().is_empty()
                || init.server_info.version.len() > 128
                || init.server_info.version.chars().any(char::is_control)
            {
                return Err(Error::Unsupported);
            }
            self.session = header.map(str::to_owned);
            self.stage = Stage::Initialized;
        } else {
            let page: ToolPage = serde_json::from_value(result).map_err(|_| Error::Parse)?;
            if self
                .tools
                .len()
                .checked_add(page.tools.len())
                .is_none_or(|n| n > TOOLS)
            {
                return Err(Error::Capacity);
            }
            let cursor = page.next_cursor.filter(|c| !c.is_empty());
            if cursor.as_ref().is_some_and(|c| {
                c.len() > 512
                    || c.chars().any(char::is_control)
                    || self.seen.contains(c)
                    || page.tools.is_empty()
            }) {
                return Err(Error::Invalid);
            }
            let mut staged = BTreeMap::new();
            for t in page.tools {
                if !crate::marketplace_catalog::part(&t.name)
                    || t.description
                        .as_ref()
                        .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
                    || !t.input_schema.is_object()
                {
                    return Err(Error::Invalid);
                }
                let schema = serde_json::to_vec(&t.input_schema).map_err(|_| Error::Parse)?;
                if schema.len() > 64 * 1024 {
                    return Err(Error::Capacity);
                }
                if self.tools.contains_key(&t.name)
                    || staged.insert(t.name, (t.description, schema)).is_some()
                {
                    return Err(Error::Duplicate);
                }
            }
            if let Some(c) = &cursor {
                self.seen.insert(c.clone());
            }
            self.tools.extend(staged);
            self.pages += 1;
            self.cursor = cursor;
            if self.cursor.is_none() {
                self.stage = Stage::Complete;
            } else if self.pages >= PAGES || self.tools.len() >= TOOLS {
                return Err(Error::Capacity);
            }
        }
        self.bytes = total;
        self.last = now;
        Ok(self.stage == Stage::Complete)
    }
    pub(crate) fn abort_transport(&mut self) {
        self.stage = Stage::Failed;
        self.session = None;
    }
    pub fn finish(self, live: &Target, now: u64) -> Result<Completed, Error> {
        if live != &self.target || now < self.last {
            return Err(Error::Stale);
        }
        if now >= self.deadline {
            return Err(Error::Expired);
        }
        if self.stage != Stage::Complete {
            return Err(Error::Incomplete);
        }
        let mut h = Sha256::new();
        h.update(b"f17-legacy-session-v1");
        h.update(self.epoch);
        field(&mut h, self.version.as_str().as_bytes());
        if let Some(s) = &self.session {
            h.update([1]);
            h.update(hash(s.as_bytes()));
        } else {
            h.update([0]);
        }
        let binding: Hash = h.finalize().into();
        let snapshot = mcp_discovery::legacy_snapshot(
            self.target.clone(),
            binding,
            self.deadline,
            now,
            self.tools,
        );
        Ok(Completed {
            snapshot,
            version: self.version,
            session: self.session,
            target: self.target,
            observed: now,
        })
    }
}
/// Retain this object for the discovery lifetime. Session ID never enters
/// durable cache, logs or model context; later invocation adapter pending.
pub struct Completed {
    snapshot: Snapshot,
    version: Version,
    session: Option<String>,
    target: Target,
    observed: u64,
}
impl Completed {
    pub fn snapshot(&self) -> &Snapshot {
        &self.snapshot
    }
    pub fn version(&self) -> Version {
        self.version
    }
    #[cfg(feature="mcp-authorized-http-lab")]
    pub(crate) fn call_session(&self)->Option<&str>{self.session.as_deref()}
    pub fn stateful(&self) -> bool {
        self.session.is_some()
    }
    /// Consume the snapshot so this handle cannot republish tools after close.
    pub fn prepare_close(
        self,
        live: &Target,
        now: u64,
        host_authorized: bool,
    ) -> Result<Option<close::Plan>, Error> {
        if !host_authorized {
            return Err(Error::Denied);
        }
        if live != &self.target || now < self.observed {
            return Err(Error::Stale);
        }
        self.session
            .map(|s| close::Plan::new(self.target, self.version, s, now))
            .transpose()
    }
}
