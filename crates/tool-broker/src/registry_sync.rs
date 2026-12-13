//! F17a official Registry v0.1 discovery. Public metadata only; no
//! installation, OAuth, arbitrary registry endpoint, or publisher trust.
//! A bounded complete SEARCH result is not a full registry mirror.
use crate::{Scope, marketplace_catalog as catalog};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub type Hash = [u8; 32];
pub const DOMAIN: &str = "registry.modelcontextprotocol.io";
const BASE: &str = "https://registry.modelcontextprotocol.io/v0.1/servers";
const MAX_PAGE: usize = 512 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;
const MAX_RECORDS: usize = 1024;
const MAX_PAGES: usize = 32;
const MAX_AGE: u64 = 24 * 60 * 60 * 1000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Capacity,
    Parse,
    Incomplete,
    Duplicate,
    Expired,
    Transport,
    Cancelled,
    Catalog(catalog::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Versions {
    Latest,
    All,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Active,
    Deprecated,
    Deleted,
    Unknown,
}
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Key {
    pub name: String,
    pub version: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub key: Key,
    pub digest: Hash,
    pub status: Status,
    pub latest: bool,
    pub title: Option<String>,
    pub description: String,
    pub remote: Option<String>,
    pub packages: usize,
    pub complex_remote: bool,
}
impl Discovery {
    pub fn connector_id(&self) -> String {
        connector_id(&self.key.name)
    }
}
/// Namespace-derived ID, never a URL, avoids slash/dot replacement collisions.
pub fn connector_id(name: &str) -> String {
    let h: Hash = Sha256::digest(name.as_bytes()).into();
    format!(
        "mcp-{}",
        h.iter()
            .map(|b| format!("{b:02x}"))
            .collect::<Vec<_>>()
            .join("")
    )
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn name_valid(s: &str) -> bool {
    let Some((namespace, name)) = s.split_once('/') else {
        return false;
    };
    namespace.contains('.')
        && s.len() <= 256
        && [namespace, name].iter().all(|v| {
            !v.is_empty()
                && *v != "."
                && *v != ".."
                && v.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        })
}
fn text(s: &str, n: usize) -> bool {
    !s.trim().is_empty() && s.len() <= n && !s.chars().any(char::is_control)
}
fn encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}
#[derive(Deserialize)]
struct Wire {
    servers: Vec<WireRecord>,
    metadata: Metadata,
}
#[derive(Deserialize)]
struct WireRecord {
    server: Value,
    #[serde(rename = "_meta")]
    meta: Option<Meta>,
}
#[derive(Deserialize)]
struct Meta {
    #[serde(rename = "io.modelcontextprotocol.registry/official")]
    official: Option<Official>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Official {
    status: String,
    is_latest: Option<bool>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Metadata {
    count: usize,
    next_cursor: Option<String>,
}
#[derive(Deserialize)]
struct Server {
    name: String,
    version: String,
    description: String,
    title: Option<String>,
    #[serde(default)]
    remotes: Vec<Remote>,
    #[serde(default)]
    packages: Vec<Value>,
}
#[derive(Deserialize)]
struct Remote {
    #[serde(rename = "type")]
    kind: String,
    url: String,
    #[serde(default)]
    headers: Vec<Value>,
    #[serde(default)]
    variables: BTreeMap<String, Value>,
}
fn normalize(record: WireRecord) -> Result<Discovery, Error> {
    // Hash entire typed JSON object, not just displayed fields. Metadata
    // may contain untrusted descriptions/defaults; only retain safe subset.
    let digest = hash(&serde_json::to_vec(&record.server).map_err(|_| Error::Parse)?);
    let server: Server = serde_json::from_value(record.server).map_err(|_| Error::Parse)?;
    if !name_valid(&server.name)
        || !text(&server.version, 128)
        || !text(&server.description, 4096)
        || server.title.as_deref().is_some_and(|s| !text(s, 256))
        || server.remotes.len() > 16
        || server.packages.len() > 32
    {
        return Err(Error::Invalid);
    }
    let official = record.meta.and_then(|m| m.official);
    let status = match official.as_ref().map(|m| m.status.as_str()) {
        Some("active") => Status::Active,
        Some("deprecated") => Status::Deprecated,
        Some("deleted") => Status::Deleted,
        _ => Status::Unknown,
    };
    let latest = official.and_then(|m| m.is_latest).unwrap_or(false);
    // Only one uncomplicated Streamable HTTP endpoint is promotable.
    // Header defaults, URL templates and package commands are discarded.
    let remote = if server.remotes.len() == 1 {
        let r = &server.remotes[0];
        if r.kind == "streamable-http"
            && r.headers.is_empty()
            && r.variables.is_empty()
            && catalog::url(&r.url)
        {
            Some(r.url.clone())
        } else {
            None
        }
    } else {
        None
    };
    let complex_remote = !server.remotes.is_empty() && remote.is_none();
    Ok(Discovery {
        key: Key {
            name: server.name,
            version: server.version,
        },
        digest,
        status,
        latest,
        title: server.title,
        description: server.description,
        remote,
        packages: server.packages.len(),
        complex_remote,
    })
}
/// Exact page request, bound to one search/epoch/sequence. No user-supplied
/// endpoint or preconstructed query URL. Do not log cursors or descriptions.
pub struct PageRequest {
    scope: Scope,
    session: Hash,
    sequence: usize,
    url: String,
}
impl PageRequest {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn url(&self) -> &str {
        &self.url
    }
}
pub struct Session {
    scope: Scope,
    epoch: Hash,
    search: String,
    versions: Versions,
    started: u64,
    deadline: u64,
    last: u64,
    page_size: usize,
    pages: usize,
    bytes: usize,
    next: Option<String>,
    seen: BTreeSet<String>,
    records: BTreeMap<Key, Discovery>,
    finished: bool,
    failed: bool,
}
impl Session {
    pub fn start(
        scope: Scope,
        epoch: Hash,
        search: &str,
        versions: Versions,
        page_size: usize,
        now: u64,
        deadline: u64,
    ) -> Result<Self, Error> {
        if scope.conversation.is_none()
            || epoch == [0; 32]
            || !(3..=128).contains(&search.len())
            || search != search.trim()
            || !search
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'-' | b'_' | b' '))
            || !(1..=100).contains(&page_size)
            || deadline
                .checked_sub(now)
                .is_none_or(|d| d == 0 || d > 300_000)
        {
            return Err(Error::Invalid);
        }
        Ok(Self {
            scope,
            epoch,
            search: search.into(),
            versions,
            started: now,
            deadline,
            last: now,
            page_size,
            pages: 0,
            bytes: 0,
            next: None,
            seen: BTreeSet::new(),
            records: BTreeMap::new(),
            finished: false,
            failed: false,
        })
    }
    fn check(&self, scope: &Scope, now: u64) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if now < self.last {
            return Err(Error::Stale);
        }
        if now >= self.deadline {
            return Err(Error::Expired);
        }
        if self.failed || self.finished {
            return Err(Error::Incomplete);
        }
        Ok(())
    }
    pub fn next_request(&self, scope: &Scope, now: u64) -> Result<PageRequest, Error> {
        self.check(scope, now)?;
        if self.pages >= MAX_PAGES {
            return Err(Error::Capacity);
        }
        let mut url = format!(
            "{BASE}?limit={}&include_deleted=true&search={}",
            self.page_size,
            encode(&self.search)
        );
        if self.versions == Versions::Latest {
            url.push_str("&version=latest");
        }
        if let Some(cursor) = &self.next {
            url.push_str("&cursor=");
            url.push_str(&encode(cursor));
        }
        if url.len() > 4096 {
            return Err(Error::Capacity);
        }
        Ok(PageRequest {
            scope: scope.clone(),
            session: self.epoch,
            sequence: self.pages,
            url,
        })
    }
    /// Ingest only bytes supplied by the trusted transport for this page.
    /// A failed page poisons the session; no partial publication or retry.
    pub fn accept(
        &mut self,
        scope: &Scope,
        request: PageRequest,
        raw: &[u8],
        now: u64,
        transport_verified: bool,
    ) -> Result<bool, Error> {
        self.check(scope, now)?;
        let expected = self.next_request(scope, now)?;
        if request.scope != *scope
            || request.session != self.epoch
            || request.sequence != self.pages
            || request.url != expected.url
            || !transport_verified
        {
            return Err(Error::Denied);
        }
        let result = self.accept_inner(raw, now);
        if result.is_err() {
            self.failed = true;
        }
        result
    }
    fn accept_inner(&mut self, raw: &[u8], now: u64) -> Result<bool, Error> {
        let bytes = self.bytes.checked_add(raw.len()).ok_or(Error::Capacity)?;
        if raw.is_empty() || raw.len() > MAX_PAGE || bytes > MAX_TOTAL {
            return Err(Error::Capacity);
        }
        let wire: Wire = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if wire.metadata.count != wire.servers.len() || wire.servers.len() > self.page_size {
            return Err(Error::Invalid);
        }
        if self
            .records
            .len()
            .checked_add(wire.servers.len())
            .is_none_or(|n| n > MAX_RECORDS)
        {
            return Err(Error::Capacity);
        }
        let next = wire.metadata.next_cursor.filter(|s| !s.is_empty());
        if let Some(c) = &next {
            if c.len() > 512
                || c.chars().any(char::is_control)
                || self.seen.contains(c)
                || wire.servers.is_empty()
            {
                return Err(Error::Invalid);
            }
        }
        let mut staged = BTreeMap::new();
        for row in wire.servers {
            let d = normalize(row)?;
            if !d
                .key
                .name
                .to_ascii_lowercase()
                .contains(&self.search.to_ascii_lowercase())
                || (self.versions == Versions::Latest && !d.latest)
            {
                return Err(Error::Invalid);
            }
            if self.records.contains_key(&d.key) || staged.insert(d.key.clone(), d).is_some() {
                return Err(Error::Duplicate);
            }
        }
        if self.versions == Versions::Latest {
            let mut names = BTreeSet::new();
            for key in self.records.keys().chain(staged.keys()) {
                if !names.insert(&key.name) {
                    return Err(Error::Duplicate);
                }
            }
        }
        if let Some(c) = &next {
            self.seen.insert(c.clone());
        }
        self.records.extend(staged);
        self.bytes = bytes;
        self.pages += 1;
        self.last = now;
        self.next = next;
        self.finished = self.next.is_none();
        if !self.finished && (self.pages >= MAX_PAGES || self.records.len() >= MAX_RECORDS) {
            return Err(Error::Capacity);
        }
        Ok(self.finished)
    }
    pub fn finish(self, scope: &Scope, now: u64, expires: u64) -> Result<Snapshot, Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if self.failed || !self.finished {
            return Err(Error::Incomplete);
        }
        if now < self.last
            || now >= self.deadline
            || expires
                .checked_sub(now)
                .is_none_or(|n| n == 0 || n > MAX_AGE)
        {
            return Err(Error::Expired);
        }
        let mut h = Sha256::new();
        h.update(b"f17-registry-snapshot-v1");
        h.update(self.epoch);
        field(&mut h, self.search.as_bytes());
        h.update(self.started.to_le_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        h.update([self.versions as u8]);
        for d in self.records.values() {
            field(&mut h, d.key.name.as_bytes());
            field(&mut h, d.key.version.as_bytes());
            h.update(d.digest);
            h.update([d.status as u8, u8::from(d.latest)]);
        }
        Ok(Snapshot {
            scope: self.scope,
            records: self.records,
            observed: now,
            expires,
            digest: h.finalize().into(),
        })
    }
}
pub struct Snapshot {
    scope: Scope,
    records: BTreeMap<Key, Discovery>,
    observed: u64,
    expires: u64,
    digest: Hash,
}
impl Snapshot {
    pub fn digest(&self) -> Hash {
        self.digest
    }
    pub fn expires(&self) -> u64 {
        self.expires
    }
    pub fn records(&self, scope: &Scope) -> Result<impl Iterator<Item = &Discovery>, Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        Ok(self.records.values())
    }
    pub(super) fn check(&self, scope: &Scope, now: u64) -> Result<(), Error> {
        if scope != &self.scope {
            return Err(Error::Denied);
        }
        if now < self.observed {
            return Err(Error::Stale);
        }
        if now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    /// Extract only reviews from this exact live search for an inert
    /// catalog cache, without changing installed accounts or grants.
    pub fn cache_entries(
        &self,
        scope: &Scope,
        reviewed: Vec<ReviewedRemote>,
        now: u64,
    ) -> Result<Vec<catalog::Entry>, Error> {
        self.check(scope, now)?;
        if reviewed.len() > MAX_RECORDS {
            return Err(Error::Capacity);
        }
        let mut keys = BTreeSet::new();
        let mut entries = Vec::new();
        for r in reviewed {
            if r.snapshot != self.digest
                || r.evidence == [0; 32]
                || catalog::entry_digest(&r.entry).map_err(Error::Catalog)? != r.digest
                || !keys.insert(r.entry.key.clone())
            {
                return Err(Error::Stale);
            }
            entries.push(r.entry);
        }
        Ok(entries)
    }
    /// A listing does not prove endpoint ownership, license or safe tools.
    /// Host must separately verify publisher/endpoint and supply license,
    /// reviewed exact manifest and evidence. No automatic trust promotion.
    pub fn review_remote(
        &self,
        scope: &Scope,
        key: &Key,
        review: RemoteReview<'_>,
        now: u64,
    ) -> Result<ReviewedRemote, Error> {
        self.check(scope, now)?;
        let d = self.records.get(key).ok_or(Error::Invalid)?;
        if d.status != Status::Active
            || d.digest != review.discovery
            || d.remote.as_deref() != Some(review.endpoint)
            || !review.confirmed
            || review.evidence == [0; 32]
            || review.manifest == [0; 32]
        {
            return Err(Error::Denied);
        }
        let entry = catalog::Entry {
            key: catalog::Key {
                id: d.connector_id(),
                version: key.version.clone(),
            },
            publisher: review.publisher.into(),
            license: review.license.into(),
            source: catalog::Origin::Registry,
            homepage: None,
            endpoint: Some(review.endpoint.into()),
            channel: catalog::Channel::RemoteHttp,
            risk: catalog::Risk::Unknown,
            protocol: "mcp".into(),
            artifact_sha256: None,
            manifest_sha256: review.manifest,
            capabilities: Vec::new(),
        };
        let digest = catalog::entry_digest(&entry).map_err(Error::Catalog)?;
        Ok(ReviewedRemote {
            snapshot: self.digest,
            entry,
            digest,
            evidence: review.evidence,
        })
    }
}
pub struct RemoteReview<'a> {
    pub discovery: Hash,
    pub endpoint: &'a str,
    pub publisher: &'a str,
    pub license: &'a str,
    pub manifest: Hash,
    pub evidence: Hash,
    pub confirmed: bool,
}
pub struct ReviewedRemote {
    pub(super) snapshot: Hash,
    pub(super) entry: catalog::Entry,
    pub(super) digest: Hash,
    pub(super) evidence: Hash,
}
impl ReviewedRemote {
    pub fn entry(&self) -> &catalog::Entry {
        &self.entry
    }
}
