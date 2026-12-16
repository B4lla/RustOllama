//! Opt-in restricted HTTPS POST transport for OAuth code exchange and MCP
//! tools/list (JSON or one bounded SSE response). No tool invocation, redirect, automatic
//! retry, arbitrary POST, token export, proxy or refresh. Host owns clock,
//! authorization, vault and synchronization with authoritative revocation.
use crate::{
    Action, Approval, Authorized, Decision, Policy, Request, Scope, connector_oauth as oauth,
    mcp_discovery as mcp,
    web_policy::{HopPlan, RemotePolicy},
};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};
pub type Hash = [u8; 32];
const TOKEN_CAP: usize = 64 * 1024;
const MCP_CAP: usize = 256 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Denied,
    Stale,
    Expired,
    Invalid,
    Capacity,
    Transport,
    Cancelled,
    Unsupported,
    Reauthorize,
    OAuth(oauth::Error),
    Mcp(mcp::Error),
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_le_bytes());
    h.update(b);
}
fn digest(b: &[u8]) -> Hash {
    Sha256::digest(b).into()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Token,
    Tools,
    Call,
}
impl Kind {
    fn max(self) -> usize {
        match self {
            Self::Token => TOKEN_CAP,
            Self::Tools => MCP_CAP,
            Self::Call => 256*1024,
        }
    }
}
/// DNS authorization is separate from network POST and from credential
/// review. No arbitrary host accepted by these public constructors.
pub struct Dns {
    request: Request,
    domain: String,
}
impl Dns {
    pub fn request(&self) -> &Request {
        &self.request
    }
}
fn dns(policy: &RemotePolicy, scope: &Scope, url: &str) -> Result<Dns, Error> {
    let target = policy
        .check_target(scope, url, 0)
        .map_err(|_| Error::Denied)?;
    let request = policy
        .dns_request(scope, url, 0)
        .map_err(|_| Error::Denied)?;
    Ok(Dns {
        request,
        domain: target.domain().to_owned(),
    })
}
pub fn token_dns(
    policy: &RemotePolicy,
    t: &oauth::TokenRequest,
    live: &oauth::Binding,
    now: u64,
) -> Result<Dns, Error> {
    t.check(live, now).map_err(Error::OAuth)?;
    dns(policy, &live.scope, t.endpoint())
}
fn token_binding(t: &mcp::Target) -> oauth::Binding {
    oauth::Binding {
        scope: t.scope.clone(),
        connector: t.binding.key.connector.clone(),
        account: t.binding.key.account.clone(),
        manifest: t.binding.manifest_sha256,
        account_epoch: t.account_epoch,
        policy_revision: t.binding.policy_revision,
    }
}
fn bearer<'a>(
    page: &mcp::Page,
    live: &mcp::Target,
    token: &'a oauth::Token,
    now: u64,
) -> Result<&'a str, Error> {
    if page.target() != live || token.authorization_id() != live.authorization {
        return Err(Error::Stale);
    }
    token
        .bearer(&token_binding(live), page.endpoint(), now)
        .map_err(Error::OAuth)
}
pub fn tools_dns(
    policy: &RemotePolicy,
    page: &mcp::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    now: u64,
) -> Result<Dns, Error> {
    bearer(page, live, token, now)?;
    dns(policy, &live.scope, page.endpoint())
}
pub async fn resolve<C: Future<Output = ()>>(
    dns: Dns,
    authorized: Authorized,
    now: u64,
    cancel: C,
) -> Result<Vec<IpAddr>, Error> {
    if !authorized.matches(&dns.request, now) {
        return Err(Error::Denied);
    }
    let resolve = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::lookup_host((dns.domain.as_str(), 443)),
    );
    let answers = tokio::select! {biased; _=cancel=>return Err(Error::Cancelled),r=resolve=>r.map_err(|_|Error::Transport)?.map_err(|_|Error::Transport)?};
    let mut result = Vec::new();
    for answer in answers {
        if !result.contains(&answer.ip()) {
            if result.len() >= 32 {
                return Err(Error::Capacity);
            }
            result.push(answer.ip());
        }
    }
    if result.is_empty() {
        return Err(Error::Transport);
    }
    Ok(result)
}
/// Exact POST fingerprint extends the existing address/peer/budget policy
/// (which otherwise describes a GET). No credential contents in public
/// review metadata. Authorization ID is a one-flow opaque binding.
pub struct Post<'a> {
    hop: HopPlan<'a>,
    kind: Kind,
    request: Request,
    body_hash: Hash,
    authorization: Hash,
}
impl Post<'_> {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn endpoint(&self) -> &str {
        self.hop.target().url()
    }
    pub fn peer(&self) -> std::net::SocketAddr {
        self.hop.peer()
    }
}
fn post<'a>(
    policy: &RemotePolicy,
    scope: &Scope,
    url: &'a str,
    body: &[u8],
    kind: Kind,
    authorization: Hash,
    intent: Hash,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Post<'a>, Error> {
    if authorization == [0; 32] || body.is_empty() || body.len() > 64 * 1024 {
        return Err(Error::Invalid);
    }
    let hop = policy
        .plan_hop(scope, url, 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let body_hash = digest(body);
    let mut h = Sha256::new();
    h.update(b"f17-reviewed-https-post-v1");
    h.update(hop.request().fingerprint);
    h.update([match kind {
        Kind::Token => 1,
        Kind::Tools => 2,
        Kind::Call => 3,
    }]);
    h.update(authorization);
    h.update(intent);
    h.update(body_hash);
    h.update((kind.max() as u64).to_le_bytes());
    field(&mut h, url.as_bytes());
    h.update((body.len() as u64).to_le_bytes());
    let request = Request {
        scope: scope.clone(),
        action: Action::Network,
        fingerprint: h.finalize().into(),
    };
    Ok(Post {
        hop,
        kind,
        request,
        body_hash,
        authorization,
    })
}
pub fn token_post<'a>(
    policy: &RemotePolicy,
    t: &'a oauth::TokenRequest,
    live: &oauth::Binding,
    now: u64,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Post<'a>, Error> {
    t.check(live, now).map_err(Error::OAuth)?;
    post(
        policy,
        &live.scope,
        t.endpoint(),
        t.body().as_bytes(),
        Kind::Token,
        t.authorization_id(),
        t.authorization_id(),
        answers,
        selected,
    )
}
pub fn tools_post<'a>(
    policy: &RemotePolicy,
    page: &'a mcp::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    now: u64,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Post<'a>, Error> {
    bearer(page, live, token, now)?;
    post(
        policy,
        &live.scope,
        page.endpoint(),
        page.body(),
        Kind::Tools,
        live.authorization,
        page.request().fingerprint,
        answers,
        selected,
    )
}
/// Explicit Ask even when general Network permission is Allow.
pub fn approve(
    post: &Post<'_>,
    policy: &Policy,
    now: u64,
    expires: u64,
    confirmed: bool,
) -> Result<Approval, Error> {
    if !confirmed
        || policy.decide(post.request()) != Decision::Ask
        || expires
            .checked_sub(now)
            .is_none_or(|n| n == 0 || n > 60_000)
    {
        return Err(Error::Denied);
    }
    policy
        .approve(post.request(), now, expires)
        .map_err(|_| Error::Denied)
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
/// Metadata from the actual checked response peer and bounded body.
/// Not a remote effects/cost receipt or an OS-level egress guarantee.
struct CheckedResponse{raw:Vec<u8>,observation:Option<(Hash,u64)>}
fn checked_response(post:&Post<'_>,peer:std::net::SocketAddr,id:Option<u64>,received:usize,raw:Vec<u8>)->CheckedResponse{
    let observation=id.map(|id|{
        let mut h=Sha256::new();h.update(b"rustollama.mcp.https.response.v1");
        h.update(post.request.fingerprint);h.update(id.to_be_bytes());
        field(&mut h,peer.to_string().as_bytes());
        h.update((received as u64).to_be_bytes());h.update(digest(&raw));
        (h.finalize().into(),received as u64)
    });
    CheckedResponse{raw,observation}
}
async fn send<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    post: &Post<'_>,
    body: &[u8],
    token: Option<&str>,
    expected_id: Option<u64>,
    call_profile:Option<(&str,Option<&str>)>,
    cancel: C,
) -> Result<CheckedResponse, Error> {
    if digest(body) != post.body_hash
        || (post.kind != Kind::Token) != token.is_some()
        || (post.kind != Kind::Token) != expected_id.is_some()
        || (post.kind == Kind::Call) != call_profile.is_some()
        || post.authorization == [0; 32]
    {
        return Err(Error::Stale);
    }
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .http1_only()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .resolve(post.hop.target().domain(), post.peer())
        .build()
        .map_err(|_| Error::Transport)?;
    let mut builder = client
        .post(post.endpoint())
        .header("Accept-Encoding", "identity")
        .body(body.to_vec());
    builder = match post.kind {
        Kind::Token => builder
            .header("Accept", "application/json")
            .header("Content-Type", "application/x-www-form-urlencoded"),
        Kind::Tools => builder
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .header("MCP-Protocol-Version", mcp::VERSION)
            .header("Mcp-Method", "tools/list"),
        Kind::Call => {
            let (version,session)=call_profile.ok_or(Error::Invalid)?;
            if !matches!(version,"2026-07-28"|"2025-06-18"|"2025-11-25")
                ||(version==mcp::VERSION&&session.is_some()){return Err(Error::Invalid);}
            let mut b=builder.header("Accept","application/json, text/event-stream")
                .header("Content-Type","application/json").header("MCP-Protocol-Version",version)
                .header("Mcp-Method","tools/call");
            if let Some(id)=session{if id.is_empty()||id.len()>256||!id.bytes().all(|v|(33..=126).contains(&v)){return Err(Error::Invalid);}
                let mut header=reqwest::header::HeaderValue::from_str(id).map_err(|_|Error::Invalid)?;
                header.set_sensitive(true);b=b.header("Mcp-Session-Id",header);}
            b
        },
    };
    if let Some(t) = token {
        // Header only, never URL, and mark as sensitive for HTTP Debug.
        let mut value = reqwest::header::HeaderValue::from_str(&format!("Bearer {t}"))
            .map_err(|_| Error::Invalid)?;
        value.set_sensitive(true);
        builder = builder.header(reqwest::header::AUTHORIZATION, value);
    }
    let mut budget = remote.body_budget();
    let exchange = async {
        let mut response = builder.send().await.map_err(|_| Error::Transport)?;
        let peer = response.remote_addr().ok_or(Error::Transport)?;
        post.hop.check_peer(peer).map_err(|_| Error::Denied)?;
        if response.url().as_str() != post.endpoint() {
            return Err(Error::Denied);
        }
        if matches!(response.status().as_u16(), 401 | 403) {
            return Err(Error::Reauthorize);
        }
        if response.status() != reqwest::StatusCode::OK {
            return Err(Error::Transport);
        }
        if response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v.as_bytes() != b"identity")
        {
            return Err(Error::Unsupported);
        }
        if let Some((_,session))=call_profile{
            if let Some(value)=response.headers().get("mcp-session-id"){
                if value.to_str().ok()!=session{return Err(Error::Stale);}
            }
        }
        let content = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .ok_or(Error::Invalid)?;
        let media = content.split(';').next().map(str::trim);
        let mut sse = match media {
            Some("application/json") => None,
            Some("text/event-stream") if post.kind != Kind::Token => Some(
                crate::mcp_sse::Decoder::new(expected_id.ok_or(Error::Invalid)?, post.kind.max())
                    .map_err(|_| Error::Invalid)?,
            ),
            _ => return Err(Error::Unsupported),
        };
        if response
            .content_length()
            .is_some_and(|n| n > post.kind.max() as u64)
        {
            return Err(Error::Capacity);
        }
        let mut bytes = Vec::new();
        let mut received = 0usize;
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            let n = chunk.len();
            budget
                .charge(n as u64, n as u64)
                .map_err(|_| Error::Capacity)?;
            received = received.checked_add(n).ok_or(Error::Capacity)?;
            if received > post.kind.max() {
                return Err(Error::Capacity);
            }
            if let Some(decoder) = sse.as_mut() {
                match decoder.feed(&chunk) {
                    Ok(Some(response)) => return Ok(checked_response(post,peer,expected_id,received,response)),
                    Ok(None) => {}
                    Err(crate::mcp_sse::Error::Capacity) => return Err(Error::Capacity),
                    Err(crate::mcp_sse::Error::Unsupported) => return Err(Error::Unsupported),
                    Err(_) => return Err(Error::Invalid),
                }
            } else {
                bytes.extend_from_slice(&chunk);
            }
        }
        if sse.is_some() {
            return Err(Error::Transport);
        }
        Ok(checked_response(post,peer,expected_id,received,bytes))
    };
    tokio::select! {biased; _=cancel=>Err(Error::Cancelled),r=exchange=>r}
}
/// The clock callback must return None on authority loss. Check immediately
/// before dispatch and after response. Host must serialize with revocation;
/// an error after dispatch is ambiguous, never retry the code automatically.
pub async fn exchange<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    token: oauth::TokenRequest,
    live: &oauth::Binding,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    approval: Approval,
    mut current: impl FnMut() -> Option<u64>,
    cancel: C,
) -> Result<oauth::Token, Error> {
    let now = current().ok_or(Error::Denied)?;
    let p = token_post(remote, &token, live, now, answers, selected)?;
    authorize(p.request(), policy, approval, now)?;
    let raw = send(remote, &p, token.body().as_bytes(), None, None, None, cancel).await?;
    drop(p);
    let now = current().ok_or(Error::Denied)?;
    token.accept(&raw.raw, live, now, true).map_err(Error::OAuth)
}
/// A successful network response is handed directly to the live discovery
/// session. No caller-supplied "verified transport" bit on this path.
pub async fn fetch_tools<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    session: &mut mcp::Session,
    page: mcp::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    page_approval: Approval,
    post_approval: Approval,
    mut current: impl FnMut() -> Option<u64>,
    cancel: C,
) -> Result<bool, Error> {
    let now = current().ok_or(Error::Denied)?;
    // Session preflight is required before network: page could be stale.
    session
        .validate_page(&page, live, now)
        .map_err(Error::Mcp)?;
    let p = tools_post(remote, &page, live, token, now, answers, selected)?;
    authorize(page.request(), policy, page_approval, now)?;
    authorize(p.request(), policy, post_approval, now)?;
    let access = bearer(&page, live, token, now)?;
    let raw = match send(
        remote,
        &p,
        page.body(),
        Some(access),
        Some(page.id()),
        None,
        cancel,
    )
    .await
    {
        Ok(raw) => raw,
        Err(e) => {
            session.abort_transport();
            return Err(e);
        }
    };
    drop(p);
    let Some(now) = current() else {
        session.abort_transport();
        return Err(Error::Denied);
    };
    if let Err(e) = bearer(&page, live, token, now) {
        session.abort_transport();
        return Err(e);
    }
    let (observed,received)=raw.observation.ok_or(Error::Transport)?;
    match session.accept_http(page, &raw.raw, live, now, observed,received) {
        Ok(done) => Ok(done),
        Err(e) => {
            session.abort_transport();
            Err(Error::Mcp(e))
        }
    }
}

