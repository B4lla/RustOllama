//! MCP 2026-07-28 stateless tools/list subset. No tool invocation,
//! server-initiated input requests, SSE, legacy handshake or auto-fallback.
//! Schema/description are untrusted; annotations never confer permission.
use crate::{
    Action, Approval, Decision, Policy, Request, Scope,
    connectors::{Binding, ConnectorManager, Manifest, Transport},
    toolset::{ToolDescriptor, ToolKey},
};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub type Hash = [u8; 32];
pub const VERSION: &str = "2026-07-28";
const MAX_PAGE: usize = 256 * 1024;
const MAX_TOTAL: usize = 2 * 1024 * 1024;
const MAX_SCHEMA: usize = 64 * 1024;
const MAX_TOOLS: usize = 256;
const MAX_PAGES: usize = 16;
const MAX_TTL: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Expired,
    Capacity,
    Parse,
    Duplicate,
    Incomplete,
    Unsupported,
    Transport,
    Cancelled,
    Manager,
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub scope: Scope,
    pub binding: Binding,
    pub account_epoch: u64,
    pub endpoint: String,
    pub authorization: Hash,
    pub manifest: Manifest,
}
impl Target {
    pub(super) fn valid(&self) -> bool {
        self.scope.conversation.is_some()
            && self.account_epoch > 0
            && self.authorization != [0; 32]
            && self.binding.manifest_sha256 == self.manifest.manifest_sha256
            && self.binding.key.connector == self.manifest.connector
            && self.manifest.transport == Transport::RemoteHttp
            && crate::marketplace_catalog::url(&self.endpoint)
            && self.binding.policy_revision > 0
            && self.binding.target_sha256 != [0; 32]
    }
    pub(super) fn feed(&self, h: &mut Sha256) {
        for s in [
            self.scope.owner.as_str(),
            self.scope.workspace.as_str(),
            self.scope.project.as_ref().map_or("", |p| p.as_str()),
            self.scope.conversation.as_ref().map_or("", |c| c.as_str()),
            &self.binding.key.connector,
            &self.binding.key.account,
            &self.manifest.version,
            &self.endpoint,
        ] {
            field(h, s.as_bytes());
        }
        h.update(self.binding.manifest_sha256);
        h.update(self.binding.target_sha256);
        h.update(self.binding.policy_revision.to_le_bytes());
        h.update(self.account_epoch.to_le_bytes());
        h.update(self.authorization);
        h.update([match self.binding.environment {
            crate::connectors::Environment::Development => 1,
            crate::connectors::Environment::Test => 2,
            crate::connectors::Environment::Production => 3,
        }]);
    }
}
/// Exact request JSON; cursor and request bytes must not enter logs.
pub struct Page {
    target: Target,
    epoch: Hash,
    id: u64,
    body: Vec<u8>,
    request: Request,
}
impl Page {
    pub fn endpoint(&self) -> &str {
        &self.target.endpoint
    }
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn target(&self) -> &Target {
        &self.target
    }
    pub fn body(&self) -> &[u8] {
        &self.body
    }
    pub fn request(&self) -> &Request {
        &self.request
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
struct WirePage {
    result_type: String,
    tools: Vec<WireTool>,
    next_cursor: Option<String>,
    ttl_ms: Option<u64>,
    cache_scope: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WireTool {
    name: String,
    description: Option<String>,
    input_schema: Value,
}
#[derive(Clone)]
struct Tool {
    name: String,
    description: Option<String>,
    schema: Vec<u8>,
    digest: Hash,
}
pub struct Candidate<'a> {
    pub name: &'a str,
    pub description: Option<&'a str>,
    pub schema_hash: Hash,
}
pub struct Session {
    target: Target,
    epoch: Hash,
    issued: u64,
    last: u64,
    deadline: u64,
    expires: u64,
    cursor: Option<String>,
    seen: BTreeSet<String>,
    pages: usize,
    bytes: usize,
    transport: Option<TransportObservation>,
    tools: BTreeMap<String, Tool>,
    finished: bool,
    failed: bool,
}
impl Session {
    /// Begin only after live installed/account/ACL verification. Withdraw
    /// previous account observation before rediscovery, even if it fails.
    pub fn start(
        manager: &mut ConnectorManager,
        target: Target,
        epoch: Hash,
        now: u64,
        deadline: u64,
        host_authorized: bool,
    ) -> Result<Self, Error> {
        if !host_authorized
            || manager.scope() != &target.scope
            || !target.valid()
            || epoch == [0; 32]
        {
            return Err(Error::Denied);
        }
        if deadline
            .checked_sub(now)
            .is_none_or(|n| n == 0 || n > MAX_TTL)
        {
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
            epoch,
            issued: now,
            last: now,
            deadline,
            expires: deadline,
            cursor: None,
            seen: BTreeSet::new(),
            pages: 0,
            bytes: 0,
            transport:None,
            tools: BTreeMap::new(),
            finished: false,
            failed: false,
        })
    }
    fn check(&self, live: &Target, now: u64) -> Result<(), Error> {
        if live != &self.target || now < self.last {
            return Err(Error::Stale);
        }
        if now >= self.deadline || now >= self.expires {
            return Err(Error::Expired);
        }
        if self.failed || self.finished {
            return Err(Error::Incomplete);
        }
        Ok(())
    }
    pub fn next(&self, live: &Target, now: u64) -> Result<Page, Error> {
        self.check(live, now)?;
        if self.pages >= MAX_PAGES {
            return Err(Error::Capacity);
        }
        let id = self.pages as u64 + 1;
        let mut params = json!({"_meta":{"io.modelcontextprotocol/protocolVersion":VERSION,
            "io.modelcontextprotocol/clientInfo":{"name":"Rust AI","version":"0.0.51"},
            "io.modelcontextprotocol/clientCapabilities":{}}});
        if let Some(c) = &self.cursor {
            params["cursor"] = json!(c);
        }
        let body = serde_json::to_vec(
            &json!({"jsonrpc":"2.0","id":id,"method":"tools/list","params":params}),
        )
        .map_err(|_| Error::Parse)?;
        let mut h = Sha256::new();
        h.update(b"f17-mcp-tools-list-v1");
        self.target.feed(&mut h);
        h.update(self.epoch);
        h.update(self.issued.to_le_bytes());
        h.update(self.deadline.to_le_bytes());
        h.update(id.to_le_bytes());
        h.update(hash(&body));
        let request = Request {
            scope: self.target.scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        };
        Ok(Page {
            target: self.target.clone(),
            epoch: self.epoch,
            id,
            body,
            request,
        })
    }
    pub fn validate_page(&self, page: &Page, live: &Target, now: u64) -> Result<(), Error> {
        self.check(live, now)?;
        let expected = self.next(live, now)?;
        if page.target != *live
            || page.epoch != self.epoch
            || page.id != expected.id
            || page.body != expected.body
            || page.request != expected.request
        {
            return Err(Error::Denied);
        }
        Ok(())
    }
    pub fn accept(
        &mut self,
        page: Page,
        raw: &[u8],
        live: &Target,
        now: u64,
        verified_transport: bool,
    ) -> Result<bool, Error> {
        if !verified_transport {
            return Err(Error::Denied);
        }
        self.validate_page(&page, live, now)?;
        let result = self.ingest(page.id, raw, now);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    /// Only the checked HTTPS transport can attach this observation.
    /// Mixing a declared/test page with actual HTTPS cannot mint a
    /// complete transport chain.
    #[cfg(feature="mcp-http-lab")]
    pub(crate) fn accept_http(&mut self,page:Page,raw:&[u8],live:&Target,now:u64,
        observed:Hash,received:u64)->Result<bool,Error>{
        let prior=self.transport;
        if observed==[0;32]||received==0||received>256*1024
            ||prior.map_or(0,|p|p.pages)!=self.pages{
            self.failed=true;return Err(Error::Transport);
        }
        let done=self.accept(page,raw,live,now,true)?;
        let mut h=Sha256::new();h.update(b"rustollama.mcp.https.pages.v1");
        h.update(prior.map_or([0;32],|p|p.digest));h.update(observed);
        h.update((self.pages as u64).to_be_bytes());
        let total=prior.map_or(0,|p|p.received_bytes).checked_add(received).ok_or(Error::Capacity)?;
        self.transport=Some(TransportObservation{digest:h.finalize().into(),pages:self.pages,received_bytes:total});
        Ok(done)
    }
    fn ingest(&mut self, id: u64, raw: &[u8], now: u64) -> Result<bool, Error> {
        let total = self.bytes.checked_add(raw.len()).ok_or(Error::Capacity)?;
        if raw.is_empty() || raw.len() > MAX_PAGE || total > MAX_TOTAL {
            return Err(Error::Capacity);
        }
        let e: Envelope = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if e.jsonrpc != "2.0" || e.id != id {
            return Err(Error::Invalid);
        }
        if e.error.is_some() {
            return Err(Error::Unsupported);
        }
        let r: WirePage = serde_json::from_value(e.result.ok_or(Error::Parse)?)
            .map_err(|_| Error::Unsupported)?;
        if r.result_type != "complete"
            || r.cache_scope
                .as_deref()
                .is_some_and(|s| !matches!(s, "public" | "private"))
        {
            return Err(Error::Unsupported);
        }
        // No cache sharing across accounts even if public. Zero/absent TTL
        // means no usable exposure in this bounded discovery profile.
        let ttl = r
            .ttl_ms
            .filter(|n| *n > 0)
            .ok_or(Error::Expired)?
            .min(MAX_TTL);
        let expires = self
            .expires
            .min(now.checked_add(ttl).ok_or(Error::Capacity)?);
        if r.tools.len() > MAX_TOOLS
            || self
                .tools
                .len()
                .checked_add(r.tools.len())
                .is_none_or(|n| n > MAX_TOOLS)
        {
            return Err(Error::Capacity);
        }
        let cursor = r.next_cursor.filter(|s| !s.is_empty());
        if cursor.as_ref().is_some_and(|s| {
            s.len() > 512
                || s.chars().any(char::is_control)
                || self.seen.contains(s)
                || r.tools.is_empty()
        }) {
            return Err(Error::Invalid);
        }
        let mut next = BTreeMap::new();
        for t in r.tools {
            if !crate::marketplace_catalog::part(&t.name)
                || t.description
                    .as_ref()
                    .is_some_and(|s| s.len() > 512 || s.chars().any(char::is_control))
                || !t.input_schema.is_object()
            {
                return Err(Error::Invalid);
            }
            let schema = serde_json::to_vec(&t.input_schema).map_err(|_| Error::Parse)?;
            if schema.len() > MAX_SCHEMA {
                return Err(Error::Capacity);
            }
            let name = t.name;
            let digest = hash(&schema);
            if self.tools.contains_key(&name)
                || next
                    .insert(
                        name.clone(),
                        Tool {
                            name,
                            description: t.description,
                            schema,
                            digest,
                        },
                    )
                    .is_some()
            {
                return Err(Error::Duplicate);
            }
        }
        if let Some(c) = &cursor {
            self.seen.insert(c.clone());
        }
        self.tools.extend(next);
        self.bytes = total;
        self.pages += 1;
        self.last = now;
        self.expires = expires;
        self.cursor = cursor;
        self.finished = self.cursor.is_none();
        if !self.finished && (self.pages >= MAX_PAGES || self.tools.len() >= MAX_TOOLS) {
            return Err(Error::Capacity);
        }
        Ok(self.finished)
    }
    pub(crate) fn abort_transport(&mut self) {
        self.failed = true;
    }
    pub fn finish(self, live: &Target, now: u64) -> Result<Snapshot, Error> {
        if live != &self.target || now < self.last {
            return Err(Error::Stale);
        }
        if self.failed || !self.finished {
            return Err(Error::Incomplete);
        }
        if now >= self.deadline || now >= self.expires {
            return Err(Error::Expired);
        }
        let mut h = Sha256::new();
        h.update(b"f17-mcp-discovery-v1");
        self.target.feed(&mut h);
        h.update(self.epoch);
        h.update(self.expires.to_le_bytes());
        for t in self.tools.values() {
            field(&mut h, t.name.as_bytes());
            h.update(t.digest);
            field(&mut h, t.description.as_deref().unwrap_or("").as_bytes());
        }
        Ok(Snapshot {
            target: self.target,
            expires: self.expires,
            observed: now,
            tools: self.tools,
            digest: h.finalize().into(),
            stateless:true,
            transport:self.transport.filter(|p|p.pages==self.pages&&p.pages>0),
        })
    }
}
/// Opaque metadata for the complete actual HTTPS page sequence. This
/// records checked transport, not independent proof of remote effects.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct TransportObservation{digest:Hash,pages:usize,received_bytes:u64}
impl TransportObservation{
    pub fn digest(&self)->Hash{self.digest}
    pub fn pages(&self)->usize{self.pages}
    pub fn received_bytes(&self)->u64{self.received_bytes}
}
pub struct Snapshot {
    target: Target,
    expires: u64,
    observed: u64,
    tools: BTreeMap<String, Tool>,
    digest: Hash,
    stateless:bool,
    transport:Option<TransportObservation>,
}
/// Explicit host-reviewed action, not server annotation. Only intersected
/// upper grants are allowed. No automatic exposure, modes start Off.
#[derive(Debug, Clone)]
pub struct ReviewedTool {
    pub name: String,
    pub schema_hash: Hash,
    pub action: Action,
}
impl Snapshot {
    /// Non-secret copy for reviewing a stateless discovery while F18
    /// retains the original result until durable settlement. Never copy
    /// a legacy transport session or change its identity/expiration.
    #[cfg(feature="mcp-broker-custody")]
    pub fn copy_stateless(&self,live:&Target,now:u64)->Result<Self,Error>{
        self.check(live,now)?;
        if !self.stateless{return Err(Error::Unsupported);}
        Ok(Self{target:self.target.clone(),expires:self.expires,observed:self.observed,
            tools:self.tools.clone(),digest:self.digest,stateless:true,transport:self.transport})
    }
    pub fn is_stateless(&self)->bool{self.stateless}
    pub fn transport_observation(&self)->Option<TransportObservation>{self.transport}
    pub fn digest(&self) -> Hash {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires
    }
    pub fn candidates(&self, live: &Target, now: u64) -> Result<Vec<Candidate<'_>>, Error> {
        self.check(live, now)?;
        Ok(self
            .tools
            .values()
            .map(|t| Candidate {
                name: &t.name,
                description: t.description.as_deref(),
                schema_hash: t.digest,
            })
            .collect())
    }
    fn check(&self, live: &Target, now: u64) -> Result<(), Error> {
        if live != &self.target || now < self.observed {
            return Err(Error::Stale);
        }
        if now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    pub fn schema(
        &self,
        live: &Target,
        name: &str,
        digest: Hash,
        now: u64,
        host_authorized: bool,
    ) -> Result<&[u8], Error> {
        self.check(live, now)?;
        if !host_authorized {
            return Err(Error::Denied);
        }
        let t = self.tools.get(name).ok_or(Error::Invalid)?;
        if t.digest != digest {
            return Err(Error::Stale);
        }
        Ok(&t.schema)
    }
    pub fn publish(
        &self,
        manager: &mut ConnectorManager,
        live: &Target,
        reviewed: &[ReviewedTool],
        expected: Hash,
        now: u64,
        upper_grants_verified: bool,
    ) -> Result<(), Error> {
        self.publish_until(
            manager,
            live,
            reviewed,
            expected,
            now,
            self.expires,
            upper_grants_verified,
        )
    }
    /// Bound tool observations by the live credential lifetime as well as
    /// the discovery TTL. No grant or invocation is inferred from this cap.
    pub fn publish_until(
        &self,
        manager: &mut ConnectorManager,
        live: &Target,
        reviewed: &[ReviewedTool],
        expected: Hash,
        now: u64,
        credential_expires: u64,
        upper_grants_verified: bool,
    ) -> Result<(), Error> {
        self.check(live, now)?;
        if credential_expires <= now {
            return Err(Error::Expired);
        }
        if !upper_grants_verified
            || expected != self.digest
            || manager.scope() != &self.target.scope
            || reviewed.len() > MAX_TOOLS
        {
            return Err(Error::Denied);
        }
        if !manager.installed().any(|m| m == &self.target.manifest) {
            return Err(Error::Stale);
        }
        let mut seen = BTreeSet::new();
        let mut descriptors = Vec::new();
        for r in reviewed {
            if !seen.insert(&r.name) {
                return Err(Error::Duplicate);
            }
            let t = self.tools.get(&r.name).ok_or(Error::Invalid)?;
            if t.digest != r.schema_hash {
                return Err(Error::Stale);
            }
            descriptors.push(ToolDescriptor {
                key: ToolKey {
                    connector: self.target.binding.key.connector.clone(),
                    account: self.target.binding.key.account.clone(),
                    name: r.name.clone(),
                    version: self.target.manifest.version.clone(),
                },
                description: t
                    .description
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| r.name.clone()),
                schema_sha256: t.digest,
                action: r.action,
            });
        }
        manager
            .observe_connection(
                self.target.binding.clone(),
                descriptors,
                now,
                self.expires.min(credential_expires),
            )
            .map_err(|_| Error::Manager)
    }
}
/// Separate user review for exact page/target, then a DNS and POST-specific
/// approval in transport. No authorization inherited from discovery.
pub fn approve_page(
    page: &Page,
    policy: &Policy,
    now: u64,
    expires: u64,
    confirmed: bool,
) -> Result<Approval, Error> {
    if !confirmed
        || policy.decide(page.request()) != Decision::Ask
        || expires
            .checked_sub(now)
            .is_none_or(|n| n == 0 || n > 60_000)
    {
        return Err(Error::Denied);
    }
    policy
        .approve(page.request(), now, expires)
        .map_err(|_| Error::Denied)
}

/// Shared reviewed publication path, after explicit legacy handshake.
/// Legacy session and protocol are included in the snapshot digest.
pub(super) fn legacy_snapshot(
    target: Target,
    session: Hash,
    expires: u64,
    observed: u64,
    raw: BTreeMap<String, (Option<String>, Vec<u8>)>,
) -> Snapshot {
    let mut h = Sha256::new();
    h.update(b"f17-mcp-legacy-discovery-v1");
    target.feed(&mut h);
    h.update(session);
    h.update(expires.to_le_bytes());
    let tools = raw
        .into_iter()
        .map(|(name, (description, schema))| {
            let digest = hash(&schema);
            field(&mut h, name.as_bytes());
            h.update(digest);
            field(&mut h, description.as_deref().unwrap_or("").as_bytes());
            (
                name.clone(),
                Tool {
                    name,
                    description,
                    schema,
                    digest,
                },
            )
        })
        .collect();
    Snapshot {
        target,
        expires,
        observed,
        tools,
        digest: h.finalize().into(),
        stateless:false,
        transport:None,
    }
}
