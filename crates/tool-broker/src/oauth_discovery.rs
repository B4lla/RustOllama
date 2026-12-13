//! OAuth protected resource and authorization server metadata discovery.
//! RFC 9728 / RFC 8414 path-based subset. No redirects, header-derived URLs,
//! OIDC fallback, credentials, registration or automatic issuer selection.
use crate::{
    Action, Request, Scope,
    connector_oauth::{self, Metadata},
    marketplace_catalog::{self, Channel, Entry},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
pub type Hash = [u8; 32];
const CAP: usize = 64 * 1024;
const TTL: u64 = 300_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Expired,
    Capacity,
    Parse,
    Incomplete,
    OAuth(connector_oauth::Error),
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Resource,
    Issuer,
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn well_known(value: &str, kind: Kind) -> Result<String, Error> {
    if !marketplace_catalog::url(value) {
        return Err(Error::Invalid);
    }
    let rest = value.strip_prefix("https://").ok_or(Error::Invalid)?;
    let (domain, path) = rest.split_once('/').unwrap_or((rest, ""));
    let suffix = match kind {
        Kind::Resource => "oauth-protected-resource",
        Kind::Issuer => "oauth-authorization-server",
    };
    // RFC 8414 removes a terminal slash from the issuer path. Resource
    // identifiers retain their exact path, including a terminal slash.
    let path = if kind == Kind::Issuer {
        path.strip_suffix('/').unwrap_or(path)
    } else {
        path
    };
    let mut url = format!("https://{domain}/.well-known/{suffix}");
    if !path.is_empty() || (kind == Kind::Resource && rest.ends_with('/')) {
        url.push('/');
        url.push_str(path);
    }
    if !marketplace_catalog::url(&url) {
        return Err(Error::Invalid);
    }
    Ok(url)
}
#[derive(Deserialize)]
struct Resource {
    resource: String,
    authorization_servers: Vec<String>,
}
#[derive(Deserialize)]
struct Issuer {
    issuer: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stage {
    Resource,
    Choose,
    Issuer,
    Complete,
    Failed,
}
pub struct Fetch {
    scope: Scope,
    epoch: Hash,
    kind: Kind,
    url: String,
    request: Request,
}
impl Fetch {
    pub fn scope(&self) -> &Scope {
        &self.scope
    }
    pub fn url(&self) -> &str {
        &self.url
    }
    pub fn kind(&self) -> Kind {
        self.kind
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
}
pub struct Session {
    scope: Scope,
    entry: Entry,
    entry_hash: Hash,
    epoch: Hash,
    issued: u64,
    last: u64,
    deadline: u64,
    stage: Stage,
    resource_url: String,
    resource: Option<Vec<u8>>,
    issuers: Vec<String>,
    issuer: Option<String>,
    issuer_url: Option<String>,
    issuer_raw: Option<Vec<u8>>,
}
impl Session {
    pub fn start(
        scope: Scope,
        entry: &Entry,
        epoch: Hash,
        now: u64,
        deadline: u64,
        host_authorized: bool,
    ) -> Result<Self, Error> {
        if !host_authorized
            || scope.conversation.is_none()
            || entry.channel != Channel::RemoteHttp
            || epoch == [0; 32]
        {
            return Err(Error::Denied);
        }
        if deadline.checked_sub(now).is_none_or(|d| d == 0 || d > TTL) {
            return Err(Error::Expired);
        }
        let endpoint = entry.endpoint.as_deref().ok_or(Error::Invalid)?;
        let resource_url = well_known(endpoint, Kind::Resource)?;
        let entry_hash = marketplace_catalog::entry_digest(entry).map_err(|_| Error::Invalid)?;
        Ok(Self {
            scope,
            entry: entry.clone(),
            entry_hash,
            epoch,
            issued: now,
            last: now,
            deadline,
            stage: Stage::Resource,
            resource_url,
            resource: None,
            issuers: Vec::new(),
            issuer: None,
            issuer_url: None,
            issuer_raw: None,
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
        if self.stage == Stage::Failed {
            return Err(Error::Incomplete);
        }
        Ok(())
    }
    pub fn next(&self, scope: &Scope, now: u64) -> Result<Fetch, Error> {
        self.check(scope, now)?;
        let (kind, url) = match self.stage {
            Stage::Resource => (Kind::Resource, self.resource_url.as_str()),
            Stage::Issuer => (
                Kind::Issuer,
                self.issuer_url.as_deref().ok_or(Error::Incomplete)?,
            ),
            _ => return Err(Error::Incomplete),
        };
        let mut h = Sha256::new();
        h.update(b"f17-oauth-discovery-get-v1");
        h.update(self.epoch);
        h.update(self.entry_hash);
        h.update(self.issued.to_le_bytes());
        h.update(self.deadline.to_le_bytes());
        h.update([kind as u8]);
        field(&mut h, url.as_bytes());
        if let Some(raw) = &self.resource {
            h.update(hash(raw));
        }
        let request = Request {
            scope: scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        };
        Ok(Fetch {
            scope: scope.clone(),
            epoch: self.epoch,
            kind,
            url: url.into(),
            request,
        })
    }
    pub fn validate_fetch(&self, fetch: &Fetch, scope: &Scope, now: u64) -> Result<(), Error> {
        let expected = self.next(scope, now)?;
        if fetch.scope != *scope
            || fetch.epoch != self.epoch
            || fetch.kind != expected.kind
            || fetch.url != expected.url
            || fetch.request != expected.request
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Trusted fixture/transport entry. Real HTTP adapter directly calls
    /// this after TLS, peer, status and size validation.
    pub fn accept(
        &mut self,
        fetch: Fetch,
        raw: &[u8],
        scope: &Scope,
        now: u64,
        transport_verified: bool,
    ) -> Result<(), Error> {
        if !transport_verified {
            return Err(Error::Denied);
        }
        self.validate_fetch(&fetch, scope, now)?;
        let result = self.ingest(fetch.kind, raw, now);
        if result.is_err() {
            self.stage = Stage::Failed;
        }
        result
    }
    fn ingest(&mut self, kind: Kind, raw: &[u8], now: u64) -> Result<(), Error> {
        if raw.is_empty() || raw.len() > CAP {
            return Err(Error::Capacity);
        }
        match kind {
            Kind::Resource => {
                let r: Resource = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
                if Some(r.resource.as_str()) != self.entry.endpoint.as_deref()
                    || r.authorization_servers.is_empty()
                    || r.authorization_servers.len() > 16
                {
                    return Err(Error::Invalid);
                }
                let mut unique = BTreeSet::new();
                for issuer in &r.authorization_servers {
                    well_known(issuer, Kind::Issuer)?;
                    if !unique.insert(issuer) {
                        return Err(Error::Invalid);
                    }
                }
                self.issuers = r.authorization_servers;
                self.resource = Some(raw.to_vec());
                self.stage = Stage::Choose;
            }
            Kind::Issuer => {
                let i: Issuer = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
                if Some(i.issuer.as_str()) != self.issuer.as_deref() {
                    return Err(Error::Denied);
                }
                self.issuer_raw = Some(raw.to_vec());
                self.stage = Stage::Complete;
            }
        }
        self.last = now;
        Ok(())
    }
    pub fn issuers(&self, scope: &Scope, now: u64) -> Result<&[String], Error> {
        self.check(scope, now)?;
        if self.stage != Stage::Choose {
            return Err(Error::Incomplete);
        }
        Ok(&self.issuers)
    }
    /// A different issuer or domain never becomes allowed merely because
    /// the resource document mentioned it. Explicit selection first.
    pub fn choose(
        &mut self,
        scope: &Scope,
        issuer: &str,
        now: u64,
        confirmed: bool,
    ) -> Result<(), Error> {
        self.check(scope, now)?;
        if !confirmed || self.stage != Stage::Choose || !self.issuers.iter().any(|s| s == issuer) {
            return Err(Error::Denied);
        }
        self.issuer_url = Some(well_known(issuer, Kind::Issuer)?);
        self.issuer = Some(issuer.to_owned());
        self.stage = Stage::Issuer;
        self.last = now;
        Ok(())
    }
    pub(crate) fn abort_transport(&mut self) {
        self.stage = Stage::Failed;
    }
    /// The host chooses the existing public client and scopes after
    /// reviewing the verified documents. No dynamic registration.
    pub fn finish(
        self,
        scope: &Scope,
        live: &Entry,
        client_id: &str,
        scopes: Vec<String>,
        now: u64,
        confirmed: bool,
    ) -> Result<Metadata, Error> {
        self.check(scope, now)?;
        if !confirmed
            || marketplace_catalog::entry_digest(live).map_err(|_| Error::Invalid)?
                != self.entry_hash
        {
            return Err(Error::Denied);
        }
        if self.stage != Stage::Complete {
            return Err(Error::Incomplete);
        }
        let resource = self.resource.as_deref().ok_or(Error::Incomplete)?;
        let issuer_raw = self.issuer_raw.as_deref().ok_or(Error::Incomplete)?;
        let issuer = self.issuer.as_deref().ok_or(Error::Incomplete)?;
        let mut h = Sha256::new();
        h.update(b"f17-oauth-discovered-metadata-v1");
        h.update(self.entry_hash);
        h.update(self.epoch);
        field(&mut h, self.resource_url.as_bytes());
        field(
            &mut h,
            self.issuer_url
                .as_deref()
                .ok_or(Error::Incomplete)?
                .as_bytes(),
        );
        h.update(hash(resource));
        h.update(hash(issuer_raw));
        h.update(now.to_le_bytes());
        Metadata::from_documents(
            live,
            issuer,
            resource,
            issuer_raw,
            client_id,
            scopes,
            h.finalize().into(),
            true,
        )
        .map_err(Error::OAuth)
    }
}
