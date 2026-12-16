//! Optional real HTTPS transport ONLY for the official Registry page.
//! DNS and GET require independent current broker authorizations. No
//! proxy, redirects, cookies, credentials, response decompression or retry.
use super::registry_sync::{self as registry, Error, PageRequest};
use crate::{
    Authorized, Request,
    web_policy::{HopPlan, RemotePolicy},
};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};
const MAX_BODY: u64 = 512 * 1024;
pub fn dns_request(policy: &RemotePolicy, page: &PageRequest) -> Result<Request, Error> {
    policy
        .dns_request(page.scope(), page.url(), 0)
        .map_err(|_| Error::Denied)
}
pub async fn resolve<C: Future<Output = ()>>(
    policy: &RemotePolicy,
    page: &PageRequest,
    authorized: Authorized,
    now: u64,
    cancel: C,
) -> Result<Vec<IpAddr>, Error> {
    let request = dns_request(policy, page)?;
    if !authorized.matches(&request, now) {
        return Err(Error::Denied);
    }
    let lookup = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::net::lookup_host((registry::DOMAIN, 443)),
    );
    let answers = tokio::select! {biased; _=cancel=>return Err(Error::Cancelled),r=lookup=>r.map_err(|_|Error::Transport)?.map_err(|_|Error::Transport)?};
    let mut ips = Vec::new();
    for address in answers {
        if !ips.contains(&address.ip()) {
            if ips.len() == 32 {
                return Err(Error::Capacity);
            }
            ips.push(address.ip());
        }
    }
    if ips.is_empty() {
        return Err(Error::Transport);
    }
    Ok(ips)
}
pub fn plan<'a>(
    policy: &RemotePolicy,
    page: &'a PageRequest,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<HopPlan<'a>, Error> {
    policy
        .plan_hop(page.scope(), page.url(), 0, answers, selected)
        .map_err(|_| Error::Denied)
}
pub struct Response {
    page: PageRequest,
    body: Vec<u8>,
}
impl Response {
    /// This receipt is produced only by the real HTTPS adapter; no raw
    /// response or credentials are persisted by it.
    pub fn accept(self, session: &mut registry::Session, now: u64) -> Result<bool, Error> {
        let scope = self.page.scope().clone();
        session.accept(&scope, self.page, &self.body, now, true)
    }
}
pub async fn fetch<C: Future<Output = ()>>(
    policy: &RemotePolicy,
    page: PageRequest,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    authorized: Authorized,
    now: u64,
    cancel: C,
) -> Result<Response, Error> {
    let hop = plan(policy, &page, answers, selected)?;
    if !authorized.matches(hop.request(), now) {
        return Err(Error::Denied);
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
        .resolve(registry::DOMAIN, hop.peer())
        .build()
        .map_err(|_| Error::Transport)?;
    let mut budget = policy.body_budget();
    let get = async {
        let mut response = client
            .get(page.url())
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .send()
            .await
            .map_err(|_| Error::Transport)?;
        let peer = response.remote_addr().ok_or(Error::Transport)?;
        hop.check_peer(peer).map_err(|_| Error::Denied)?;
        if response.status() != reqwest::StatusCode::OK || response.url().as_str() != page.url() {
            return Err(Error::Transport);
        }
        if response
            .headers()
            .get("content-encoding")
            .is_some_and(|v| v.as_bytes() != b"identity")
        {
            return Err(Error::Invalid);
        }
        let content = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .ok_or(Error::Invalid)?;
        if content.split(';').next().map(str::trim) != Some("application/json") {
            return Err(Error::Invalid);
        }
        if response.content_length().is_some_and(|n| n > MAX_BODY) {
            return Err(Error::Capacity);
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| Error::Transport)? {
            let n = chunk.len() as u64;
            budget.charge(n, n).map_err(|_| Error::Capacity)?;
            if (bytes.len() as u64)
                .checked_add(n)
                .is_none_or(|v| v > MAX_BODY)
            {
                return Err(Error::Capacity);
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    };
    let body = tokio::select! {biased; _=cancel=>return Err(Error::Cancelled),r=get=>r?};
    Ok(Response { page, body })
}