/// Public metadata discovery. GET is bound to the exact discovery stage
/// and peer, distinct from DNS and from any general browsing approval.
pub fn metadata_dns(
    policy: &RemotePolicy,
    fetch: &crate::oauth_discovery::Fetch,
) -> Result<Dns, Error> {
    dns(policy, fetch.scope(), fetch.url())
}
pub fn metadata_get(
    policy: &RemotePolicy,
    fetch: &crate::oauth_discovery::Fetch,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Request, Error> {
    let hop = policy
        .plan_hop(fetch.scope(), fetch.url(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let mut h = Sha256::new();
    h.update(b"f17-oauth-discovery-https-get-v1");
    h.update(fetch.request().fingerprint);
    h.update(hop.request().fingerprint);
    h.update((TOKEN_CAP as u64).to_le_bytes());
    Ok(Request {
        scope: fetch.scope().clone(),
        action: Action::Network,
        fingerprint: h.finalize().into(),
    })
}
pub async fn fetch_metadata<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    session: &mut crate::oauth_discovery::Session,
    fetch: crate::oauth_discovery::Fetch,
    scope: &Scope,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    stage_approval: Approval,
    get_approval: Approval,
    mut current: impl FnMut() -> Option<u64>,
    cancel: C,
) -> Result<(), Error> {
    let now = current().ok_or(Error::Denied)?;
    session
        .validate_fetch(&fetch, scope, now)
        .map_err(|_| Error::Stale)?;
    let request = metadata_get(remote, &fetch, answers, selected)?;
    authorize(fetch.request(), policy, stage_approval, now)?;
    authorize(&request, policy, get_approval, now)?;
    let hop = remote
        .plan_hop(scope, fetch.url(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let get = async {
        let client = reqwest::Client::builder()
            .use_rustls_tls()
            .https_only(true)
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .referer(false)
            .http1_only()
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            .connect_timeout(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .resolve(hop.target().domain(), hop.peer())
            .build()
            .map_err(|_| Error::Transport)?;
        let mut response = client
            .get(fetch.url())
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        hop.check_peer(response.remote_addr().ok_or(Error::Transport)?)
            .map_err(|_| Error::Denied)?;
        if response.url().as_str() != fetch.url() || response.status() != reqwest::StatusCode::OK {
            return Err(Error::Transport);
        }
        if response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v.as_bytes() != b"identity")
        {
            return Err(Error::Unsupported);
        }
        let media = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(str::trim);
        if media != Some("application/json") {
            return Err(Error::Unsupported);
        }
        if response
            .content_length()
            .is_some_and(|n| n > TOKEN_CAP as u64)
        {
            return Err(Error::Capacity);
        }
        let mut bytes = Vec::new();
        let mut budget = remote.body_budget();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            let n = chunk.len();
            budget
                .charge(n as u64, n as u64)
                .map_err(|_| Error::Capacity)?;
            if bytes.len().checked_add(n).is_none_or(|n| n > TOKEN_CAP) {
                return Err(Error::Capacity);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    };
    let raw = tokio::select! {biased; _=cancel=>Err(Error::Cancelled),r=get=>r};
    let raw = match raw {
        Ok(b) => b,
        Err(e) => {
            session.abort_transport();
            return Err(e);
        }
    };
    drop(hop);
    let Some(now) = current() else {
        session.abort_transport();
        return Err(Error::Denied);
    };
    match session.accept(fetch, &raw, scope, now, true) {
        Ok(()) => Ok(()),
        Err(_) => {
            session.abort_transport();
            Err(Error::Invalid)
        }
    }
}

/// Explicit legacy POST plan. It cannot be reused for a modern request,
/// another step or a changed session. No arbitrary RPC methods.
pub fn legacy_dns(
    policy: &RemotePolicy,
    page: &crate::mcp_legacy::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    now: u64,
) -> Result<Dns, Error> {
    legacy_bearer(page, live, token, now)?;
    dns(policy, &live.scope, page.endpoint())
}
fn legacy_bearer<'a>(
    page: &crate::mcp_legacy::Page,
    live: &mcp::Target,
    token: &'a oauth::Token,
    now: u64,
) -> Result<&'a str, Error> {
    if page.target() != live || token.authorization_id() != live.authorization {
        return Err(Error::Stale);
    }
    token
        .bearer(&token_binding(live), page.endpoint(), now)
        .map_err(Error::OAuth)
}
pub fn legacy_post(
    policy: &RemotePolicy,
    page: &crate::mcp_legacy::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    now: u64,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Request, Error> {
    legacy_bearer(page, live, token, now)?;
    let hop = policy
        .plan_hop(&live.scope, page.endpoint(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let mut h = Sha256::new();
    h.update(b"f17-mcp-legacy-https-post-v1");
    h.update(page.request().fingerprint);
    h.update(hop.request().fingerprint);
    h.update(digest(page.body()));
    h.update((MCP_CAP as u64).to_le_bytes());
    Ok(Request {
        scope: live.scope.clone(),
        action: Action::Network,
        fingerprint: h.finalize().into(),
    })
}
struct LegacyReply {
    status: u16,
    session: Option<String>,
    body: Vec<u8>,
}
async fn legacy_send<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    hop: &HopPlan<'_>,
    page: &crate::mcp_legacy::Page,
    access: &str,
    cancel: C,
) -> Result<LegacyReply, Error> {
    use crate::mcp_legacy::Step;
    let client = reqwest::Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .http1_only()
        .no_gzip()
        .no_brotli()
        .no_deflate()
        .no_zstd()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(30))
        .resolve(hop.target().domain(), hop.peer())
        .build()
        .map_err(|_| Error::Transport)?;
    let mut bearer = reqwest::header::HeaderValue::from_str(&format!("Bearer {access}"))
        .map_err(|_| Error::Invalid)?;
    bearer.set_sensitive(true);
    let mut builder = client
        .post(page.endpoint())
        .header(reqwest::header::AUTHORIZATION, bearer)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .header("Accept-Encoding", "identity")
        .body(page.body().to_vec());
    if page.step() != Step::Initialize {
        builder = builder.header("MCP-Protocol-Version", page.version().as_str());
    }
    if let Some(s) = page.session() {
        let mut value = reqwest::header::HeaderValue::from_str(s).map_err(|_| Error::Invalid)?;
        value.set_sensitive(true);
        builder = builder.header("Mcp-Session-Id", value);
    }
    let get = async {
        let mut response = builder.send().await.map_err(|_| Error::Transport)?;
        hop.check_peer(response.remote_addr().ok_or(Error::Transport)?)
            .map_err(|_| Error::Denied)?;
        if response.url().as_str() != page.endpoint() {
            return Err(Error::Denied);
        }
        let status = response.status().as_u16();
        if matches!(status, 401 | 403) {
            return Err(Error::Reauthorize);
        }
        if status == 404 {
            return Err(Error::Stale);
        }
        if (page.step() == Step::Initialized && status != 202)
            || (page.step() != Step::Initialized && status != 200)
        {
            return Err(Error::Unsupported);
        }
        let mut headers = response.headers().get_all("mcp-session-id").iter();
        let session = headers
            .next()
            .map(|v| v.to_str().map(str::to_owned).map_err(|_| Error::Invalid))
            .transpose()?;
        if headers.next().is_some() {
            return Err(Error::Invalid);
        }
        if session.as_ref().is_some_and(|s| {
            s.is_empty() || s.len() > 256 || !s.bytes().all(|b| (33..=126).contains(&b))
        }) {
            return Err(Error::Invalid);
        }
        if response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v.as_bytes() != b"identity")
        {
            return Err(Error::Unsupported);
        }
        let mut budget = remote.body_budget();
        let media = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .map(str::trim);
        let mut sse = if status == 202 {
            None
        } else {
            match media {
                Some("application/json") => None,
                Some("text/event-stream") => Some(
                    crate::mcp_sse::Decoder::legacy(page.id().ok_or(Error::Invalid)?, MCP_CAP)
                        .map_err(|_| Error::Invalid)?,
                ),
                _ => return Err(Error::Unsupported),
            }
        };
        if response
            .content_length()
            .is_some_and(|n| n > MCP_CAP as u64 || (status == 202 && n != 0))
        {
            return Err(Error::Capacity);
        }
        let mut received = 0usize;
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            let n = chunk.len();
            budget
                .charge(n as u64, n as u64)
                .map_err(|_| Error::Capacity)?;
            received = received.checked_add(n).ok_or(Error::Capacity)?;
            if received > MCP_CAP || (status == 202 && received != 0) {
                return Err(Error::Capacity);
            }
            if let Some(d) = sse.as_mut() {
                match d.feed(&chunk) {
                    Ok(Some(body)) => {
                        return Ok(LegacyReply {
                            status,
                            session,
                            body,
                        });
                    }
                    Ok(None) => {}
                    Err(crate::mcp_sse::Error::Capacity) => return Err(Error::Capacity),
                    Err(_) => return Err(Error::Unsupported),
                }
            } else {
                bytes.extend_from_slice(&chunk);
            }
        }
        if sse.is_some() {
            return Err(Error::Transport);
        }
        Ok(LegacyReply {
            status,
            session,
            body: bytes,
        })
    };
    tokio::select! {biased; _=cancel=>Err(Error::Cancelled),r=get=>r}
}
pub async fn fetch_legacy<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    session: &mut crate::mcp_legacy::Session,
    page: crate::mcp_legacy::Page,
    live: &mcp::Target,
    token: &oauth::Token,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    step_approval: Approval,
    post_approval: Approval,
    mut current: impl FnMut() -> Option<u64>,
    cancel: C,
) -> Result<bool, Error> {
    let now = current().ok_or(Error::Denied)?;
    session
        .validate_page(&page, live, now)
        .map_err(|_| Error::Stale)?;
    let request = legacy_post(remote, &page, live, token, now, answers, selected)?;
    authorize(page.request(), policy, step_approval, now)?;
    authorize(&request, policy, post_approval, now)?;
    let access = legacy_bearer(&page, live, token, now)?;
    let hop = remote
        .plan_hop(&live.scope, page.endpoint(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let raw = legacy_send(remote, &hop, &page, access, cancel).await;
    drop(hop);
    let raw = match raw {
        Ok(r) => r,
        Err(e) => {
            session.abort_transport();
            return Err(e);
        }
    };
    let Some(now) = current() else {
        session.abort_transport();
        return Err(Error::Denied);
    };
    if let Err(e) = legacy_bearer(&page, live, token, now) {
        session.abort_transport();
        return Err(e);
    }
    match session.accept(
        page,
        raw.status,
        raw.session.as_deref(),
        &raw.body,
        live,
        now,
        true,
    ) {
        Ok(done) => Ok(done),
        Err(_) => {
            session.abort_transport();
            Err(Error::Unsupported)
        }
    }
}

pub mod revocation;

pub mod session_close;

#[cfg(feature="mcp-authorized-http-lab")]
pub(crate) mod calls {
    use super::*;
    use crate::{connectors::ConnectorManager, mcp_call::{self, Plan, Output}};
    fn access<'a>(plan:&Plan,live:&mcp::Target,token:&'a oauth::Token,now:u64)->Result<&'a str,Error>{
        if plan.target()!=live||token.authorization_id()!=live.authorization{return Err(Error::Stale);}
        token.bearer(&token_binding(live),&live.endpoint,now).map_err(Error::OAuth)
    }
    pub fn plan_dns(remote:&RemotePolicy,plan:&Plan,live:&mcp::Target,token:&oauth::Token,now:u64)->Result<Dns,Error>{
        access(plan,live,token,now)?;dns(remote,&live.scope,&live.endpoint)
    }
    pub fn plan_post<'a>(remote:&RemotePolicy,plan:&Plan,live:&'a mcp::Target,token:&oauth::Token,
        now:u64,answers:&[IpAddr],selected:Ipv4Addr)->Result<Post<'a>,Error>{
        access(plan,live,token,now)?;
        post(remote,&live.scope,&live.endpoint,plan.body(),Kind::Call,live.authorization,
            plan.request().fingerprint,answers,selected)
    }
    /// Consumes the exact plan and two independent approvals. Any failure
    /// after dispatch is ambiguous, except a correlated final RPC error.
    pub async fn invoke<C:Future<Output=()>>(
        remote:&RemotePolicy,manager:&mut ConnectorManager,plan:Plan,
        live:&mcp::Target,token:&oauth::Token,answers:&[IpAddr],selected:Ipv4Addr,
        policy:&Policy,call_approval:Approval,post_approval:Approval,
        mut current:impl FnMut()->Option<u64>,cancel:C,
    )->Result<Output,mcp_call::Error>{
        use mcp_call::Error as E;
        let now=current().ok_or(E::Denied)?;
        plan.check(manager,live,now)?;
        let p=plan_post(remote,&plan,live,token,now,answers,selected).map_err(|_|E::Denied)?;
        plan.authorize(policy,call_approval,now)?;
        authorize(p.request(),policy,post_approval,now).map_err(|_|E::Denied)?;
        let bearer=access(&plan,live,token,now).map_err(|_|E::Denied)?;
        let raw=send(remote,&p,plan.body(),Some(bearer),Some(plan.id()),
            Some((plan.version(),plan.session())),cancel).await.map_err(|_|E::Unknown)?;
        let after=current().filter(|n|*n>=now).ok_or(E::Unknown)?;
        plan.check(manager,live,after).map_err(|_|E::Unknown)?;
        access(&plan,live,token,after).map_err(|_|E::Unknown)?;
        match mcp_call::decode(&raw.raw,plan.id(),plan.version()==mcp::VERSION){
            Ok(output)=>Ok(output),
            Err(E::Remote)=>Err(E::Remote),
            Err(_)=>Err(E::Unknown),
        }
    }
}
