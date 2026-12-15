//! Restricted OAuth authorization-code flow for a native public client.
//! No browser launch, listener, token persistence, DCR or automatic fallback.
//! Metadata must be independently acquired/verified by the trusted host.
use crate::{
    Action, Approval, Decision, Policy, Request, Scope,
    marketplace_catalog::{self as catalog, Channel, Entry},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
pub mod custody;
#[cfg(feature="mcp-broker-custody")]
pub mod broker_record;
pub mod revocation;
#[cfg(feature = "connector-vault-lab")]
pub mod vault;
pub type Hash = [u8; 32];
const TTL: u64 = 300_000;
const MAX_RESPONSE: usize = 64 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Denied,
    Stale,
    Expired,
    Capacity,
    Random,
    Parse,
    Provider,
    Transport,
}
fn hash(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn text(s: &str, n: usize) -> bool {
    !s.is_empty() && s.len() <= n && s.bytes().all(|b| (33..=126).contains(&b))
}
fn scope_word(s: &str) -> bool {
    text(s, 128)
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b":._-/".contains(&b))
}
fn words(v: &[String]) -> bool {
    v.len() <= 32
        && v.iter().all(|s| scope_word(s))
        && v.iter().collect::<BTreeSet<_>>().len() == v.len()
}
fn b64(data: &[u8]) -> String {
    const ALPH: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for &b in data {
        acc = (acc << 8) | u32::from(b);
        bits += 8;
        while bits >= 6 {
            bits -= 6;
            out.push(ALPH[((acc >> bits) & 63) as usize] as char);
        }
    }
    if bits != 0 {
        out.push(ALPH[((acc << (6 - bits)) & 63) as usize] as char);
    }
    out
}
fn enc(s: &str) -> String {
    let mut r = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            r.push(b as char);
        } else {
            r.push_str(&format!("%{b:02X}"));
        }
    }
    r
}
fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| format!("{}={}", enc(k), enc(v)))
        .collect::<Vec<_>>()
        .join("&")
}
fn decode(s: &str) -> Result<String, Error> {
    let b = s.as_bytes();
    let mut i = 0;
    let mut out = Vec::new();
    while i < b.len() {
        match b[i] {
            b'%' => {
                let h = *b.get(i + 1).ok_or(Error::Parse)?;
                let l = *b.get(i + 2).ok_or(Error::Parse)?;
                let h = (h as char).to_digit(16).ok_or(Error::Parse)?;
                let l = (l as char).to_digit(16).ok_or(Error::Parse)?;
                out.push((16 * h + l) as u8);
                i += 3;
            }
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            v => {
                out.push(v);
                i += 1;
            }
        }
    }
    let s = String::from_utf8(out).map_err(|_| Error::Parse)?;
    if s.chars().any(char::is_control) {
        return Err(Error::Parse);
    }
    Ok(s)
}
fn parse_query(q: &str) -> Result<BTreeMap<String, String>, Error> {
    if q.is_empty() || q.len() > 8192 || q.contains('#') {
        return Err(Error::Parse);
    }
    let mut m = BTreeMap::new();
    for pair in q.split('&') {
        let (k, v) = pair.split_once('=').ok_or(Error::Parse)?;
        let k = decode(k)?;
        let v = decode(v)?;
        if !matches!(
            k.as_str(),
            "state" | "code" | "iss" | "error" | "error_description" | "error_uri"
        ) || m.insert(k, v).is_some()
        {
            return Err(Error::Parse);
        }
    }
    Ok(m)
}
fn equal(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.bytes().zip(b.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0
}
/// Only a native loopback listener bound by the host, with explicit port.
fn redirect(port: u16) -> Result<String, Error> {
    if port < 1024 {
        return Err(Error::Invalid);
    }
    Ok(format!("http://127.0.0.1:{port}/oauth/callback"))
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Metadata {
    resource: String,
    issuer: String,
    authorization: String,
    token: String,
    client_id: String,
    scopes: Vec<String>,
    iss_required: bool,
    evidence: Hash,
    revocation: Option<String>,
}
#[derive(Deserialize)]
struct Resource {
    resource: String,
    authorization_servers: Vec<String>,
}
#[derive(Deserialize)]
struct Issuer {
    issuer: String,
    authorization_endpoint: String,
    token_endpoint: String,
    code_challenge_methods_supported: Vec<String>,
    response_types_supported: Vec<String>,
    #[serde(default)]
    authorization_response_iss_parameter_supported: bool,
    token_endpoint_auth_methods_supported: Option<Vec<String>>,
    revocation_endpoint: Option<String>,
    revocation_endpoint_auth_methods_supported: Option<Vec<String>>,
}
impl Metadata {
    pub fn resource(&self) -> &str {
        &self.resource
    }
    pub fn issuer(&self) -> &str {
        &self.issuer
    }
    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }
    /// Exact pre-registered public client; verified metadata source URLs
    /// and issuer selection are required separately. No inferred issuer.
    pub fn from_documents(
        entry: &Entry,
        expected_issuer: &str,
        resource_json: &[u8],
        issuer_json: &[u8],
        client_id: &str,
        scopes: Vec<String>,
        evidence: Hash,
        verified_sources: bool,
    ) -> Result<Self, Error> {
        if !verified_sources || evidence == [0; 32] {
            return Err(Error::Denied);
        }
        if resource_json.len() > MAX_RESPONSE || issuer_json.len() > MAX_RESPONSE {
            return Err(Error::Capacity);
        }
        if entry.channel != Channel::RemoteHttp
            || !catalog::url(expected_issuer)
            || !text(client_id, 512)
            || !words(&scopes)
        {
            return Err(Error::Invalid);
        }
        let r: Resource = serde_json::from_slice(resource_json).map_err(|_| Error::Parse)?;
        let i: Issuer = serde_json::from_slice(issuer_json).map_err(|_| Error::Parse)?;
        if entry.endpoint.as_deref() != Some(&r.resource)
            || !catalog::url(&r.resource)
            || r.authorization_servers.len() > 16
            || !r.authorization_servers.iter().any(|s| s == expected_issuer)
            || i.issuer != expected_issuer
            || !catalog::url(&i.authorization_endpoint)
            || !catalog::url(&i.token_endpoint)
            || !i
                .code_challenge_methods_supported
                .iter()
                .any(|s| s == "S256")
            || !i.response_types_supported.iter().any(|s| s == "code")
            || !i
                .token_endpoint_auth_methods_supported
                .as_ref()
                .is_some_and(|v| v.iter().any(|s| s == "none"))
        {
            return Err(Error::Denied);
        }
        // Require explicit public-client support for revocation; absence or
        // unsupported authentication does not disable login or local logout.
        let revocation = i.revocation_endpoint.filter(|url| {
            catalog::url(url)
                && i.revocation_endpoint_auth_methods_supported
                    .as_ref()
                    .is_some_and(|v| v.iter().any(|s| s == "none"))
        });
        Ok(Self {
            resource: r.resource,
            issuer: i.issuer,
            authorization: i.authorization_endpoint,
            token: i.token_endpoint,
            client_id: client_id.into(),
            scopes,
            iss_required: i.authorization_response_iss_parameter_supported,
            evidence,
            revocation,
        })
    }
    fn valid(&self) -> bool {
        [
            &self.resource,
            &self.issuer,
            &self.authorization,
            &self.token,
        ]
        .iter()
        .all(|v| catalog::url(v))
            && text(&self.client_id, 512)
            && words(&self.scopes)
            && self.evidence != [0; 32]
    }
    fn digest(&self) -> Hash {
        let mut h = Sha256::new();
        h.update(b"f17-oauth-metadata-v1");
        for s in [
            &self.resource,
            &self.issuer,
            &self.authorization,
            &self.token,
            &self.client_id,
        ] {
            field(&mut h, s.as_bytes());
        }
        for s in &self.scopes {
            field(&mut h, s.as_bytes());
        }
        h.update([u8::from(self.iss_required)]);
        h.update(self.evidence);
        if let Some(url) = &self.revocation {
            h.update([1]);
            field(&mut h, url.as_bytes());
        } else {
            h.update([0]);
        }
        h.finalize().into()
    }
}
/// Binding to existing installed manifest, account and current permission
/// revision. No raw vault token or account secret.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binding {
    pub scope: Scope,
    pub connector: String,
    pub account: String,
    pub manifest: Hash,
    pub account_epoch: u64,
    pub policy_revision: u64,
}
impl Binding {
    fn valid(&self) -> bool {
        self.scope.conversation.is_some()
            && catalog::part(&self.connector)
            && catalog::part(&self.account)
            && self.manifest != [0; 32]
            && self.account_epoch > 0
            && self.policy_revision > 0
    }
    fn feed(&self, h: &mut Sha256) {
        for s in [
            self.scope.owner.as_str(),
            self.scope.workspace.as_str(),
            self.scope.project.as_ref().map_or("", |p| p.as_str()),
            self.scope.conversation.as_ref().map_or("", |c| c.as_str()),
            &self.connector,
            &self.account,
        ] {
            field(h, s.as_bytes());
        }
        h.update(self.manifest);
        h.update(self.account_epoch.to_le_bytes());
        h.update(self.policy_revision.to_le_bytes());
    }
}
/// Not Debug/Clone/Serialize: contains secret verifier and state.
pub struct Plan {
    binding: Binding,
    metadata: Metadata,
    redirect: String,
    verifier: String,
    state: String,
    issued: u64,
    expires: u64,
    request: Request,
    rotation: Option<Rotation>,
}
pub struct BrowserFlow {
    plan: Plan,
}
pub struct Exchange {
    binding: Binding,
    metadata: Metadata,
    redirect: String,
    verifier: String,
    code: String,
    issued: u64,
    expires: u64,
    request: Request,
    rotation: Option<Rotation>,
}
fn make_request(
    b: &Binding,
    action: Action,
    domain: &[u8],
    meta: &Metadata,
    redirect: &str,
    secret: &str,
    issued: u64,
    expires: u64,
) -> Request {
    let mut h = Sha256::new();
    h.update(domain);
    b.feed(&mut h);
    h.update(meta.digest());
    field(&mut h, redirect.as_bytes());
    h.update(hash(secret.as_bytes()));
    h.update(issued.to_le_bytes());
    h.update(expires.to_le_bytes());
    Request {
        scope: b.scope.clone(),
        action,
        fingerprint: h.finalize().into(),
    }
}
fn authorize(
    request: &Request,
    policy: &Policy,
    approval: Approval,
    now: u64,
) -> Result<(), Error> {
    if policy.decide(request) != Decision::Ask {
        return Err(Error::Denied);
    }
    let a = policy
        .authorize(request, Some(approval), now)
        .map_err(|_| Error::Denied)?;
    if !a.matches(request, now) {
        return Err(Error::Denied);
    }
    Ok(())
}
impl Plan {
    pub fn new(
        binding: Binding,
        entry: &Entry,
        metadata: Metadata,
        port: u16,
        now: u64,
        expires: u64,
        host_authorized: bool,
    ) -> Result<Self, Error> {
        if !host_authorized
            || !binding.valid()
            || !metadata.valid()
            || entry.key.id != binding.connector
            || entry.manifest_sha256 != binding.manifest
            || entry.channel != Channel::RemoteHttp
            || entry.endpoint.as_deref() != Some(&metadata.resource)
        {
            return Err(Error::Denied);
        }
        if expires.checked_sub(now).is_none_or(|n| n == 0 || n > TTL) {
            return Err(Error::Expired);
        }
        let redirect = redirect(port)?;
        let mut randomness = [0u8; 64];
        getrandom::fill(&mut randomness).map_err(|_| Error::Random)?;
        let verifier = b64(&randomness[..32]);
        let state = b64(&randomness[32..]);
        randomness.fill(0);
        let request = make_request(
            &binding,
            Action::Credential,
            b"f17-oauth-browser-v1",
            &metadata,
            &redirect,
            &state,
            now,
            expires,
        );
        Ok(Self {
            binding,
            metadata,
            redirect,
            verifier,
            state,
            issued: now,
            expires,
            request,
            rotation: None,
        })
    }
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }
    /// Explicit opt-in before browser approval. Host must have reviewed
    /// issuer's rotation/replay-detection policy for this public client.
    /// No inferred support from mere issuance of a refresh token.
    pub fn rotating_refresh(mut self, review: Rotation) -> Result<Self, Error> {
        if self.rotation.is_some()
            || review.evidence == [0; 32]
            || review.until <= self.expires
            || review
                .until
                .checked_sub(self.issued)
                .is_none_or(|d| d > 86_400_000)
        {
            return Err(Error::Invalid);
        }
        self.request.fingerprint = rotation_hash(self.request.fingerprint, &review);
        self.rotation = Some(review);
        Ok(self)
    }
    pub fn refresh_until(&self) -> Option<u64> {
        self.rotation.as_ref().map(|r| r.until)
    }
    /// Trusted UI confirms account, resource, issuer and scopes, then
    /// consumes its approval. URL includes state, never code/verifier/token.
    pub fn authorize_browser(
        self,
        policy: &Policy,
        approval: Approval,
        live: &Binding,
        now: u64,
    ) -> Result<BrowserFlow, Error> {
        if &self.binding != live {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        authorize(&self.request, policy, approval, now)?;
        Ok(BrowserFlow { plan: self })
    }
}
impl BrowserFlow {
    pub fn authorization_url(&self) -> String {
        let p = &self.plan;
        let challenge = b64(&hash(p.verifier.as_bytes()));
        let scopes = p.metadata.scopes.join(" ");
        let mut pairs = vec![
            ("response_type", "code"),
            ("client_id", p.metadata.client_id.as_str()),
            ("redirect_uri", p.redirect.as_str()),
            ("code_challenge", challenge.as_str()),
            ("code_challenge_method", "S256"),
            ("state", p.state.as_str()),
            ("resource", p.metadata.resource.as_str()),
        ];
        if !scopes.is_empty() {
            pairs.push(("scope", &scopes));
        }
        format!("{}?{}", p.metadata.authorization, form(&pairs))
    }
    pub fn redirect_uri(&self) -> &str {
        &self.plan.redirect
    }
    pub fn deadline(&self) -> u64 {
        self.plan.expires
    }
    /// Host must deliver an actual GET on the exact bound loopback listener.
    /// Consume even on failure. Error responses never reach token endpoint.
    pub fn callback(
        self,
        callback_uri: &str,
        query: &str,
        live: &Binding,
        now: u64,
    ) -> Result<Exchange, Error> {
        let p = self.plan;
        if &p.binding != live || callback_uri != p.redirect {
            return Err(Error::Stale);
        }
        if now < p.issued || now >= p.expires {
            return Err(Error::Expired);
        }
        let mut m = parse_query(query)?;
        if !m.get("state").is_some_and(|s| equal(s, &p.state)) {
            return Err(Error::Denied);
        }
        match m.get("iss") {
            Some(i) if i != &p.metadata.issuer => return Err(Error::Denied),
            None if p.metadata.iss_required => return Err(Error::Denied),
            _ => {}
        }
        if m.contains_key("error") {
            return Err(Error::Provider);
        }
        let code = m
            .remove("code")
            .filter(|c| text(c, 4096))
            .ok_or(Error::Parse)?;
        let mut request = make_request(
            &p.binding,
            Action::Credential,
            b"f17-oauth-exchange-v1",
            &p.metadata,
            &p.redirect,
            &code,
            p.issued,
            p.expires,
        );
        if let Some(r) = &p.rotation {
            request.fingerprint = rotation_hash(request.fingerprint, r);
        }
        Ok(Exchange {
            binding: p.binding,
            metadata: p.metadata,
            redirect: p.redirect,
            verifier: p.verifier,
            code,
            issued: p.issued,
            expires: p.expires,
            request,
            rotation: p.rotation,
        })
    }
}
/// Exact token request, linear, no Debug or arbitrary redirect. Only trusted
/// local adapter may access body. No token exchange performed here.
pub struct TokenRequest {
    binding: Binding,
    metadata: Metadata,
    body: String,
    expires: u64,
    issued: u64,
    authorization: Hash,
    rotation: Option<Rotation>,
    previous_refresh: Option<Hash>,
    scope_ceiling: Option<Vec<String>>,
    generation: u32,
}
impl Exchange {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn authorize_exchange(
        self,
        policy: &Policy,
        approval: Approval,
        live: &Binding,
        now: u64,
    ) -> Result<TokenRequest, Error> {
        if &self.binding != live {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        authorize(&self.request, policy, approval, now)?;
        let body = form(&[
            ("grant_type", "authorization_code"),
            ("code", &self.code),
            ("client_id", &self.metadata.client_id),
            ("redirect_uri", &self.redirect),
            ("code_verifier", &self.verifier),
            ("resource", &self.metadata.resource),
        ]);
        Ok(TokenRequest {
            binding: self.binding,
            metadata: self.metadata,
            body,
            expires: self.expires,
            issued: self.issued,
            authorization: self.request.fingerprint,
            rotation: self.rotation,
            previous_refresh: None,
            scope_ceiling: None,
            generation: 0,
        })
    }
}
#[derive(Deserialize)]
struct WireToken {
    access_token: String,
    token_type: String,
    expires_in: u64,
    scope: Option<String>,
    refresh_token: Option<String>,
}
/// Secret material stays on the principal. No Debug, Clone, serde or raw
/// token in credential metadata. Rotation is opt-in and in-memory only.
pub struct Token {
    binding: Binding,
    metadata: Metadata,
    access: String,
    expires: u64,
    issued: u64,
    authorization: Hash,
    scopes: Vec<String>,
    refresh: Option<Refresh>,
    generation: u32,
}
impl TokenRequest {
    pub fn endpoint(&self) -> &str {
        &self.metadata.token
    }
    pub fn authorization_id(&self) -> Hash {
        self.authorization
    }
    pub fn check(&self, live: &Binding, now: u64) -> Result<(), Error> {
        if live != &self.binding {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(())
    }
    pub fn body(&self) -> &str {
        &self.body
    }
    pub fn binding(&self) -> &Binding {
        &self.binding
    }
    pub fn accept(
        self,
        raw: &[u8],
        live: &Binding,
        now: u64,
        verified_transport: bool,
    ) -> Result<Token, Error> {
        if !verified_transport || &self.binding != live {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        if raw.len() > MAX_RESPONSE {
            return Err(Error::Capacity);
        }
        let t: WireToken = serde_json::from_slice(raw).map_err(|_| Error::Parse)?;
        if !t.token_type.eq_ignore_ascii_case("bearer")
            || !bearer_valid(&t.access_token)
            || !(1..=86400).contains(&t.expires_in)
        {
            return Err(Error::Invalid);
        }
        let ceiling = self.scope_ceiling.as_ref().unwrap_or(&self.metadata.scopes);
        let scopes = t.scope.map_or_else(
            || ceiling.clone(),
            |s| s.split_ascii_whitespace().map(str::to_owned).collect(),
        );
        if !words(&scopes) || scopes.iter().any(|s| !ceiling.contains(s)) {
            return Err(Error::Denied);
        }
        let refresh = match (self.rotation, t.refresh_token) {
            (None, None) => None,
            (Some(r), Some(secret))
                if now < r.until
                    && text(&secret, 16384)
                    && self.previous_refresh != Some(hash(secret.as_bytes())) =>
            {
                Some(Refresh {
                    rotation: r,
                    secret,
                })
            }
            (Some(_), None) if self.previous_refresh.is_none() => None,
            _ => return Err(Error::Invalid),
        };
        let mut expires = now
            .checked_add(t.expires_in.checked_mul(1000).ok_or(Error::Capacity)?)
            .ok_or(Error::Capacity)?;
        if let Some(r) = &refresh {
            expires = expires.min(r.rotation.until);
        }
        Ok(Token {
            binding: self.binding,
            metadata: self.metadata,
            access: t.access_token,
            expires,
            issued: now,
            authorization: self.authorization,
            scopes,
            refresh,
            generation: self.generation,
        })
    }
}
fn bearer_valid(s: &str) -> bool {
    if s.is_empty() || s.len() > 16384 {
        return false;
    }
    let core = s.trim_end_matches('=');
    !core.is_empty()
        && core
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-._~+/".contains(&b))
}
impl Token {
    pub fn authorization_id(&self) -> Hash {
        self.authorization
    }
    pub fn expires(&self) -> u64 {
        self.expires
    }
    pub fn scopes(&self) -> &[String] {
        &self.scopes
    }
    pub fn issuer(&self) -> &str {
        &self.metadata.issuer
    }
    pub fn bearer(&self, live: &Binding, resource: &str, now: u64) -> Result<&str, Error> {
        if live != &self.binding || resource != self.metadata.resource {
            return Err(Error::Denied);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        Ok(&self.access)
    }
}

/// Host-reviewed server rotation and bounded local credential lifetime.
/// This evidence is not proof of actual server replay detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rotation {
    pub evidence: Hash,
    pub until: u64,
}
fn rotation_hash(prior: Hash, r: &Rotation) -> Hash {
    let mut h = Sha256::new();
    h.update(b"f17-refresh-consent-v1");
    h.update(prior);
    h.update(r.evidence);
    h.update(r.until.to_le_bytes());
    h.finalize().into()
}
struct Refresh {
    rotation: Rotation,
    secret: String,
}
/// Consumes old Token, including access token, before exchange. No automatic
/// retry or fallback after failure. Refresh material never leaves principal.
pub struct RefreshPlan {
    binding: Binding,
    metadata: Metadata,
    refresh: Refresh,
    scopes: Vec<String>,
    generation: u32,
    issued: u64,
    expires: u64,
    request: Request,
}
impl Token {
    pub fn generation(&self) -> u32 {
        self.generation
    }
    pub fn refresh_until(&self) -> Option<u64> {
        self.refresh.as_ref().map(|r| r.rotation.until)
    }
    pub fn prepare_refresh(
        self,
        live: &Binding,
        now: u64,
        host_authorized: bool,
    ) -> Result<RefreshPlan, Error> {
        if !host_authorized || live != &self.binding {
            return Err(Error::Denied);
        }
        let refresh = self.refresh.ok_or(Error::Denied)?;
        if now < self.issued || now >= refresh.rotation.until {
            return Err(Error::Expired);
        }
        let generation = self
            .generation
            .checked_add(1)
            .filter(|n| *n <= 128)
            .ok_or(Error::Capacity)?;
        let expires = now
            .checked_add(TTL)
            .ok_or(Error::Capacity)?
            .min(refresh.rotation.until);
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Random)?;
        let mut h = Sha256::new();
        h.update(b"f17-refresh-v1");
        self.binding.feed(&mut h);
        h.update(self.metadata.digest());
        h.update(self.authorization);
        h.update(refresh.rotation.evidence);
        h.update(refresh.rotation.until.to_le_bytes());
        h.update(generation.to_le_bytes());
        h.update(now.to_le_bytes());
        h.update(expires.to_le_bytes());
        h.update(nonce);
        for s in &self.scopes {
            field(&mut h, s.as_bytes());
        }
        let request = Request {
            scope: self.binding.scope.clone(),
            action: Action::Credential,
            fingerprint: h.finalize().into(),
        };
        Ok(RefreshPlan {
            binding: self.binding,
            metadata: self.metadata,
            refresh,
            scopes: self.scopes,
            generation,
            issued: now,
            expires,
            request,
        })
    }
}
impl RefreshPlan {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn authorize(
        self,
        policy: &Policy,
        approval: Approval,
        live: &Binding,
        now: u64,
    ) -> Result<TokenRequest, Error> {
        if live != &self.binding {
            return Err(Error::Stale);
        }
        if now < self.issued || now >= self.expires {
            return Err(Error::Expired);
        }
        authorize(&self.request, policy, approval, now)?;
        let scope = self.scopes.join(" ");
        let mut pairs = vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", self.refresh.secret.as_str()),
            ("client_id", self.metadata.client_id.as_str()),
            ("resource", self.metadata.resource.as_str()),
        ];
        if !scope.is_empty() {
            pairs.push(("scope", &scope));
        }
        let body = form(&pairs);
        let previous_refresh = Some(hash(self.refresh.secret.as_bytes()));
        Ok(TokenRequest {
            binding: self.binding,
            metadata: self.metadata,
            body,
            expires: self.expires,
            issued: self.issued,
            authorization: self.request.fingerprint,
            rotation: Some(self.refresh.rotation),
            previous_refresh,
            scope_ceiling: Some(self.scopes),
            generation: self.generation,
        })
    }
}
