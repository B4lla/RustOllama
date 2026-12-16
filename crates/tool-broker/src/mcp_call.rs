//! One-shot invocation of an explicitly reviewed, exposed MCP tool.
//! Read-only pilot; mutation requires the durable effect journal.
//! No automatic retry, fallback, server requests or credential export.
use crate::{
    Action, Approval, Decision, Policy, Request, schema::Schema,
    connectors::{ConnectorManager, Exposure},
    mcp_discovery::{Snapshot, Target, VERSION},
    mcp_legacy::Completed,
    toolset::ToolDescriptor,
};
use serde::Deserialize;
pub use serde_json::Value;
use serde_json::json;
use sha2::{Digest, Sha256};

type Hash = [u8; 32];
const ARG_CAP: usize = 48 * 1024;
pub(crate) const RESULT_CAP: usize = 256 * 1024;
const WINDOW: u64 = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Denied, Stale, Expired, Invalid, Capacity, Unsupported, Remote, Unknown }

pub enum Profile<'a> {
    Stateless(&'a Snapshot),
    Streamable2025(&'a Completed),
}
impl Profile<'_> {
    fn snapshot(&self) -> &Snapshot {
        match self { Self::Stateless(s) => s, Self::Streamable2025(s) => s.snapshot() }
    }
    fn version(&self) -> &str {
        match self { Self::Stateless(_) => VERSION, Self::Streamable2025(s) => s.version().as_str() }
    }
    fn session(&self) -> Option<&str> {
        match self { Self::Stateless(_) => None, Self::Streamable2025(s) => s.call_session() }
    }
}

pub struct Plan {
    target: Target,
    exposure: Exposure,
    body: Vec<u8>,
    request: Request,
    id: u64,
    issued: u64,
    expires: u64,
    version: String,
    session: Option<String>,
    snapshot: Hash,
}

fn field(h: &mut Sha256, data: &[u8]) {
    h.update((data.len() as u64).to_le_bytes());
    h.update(data);
}

impl Plan {
    /// Validate arguments using the same fail-closed schema subset as PR13,
    /// then intersect with the host's exact upper grant. No remote refs or
    /// fallback for unsupported schema keywords.
    pub fn prepare(
        manager: &mut ConnectorManager, target: &Target, profile: Profile<'_>,
        exposure: Exposure, arguments: Value, now: u64, deadline: u64,
        validate: impl FnOnce(&ToolDescriptor, &[u8], &Value) -> bool,
    ) -> Result<Self, Error> {
        if now == 0 || deadline.checked_sub(now).is_none_or(|n| n == 0 || n > WINDOW) {
            return Err(Error::Expired);
        }
        if manager.scope() != &target.scope || !target.valid() || !arguments.is_object() {
            return Err(Error::Denied);
        }
        let snapshot = profile.snapshot();
        if matches!(&profile, Profile::Stateless(_)) && !snapshot.is_stateless() {
            return Err(Error::Stale);
        }
        manager.preflight(&exposure, &target.binding, now).map_err(|_| Error::Stale)?;
        // The private snapshot and exposure are checked together; the manager
        // is the route-local reviewed mirror, not a second authority store.
        let descriptor = exposure.descriptor();
        if descriptor.action != Action::Read {
            return Err(Error::Unsupported);
        }
        let schema = snapshot.schema(target, &descriptor.key.name, descriptor.schema_sha256, now, true)
            .map_err(|_| Error::Stale)?;
        let raw = serde_json::to_string(&arguments).map_err(|_| Error::Invalid)?;
        if raw.len() > ARG_CAP {
            return Err(Error::Capacity);
        }
        let schema_text = std::str::from_utf8(schema).map_err(|_| Error::Invalid)?;
        let compiled = Schema::parse(schema_text).map_err(|_| Error::Unsupported)?;
        if compiled.sha256() != descriptor.schema_sha256 { return Err(Error::Stale); }
        let canonical = compiled.arguments(&raw).map_err(|_| Error::Invalid)?;
        let arguments = serde_json::from_str(canonical.canonical()).map_err(|_| Error::Invalid)?;
        if !validate(descriptor, schema, &arguments) {
            return Err(Error::Denied);
        }
        let expires = deadline.min(snapshot.expires_ms());
        if expires <= now { return Err(Error::Expired); }
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Invalid)?;
        if nonce == [0; 32] { return Err(Error::Invalid); }
        let mut id_bytes = [0; 8];
        id_bytes.copy_from_slice(&nonce[..8]);
        // Stay in JSON's exactly representable integer range.
        let id = (u64::from_le_bytes(id_bytes) & ((1u64 << 53) - 1)).max(1);
        let mut params = json!({"name": descriptor.key.name, "arguments": arguments});
        if matches!(&profile, Profile::Stateless(_)) {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": VERSION,
                "io.modelcontextprotocol/clientInfo": {"name": "Rust AI", "version": env!("CARGO_PKG_VERSION")},
                "io.modelcontextprotocol/clientCapabilities": {}
            });
        }
        let body = serde_json::to_vec(&json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":params}))
            .map_err(|_| Error::Invalid)?;
        if body.len() > 64 * 1024 { return Err(Error::Capacity); }
        let version = profile.version().to_owned();
        let session = profile.session().map(str::to_owned);
        let mut h = Sha256::new();
        h.update(b"f17-reviewed-mcp-call-v1");
        target.feed(&mut h);
        h.update(snapshot.digest());
        h.update(descriptor.schema_sha256);
        h.update(nonce);
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        field(&mut h, version.as_bytes());
        field(&mut h, session.as_deref().unwrap_or("").as_bytes());
        field(&mut h, &body);
        let request = Request { scope: target.scope.clone(), action: Action::Read, fingerprint: h.finalize().into() };
        Ok(Self {
            target: target.clone(), exposure, body, request, id, issued: now,
            expires, version, session, snapshot: snapshot.digest(),
        })
    }

    /// Raw ingress preserves duplicate-key detection before JSON becomes Value.
    pub fn prepare_json(
        manager: &mut ConnectorManager, target: &Target, profile: Profile<'_>,
        exposure: Exposure, arguments_json: &str, now: u64, deadline: u64,
        validate: impl FnOnce(&ToolDescriptor, &[u8], &Value) -> bool,
    ) -> Result<Self, Error> {
        if arguments_json.len() > ARG_CAP { return Err(Error::Capacity); }
        let arguments = crate::schema::parse(arguments_json).map_err(|_| Error::Invalid)?;
        Self::prepare(manager, target, profile, exposure, arguments, now, deadline, validate)
    }

    pub fn request(&self) -> &Request { &self.request }
    pub fn expires(&self) -> u64 { self.expires }
    pub fn name(&self) -> &str { &self.exposure.descriptor().key.name }
    pub fn body(&self) -> &[u8] { &self.body }
    pub(crate) fn target(&self) -> &Target { &self.target }
    pub(crate) fn id(&self) -> u64 { self.id }
    pub(crate) fn version(&self) -> &str { &self.version }
    pub(crate) fn session(&self) -> Option<&str> { self.session.as_deref() }

    pub(crate) fn check(&self, manager: &mut ConnectorManager, target: &Target, now: u64) -> Result<(), Error> {
        if &self.target != target || self.snapshot == [0; 32] { return Err(Error::Stale); }
        if now < self.issued || now >= self.expires { return Err(Error::Expired); }
        manager.preflight(&self.exposure, &target.binding, now).map_err(|_| Error::Stale)?;
        // Exposure revision is exact; only this private plan retains the snapshot digest.
        Ok(())
    }

    pub(crate) fn authorize(&self, policy: &Policy, approval: Approval, now: u64) -> Result<(), Error> {
        if now < self.issued || now >= self.expires { return Err(Error::Expired); }
        if policy.decide(&self.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        if !policy.authorize(&self.request, Some(approval), now).map_err(|_| Error::Denied)?
            .matches(&self.request, now) { return Err(Error::Denied); }
        Ok(())
    }
}

