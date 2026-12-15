//! Opt-in local stdio MCP transport for a previously reviewed, read-only
//! catalog. Runs a real direct child, never a shell or model-selected command.
//! The principal host must verify executable provenance, directory ACLs,
//! sandbox/egress, read-only behavior and terminal effects independently.
//! Clearing inherited environment and killing a child is not OS containment.
use super::{Call, Error, Reply, ReplyKind, ReviewedCatalog, SdkSession, Session};
use crate::{Action, schema};
use ai_domain::EvidenceId;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{collections::{BTreeMap, BTreeSet}, future::Future, io::Read,
    path::{Path, PathBuf}, process::Stdio, time::Duration};
use tokio::{io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::{Child, ChildStdin, ChildStdout, Command}, runtime::Runtime};

const CAP: usize = 64 * 1024;
const MAX_EXECUTABLE: u64 = 512 * 1024 * 1024;
const MAX_WINDOW: u64 = 60_000;

/// Trusted manifest material, never from tool arguments. No environment
/// overrides, inherited credential variables or executable lookup by PATH.
pub struct Launch {
    executable: PathBuf,
    cwd: PathBuf,
    argv: Vec<String>,
    executable_sha256: [u8;32],
    target: [u8;32],
}
fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_be_bytes()); h.update(data);
}
impl Launch {
    pub fn new(executable: &Path, cwd: &Path, argv: Vec<String>,
        executable_sha256: [u8;32]) -> Result<Self, Error> {
        if !executable.is_absolute() || !cwd.is_absolute()
            || executable_sha256 == [0;32] || argv.len() > 32
            || argv.iter().any(|a| a.len() > 1024 || a.chars().any(char::is_control)) {
            return Err(Error::Invalid);
        }
        let executable = executable.canonicalize().map_err(|_| Error::Invalid)?;
        let cwd = cwd.canonicalize().map_err(|_| Error::Invalid)?;
        if !executable.is_file() || !cwd.is_dir() { return Err(Error::Invalid); }
        // No interpreter scripts or shell scripts on Windows. The host
        // separately approves the native executable and every argument.
        #[cfg(windows)]
        if !executable.extension().and_then(|v| v.to_str()).is_some_and(|v| v.eq_ignore_ascii_case("exe")) {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        h.update(b"rustollama.mcp.stdio.target.v1");
        field(&mut h, executable.as_os_str().as_encoded_bytes());
        field(&mut h, cwd.as_os_str().as_encoded_bytes());
        h.update(executable_sha256);
        h.update((argv.len() as u64).to_be_bytes());
        for arg in &argv { field(&mut h, arg.as_bytes()); }
        let target = h.finalize().into();
        Ok(Self { executable, cwd, argv, executable_sha256, target })
    }
    pub fn executable(&self) -> &Path { &self.executable }
    pub fn cwd(&self) -> &Path { &self.cwd }
    pub fn argv(&self) -> &[String] { &self.argv }
    pub fn target_sha256(&self) -> [u8;32] { self.target }
    fn verify(&self) -> Result<(), Error> {
        let mut f = std::fs::File::open(&self.executable).map_err(|_| Error::Invalid)?;
        let meta = f.metadata().map_err(|_| Error::Invalid)?;
        if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_EXECUTABLE {
            return Err(Error::Invalid);
        }
        let mut h = Sha256::new();
        let mut buf = [0u8; 16384];
        let mut total = 0u64;
        loop {
            let n = f.read(&mut buf).map_err(|_| Error::Invalid)?;
            if n == 0 { break; }
            total = total.checked_add(n as u64).ok_or(Error::Limit)?;
            if total > MAX_EXECUTABLE { return Err(Error::Limit); }
            h.update(&buf[..n]);
        }
        if total != meta.len() || <[u8;32]>::from(h.finalize()) != self.executable_sha256 {
            return Err(Error::Stale);
        }
        // This is a digest check, not an atomic open/exec or ACL guarantee.
        Ok(())
    }
}

/// Principal-local authority, not a wire API. None means revoke/stop.
/// The host must authenticate identity/lease and enforce process containment,
/// review the launch and independently establish effects resolution. No raw
/// tool results or credential bytes cross this interface.
pub trait Authority {
    fn current(&mut self, session: &Session) -> Option<u64>;
    fn approve_launch(&mut self, session: &Session, launch: &Launch, deadline: u64) -> bool;
    fn terminal_evidence(&mut self, session: &Session, fingerprint: [u8;32],
        is_error: bool, deadline: u64) -> Option<EvidenceId>;
}

struct Fence { last: u64, deadline: u64, blocked: bool }
impl Fence {
    fn new(now: u64, deadline: u64) -> Result<Self, Error> {
        if deadline.checked_sub(now).is_none_or(|d| d == 0 || d > MAX_WINDOW) {
            return Err(Error::Stale);
        }
        Ok(Self { last: now, deadline, blocked: false })
    }
    fn check(&mut self, now: Option<u64>) -> bool {
        if self.blocked { return false; }
        let Some(now) = now else { self.blocked = true; return false; };
        if now < self.last || now >= self.deadline { self.blocked = true; return false; }
        self.last = now; true
    }
}
async fn guarded<T>(future: impl Future<Output = Result<T, Error>>,
    mut checkpoint: impl FnMut() -> bool, timeout: Duration) -> Result<T, Error> {
    if !checkpoint() || timeout.is_zero() { return Err(Error::Stale); }
    let timer = tokio::time::sleep(timeout);
    tokio::pin!(timer);
    tokio::pin!(future);
    loop {
        tokio::select! {
            biased;
            _ = &mut timer => return Err(Error::Stale),
            result = &mut future => {
                if !checkpoint() { return Err(Error::Stale); }
                return result;
            }
            _ = tokio::time::sleep(Duration::from_millis(20)) => {
                if !checkpoint() { return Err(Error::Stale); }
            }
        }
    }
}
async fn send(input: &mut ChildStdin, value: &Value) -> Result<(), Error> {
    let mut bytes = serde_json::to_vec(value).map_err(|_| Error::Invalid)?;
    if bytes.len() >= CAP { return Err(Error::Limit); }
    bytes.push(b'\n');
    input.write_all(&bytes).await.map_err(|_| Error::Closed)?;
    input.flush().await.map_err(|_| Error::Closed)
}
async fn frame(output: &mut BufReader<ChildStdout>) -> Result<Value, Error> {
    let mut bytes = Vec::new();
    loop {
        let chunk = output.fill_buf().await.map_err(|_| Error::Closed)?;
        if chunk.is_empty() { return Err(Error::Closed); }
        let end = chunk.iter().position(|&b| b == b'\n');
        let n = end.map_or(chunk.len(), |i| i + 1);
        if n > CAP.saturating_sub(bytes.len()) { return Err(Error::Limit); }
        bytes.extend_from_slice(&chunk[..n]);
        output.consume(n);
        if end.is_some() { break; }
    }
    let raw = std::str::from_utf8(&bytes).map_err(|_| Error::Invalid)?;
    schema::parse(raw).map_err(|_| Error::Invalid)
}
fn response(value: Value, id: &str) -> Result<Value, Error> {
    let mut obj = match value { Value::Object(o) => o, _ => return Err(Error::Invalid) };
    // No server-originated requests, notifications, error-as-success,
    // alternate IDs, batch responses or unknown envelope fields.
    if obj.remove("jsonrpc").as_ref().and_then(Value::as_str) != Some("2.0")
        || obj.remove("id").as_ref().and_then(Value::as_str) != Some(id)
        || obj.len() != 1 {
        return Err(Error::Invalid);
    }
    let result = obj.remove("result").ok_or(Error::Invalid)?;
    if !result.is_object() { return Err(Error::Invalid); }
    Ok(result)
}
async fn exchange(input: &mut ChildStdin, output: &mut BufReader<ChildStdout>,
    request: Value, id: &str) -> Result<Value, Error> {
    send(input, &request).await?;
    response(frame(output).await?, id)
}
fn request(id: &str, method: &str, params: Value) -> Value {
    json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})
}
fn initialize(result: &Value, version: &str) -> Result<(), Error> {
    if result.get("protocolVersion").and_then(Value::as_str) != Some(version)
        || !result.get("capabilities").and_then(|v| v.get("tools")).is_some_and(Value::is_object)
        || !result.get("serverInfo").is_some_and(Value::is_object) {
        return Err(Error::Stale);
    }
    Ok(())
}
#[derive(Clone)]
struct Shape { input: Value, output: Option<Value> }
fn shapes(catalog: &ReviewedCatalog) -> Result<BTreeMap<String,Shape>, Error> {
    let mut out = BTreeMap::new();
    for d in catalog.descriptors() {
        if d.action != Action::Read { return Err(Error::Invalid); }
        let input = catalog.input_schema(&d.key).ok_or(Error::Invalid)?;
        let tool = catalog.tools.iter().find(|t| t.key == d.key).ok_or(Error::Invalid)?;
        let shape = Shape {
            input: schema::parse(input).map_err(|_| Error::Invalid)?,
            output: tool.output_schema.as_deref().map(schema::parse).transpose().map_err(|_| Error::Invalid)?,
        };
        if out.insert(d.key.name.clone(), shape).is_some() { return Err(Error::Invalid); }
    }
    Ok(out)
}
fn verify_tools(result: &Value, reviewed: &BTreeMap<String,Shape>) -> Result<(), Error> {
    let obj = result.as_object().ok_or(Error::Invalid)?;
    if obj.keys().any(|k| k != "tools") { return Err(Error::Invalid); }
    let tools = obj.get("tools").and_then(Value::as_array).ok_or(Error::Invalid)?;
    // Single complete page only. Reject extra or missing tools; never
    // silently accept drift or use unreviewed server annotations as grants.
    if tools.len() != reviewed.len() { return Err(Error::Stale); }
    let mut seen = BTreeSet::new();
    for tool in tools {
        let name = tool.get("name").and_then(Value::as_str).ok_or(Error::Invalid)?;
        let shape = reviewed.get(name).ok_or(Error::Stale)?;
        if !seen.insert(name) || tool.get("inputSchema") != Some(&shape.input)
            || tool.get("outputSchema") != shape.output.as_ref() {
            return Err(Error::Stale);
        }
    }
    Ok(())
}
fn normalize(result: Value, cap: usize) -> Result<(bool, Vec<u8>), Error> {
    let mut obj = match result { Value::Object(o) => o, _ => return Err(Error::Invalid) };
    if obj.keys().any(|k| !matches!(k.as_str(), "content" | "structuredContent" | "isError")) {
        return Err(Error::Invalid);
    }
    let is_error = match obj.remove("isError") {
        None => false, Some(Value::Bool(v)) => v, _ => return Err(Error::Invalid),
    };
    if !obj.get("content").is_some_and(Value::is_array) { return Err(Error::Invalid); }
    let bytes = serde_json::to_vec(&obj).map_err(|_| Error::Invalid)?;
    if bytes.len() > cap.min(CAP) { return Err(Error::Limit); }
    Ok((is_error, bytes))
}
fn wire_id(id: [u8;32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in id { let _ = write!(s, "{b:02x}"); }
    s
}

/// One physical direct child. Blocking host thread only; no nested Tokio
/// runtime. Kill/reap is best effort, never proof that descendants or side
/// effects stopped. Any uncertain operation permanently closes this session.
pub struct StdioSession<A: Authority> {
    session: Session,
    authority: A,
    runtime: Option<Runtime>,
    child: Child,
    input: ChildStdin,
    output: BufReader<ChildStdout>,
    names: BTreeSet<String>,
    used: BTreeSet<[u8;32]>,
    last: u64,
    closed: bool,
}
impl<A: Authority> StdioSession<A> {
    pub fn launch(catalog: &ReviewedCatalog, launch: Launch, mut authority: A,
        deadline: u64) -> Result<Self, Error> {
        if tokio::runtime::Handle::try_current().is_ok() { return Err(Error::Invalid); }
        let session = catalog.session().clone();
        if catalog.transport_kind() != crate::connectors::Transport::LocalStdio
            || session.binding.target_sha256 != launch.target_sha256()
            || !matches!(session.protocol_revision.as_str(), "2025-06-18" | "2025-11-25") {
            return Err(Error::Invalid);
        }
        let reviewed = shapes(catalog)?;
        let now = authority.current(&session).ok_or(Error::Stale)?;
        let mut fence = Fence::new(now, deadline)?;
        if !authority.approve_launch(&session, &launch, deadline)
            || !fence.check(authority.current(&session)) { return Err(Error::Stale); }
        launch.verify()?;
        if !fence.check(authority.current(&session)) { return Err(Error::Stale); }
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_| Error::Invalid)?;
        let mut child = runtime.block_on(async {
            let mut command = Command::new(&launch.executable);
            command.args(&launch.argv).current_dir(&launch.cwd).env_clear()
                .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
                .kill_on_drop(true);
            command.spawn().map_err(|_| Error::Closed)
        })?;
        let input = child.stdin.take().ok_or(Error::Closed)?;
        let output = BufReader::new(child.stdout.take().ok_or(Error::Closed)?);
        let mut this = Self { session, authority, runtime:Some(runtime), child, input, output,
            names: reviewed.keys().cloned().collect(), used: BTreeSet::new(), last: fence.last, closed: false };
        let outcome = this.negotiate(&reviewed, &mut fence);
        this.last = fence.last;
        if let Err(e) = outcome { this.stop(); return Err(e); }
        Ok(this)
    }
    fn negotiate(&mut self, reviewed: &BTreeMap<String,Shape>, fence: &mut Fence) -> Result<(), Error> {
        let session = &self.session;
        let authority = &mut self.authority;
        let input = &mut self.input;
        let output = &mut self.output;
        let timeout = Duration::from_millis(fence.deadline.saturating_sub(fence.last));
        self.runtime.as_ref().ok_or(Error::Closed)?.block_on(guarded(async {
            let result = exchange(input, output, request("init", "initialize",
                json!({"protocolVersion":session.protocol_revision,"capabilities":{},
                    "clientInfo":{"name":"Rust AI","version":env!("CARGO_PKG_VERSION")}})), "init").await?;
            initialize(&result, &session.protocol_revision)?;
            send(input, &json!({"jsonrpc":"2.0","method":"notifications/initialized"})).await?;
            let result = exchange(input, output, request("list", "tools/list", json!({})), "list").await?;
            verify_tools(&result, reviewed)
        }, || fence.check(authority.current(session)), timeout))
    }
    fn stop(&mut self) {
        if self.closed { return; }
        self.closed = true;
        let _ = self.child.start_kill();
        if tokio::runtime::Handle::try_current().is_err() {
            let child = &mut self.child;
            if let Some(runtime)=&self.runtime{
                runtime.block_on(async {
                    let _ = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
                });
            }
        }
    }
    fn run_call(&mut self, call: &mut Call<'_>) -> Result<Reply, Error> {
        if self.closed || tokio::runtime::Handle::try_current().is_ok()
            || call.session != &self.session || !self.names.contains(call.name)
            || call.request_id == [0;32] || self.used.len() >= super::MAX_CALLS
            || self.used.contains(&call.request_id) || !call.checkpoint()
            || self.child.try_wait().map_err(|_| Error::Closed)?.is_some() {
            return Err(Error::Stale);
        }
        let now = self.authority.current(&self.session).ok_or(Error::Stale)?;
        if now < self.last { return Err(Error::Stale); }
        let mut fence = Fence::new(now, call.deadline_ms)?;
        let arguments = schema::parse(call.arguments).map_err(|_| Error::Invalid)?;
        if !arguments.is_object() { return Err(Error::Invalid); }
        self.used.insert(call.request_id);
        let id = wire_id(call.request_id);
        let body = request(&id, "tools/call", json!({"name":call.name,"arguments":arguments}));
        let timeout = Duration::from_millis(fence.deadline - fence.last);
        let result = {
            let session = &self.session;
            let authority = &mut self.authority;
            let input = &mut self.input;
            let output = &mut self.output;
            self.runtime.as_ref().ok_or(Error::Closed)?.block_on(guarded(exchange(input, output, body, &id),
                || call.checkpoint() && fence.check(authority.current(session)), timeout))?
        };
        let (is_error, output) = normalize(result, call.max_output_bytes)?;
        // A server result or successful read is NOT evidence of clean effects.
        let evidence = self.authority.terminal_evidence(&self.session, call.request_id, is_error, call.deadline_ms)
            .ok_or(Error::Stale)?;
        if !call.checkpoint() || !fence.check(self.authority.current(&self.session)) {
            return Err(Error::Stale);
        }
        self.last = fence.last;
        Ok(Reply { incarnation:self.session.incarnation, request_id:call.request_id,
            kind:ReplyKind::Result { is_error, output }, evidence, effects_resolved:true })
    }
}
impl<A: Authority> SdkSession for StdioSession<A> {
    fn live(&self) -> Result<Session, Error> {
        if self.closed { Err(Error::Closed) } else { Ok(self.session.clone()) }
    }
    fn call_once(&mut self, mut call: Call<'_>) -> Result<Reply, Error> {
        let result = self.run_call(&mut call);
        if result.is_err() { self.stop(); }
        result
    }
    fn quarantine(&mut self, _: [u8;32]) { self.stop(); }
}
impl<A: Authority> Drop for StdioSession<A> {
    fn drop(&mut self) {
        self.stop();
        if let Some(runtime)=self.runtime.take(){
            if tokio::runtime::Handle::try_current().is_ok(){runtime.shutdown_background();}
            else{drop(runtime);}
        }
        // A kill request (especially on an async drop) is not evidence
        // of exit or containment. The host still owes terminal evidence.
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn exact_envelopes_and_normalized_results() {
        let ok = json!({"jsonrpc":"2.0","id":"a","result":{"content":[],"isError":false}});
        let (err, body) = normalize(response(ok,"a").unwrap(),CAP).unwrap();
        assert!(!err);
        assert_eq!(body,br#"{"content":[]}"#);
        for bad in [
            json!({"jsonrpc":"2.0","id":"b","result":{"content":[]}}),
            json!({"jsonrpc":"2.0","id":"a","error":{"code":-1}}),
            json!({"jsonrpc":"2.0","id":"a","result":{},"method":"sampling/createMessage"}),
            json!([{"jsonrpc":"2.0","id":"a","result":{}}]),
        ] { assert!(response(bad,"a").is_err()); }
        assert!(normalize(json!({"content":[],"task":{}}),CAP).is_err());
    }
    #[test]
    fn reviewed_catalog_drift_is_denied() {
        let shape = Shape {input:json!({"type":"object","properties":{},"additionalProperties":false}),output:None};
        let reviewed = BTreeMap::from([("read".to_owned(),shape.clone())]);
        let ok = json!({"tools":[{"name":"read","inputSchema":shape.input}]});
        assert!(verify_tools(&ok,&reviewed).is_ok());
        let mut extra = ok.clone(); extra["nextCursor"] = json!("next");
        assert!(verify_tools(&extra,&reviewed).is_err());
        let mut changed = ok.clone(); changed["tools"][0]["inputSchema"]["additionalProperties"] = json!(true);
        assert!(verify_tools(&changed,&reviewed).is_err());
        let mut output = ok.clone(); output["tools"][0]["outputSchema"] = json!({"type":"object"});
        assert!(verify_tools(&output,&reviewed).is_err());
        assert!(verify_tools(&json!({"tools":[]}),&reviewed).is_err());
    }
    #[test]
    fn clock_and_deadline_are_strict() {
        assert!(Fence::new(0,MAX_WINDOW+1).is_err());
        let mut f = Fence::new(100,200).unwrap();
        assert!(f.check(Some(101)));
        assert!(!f.check(Some(100)));
        assert!(!f.check(Some(102)));
        assert!(!f.check(Some(200)));
        assert!(!f.check(None));
    }
}