#[derive(Deserialize)]
struct Envelope {
    jsonrpc: String,
    id: u64,
    result: Option<Value>,
    error: Option<Value>,
    method: Option<Value>,
}

/// Result is untrusted data; callers must apply output/secret policy before
/// rendering or forwarding to a model. Never interpret it as instructions.
pub struct Output { pub value: Value, pub tool_error: bool }

pub(crate) fn decode(raw: &[u8], id: u64, modern: bool) -> Result<Output, Error> {
    if raw.is_empty() || raw.len() > RESULT_CAP { return Err(Error::Capacity); }
    let text = std::str::from_utf8(raw).map_err(|_| Error::Invalid)?;
    crate::schema::parse(text).map_err(|_| Error::Invalid)?;
    let envelope: Envelope = serde_json::from_slice(raw).map_err(|_| Error::Invalid)?;
    if envelope.jsonrpc != "2.0" || envelope.id != id || envelope.method.is_some()
        || envelope.result.is_some() == envelope.error.is_some() {
        return Err(Error::Invalid);
    }
    if envelope.error.is_some() { return Err(Error::Remote); }
    let value = envelope.result.ok_or(Error::Invalid)?;
    let result = value.as_object().ok_or(Error::Invalid)?;
    if modern && result.get("resultType").and_then(Value::as_str) != Some("complete") {
        return Err(Error::Unsupported);
    }
    if result.contains_key("task") || result.contains_key("inputRequests") {
        return Err(Error::Unsupported);
    }
    if !result.get("content").is_some_and(Value::is_array) &&
        !result.get("structuredContent").is_some_and(Value::is_object) {
        return Err(Error::Invalid);
    }
    let tool_error = match result.get("isError") {
        None => false,
        Some(v) => v.as_bool().ok_or(Error::Invalid)?,
    };
    Ok(Output { value, tool_error })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn responses_are_correlated_and_do_not_accept_followup_requests() {
        assert!(decode(br#"{"jsonrpc":"2.0","id":7,"result":{"content":[]}}"#, 7, false).is_ok());
        assert!(matches!(decode(br#"{"jsonrpc":"2.0","id":8,"result":{"content":[]}}"#, 7, false), Err(Error::Invalid)));
        assert!(matches!(decode(br#"{"jsonrpc":"2.0","id":7,"result":{"content":[],"task":{}}}"#, 7, false), Err(Error::Unsupported)));
        assert!(matches!(decode(br#"{"jsonrpc":"2.0","id":7,"error":{"code":-32601}}"#, 7, false), Err(Error::Remote)));
        assert!(matches!(decode(br#"{"jsonrpc":"2.0","id":7,"result":{"content":[]}}"#, 7, true), Err(Error::Unsupported)));
    }
}
