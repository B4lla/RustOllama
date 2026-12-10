//! Optional blocking worker transport. No auth, proxy, cookies, automatic
//! redirects, client-side decompression, or arbitrary request URL API.
//! Caller must run off UI thread. TLS and DNS pinning are not authorization.
use super::cache::{Cached, CatalogCache};
use super::{DownloadPlan, Endpoint, MAX_METADATA, Query, cache_etag, download_plan, parse};
use crate::{
    Error, Imported, Limits, Result, Store,
    acquisition::{self, Decision, Progress, Review, StagingLimits},
};
use reqwest::{
    Method, Url,
    blocking::{Client, Response as HttpResponse},
    header::{self, HeaderMap, HeaderValue},
    redirect::Policy,
};
use std::{
    collections::BTreeSet,
    io::Read,
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs},
    time::Duration,
};

const MAX_REDIRECTS: usize = 4;
const MAX_HOSTS: usize = 16;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Egress {
    /// Exact CDN names separately approved by trusted host. No wildcards.
    pub redirect_hosts: Vec<String>,
    pub connect_timeout_ms: u64,
    pub request_timeout_ms: u64,
}
fn host_ok(host: &str) -> bool {
    host.len() <= 253
        && host.contains('.')
        && host.split('.').all(|l| {
            !l.is_empty()
                && l.len() <= 63
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
        && host.parse::<IpAddr>().is_err()
}
impl Egress {
    pub fn validate(&self) -> Result<()> {
        let mut seen = BTreeSet::new();
        if self.redirect_hosts.len() > MAX_HOSTS
            || !(100..=30_000).contains(&self.connect_timeout_ms)
            || !(100..=3_600_000).contains(&self.request_timeout_ms)
            || self.request_timeout_ms < self.connect_timeout_ms
        {
            return Err(Error::Limit);
        }
        for h in &self.redirect_hosts {
            if !host_ok(h) || !seen.insert(h) {
                return Err(Error::Protocol);
            }
        }
        Ok(())
    }
}
/// Conservative IPv4 allowlist by exclusion; IPv6 disabled until reviewed.
/// Reject mixed public/private DNS answers rather than silently filtering.
pub fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(a == 0
        || a == 10
        || a == 127
        || a >= 224
        || (a == 100 && (64..=127).contains(&b))
        || (a == 169 && b == 254)
        || (a == 172 && (16..=31).contains(&b))
        || (a == 192 && (b == 168 || b == 0 || (b == 88 && c == 99)))
        || (a == 198 && (b == 18 || b == 19 || (b == 51 && c == 100)))
        || (a == 203 && b == 0 && c == 113))
}
fn addresses(host: &str) -> Result<Vec<SocketAddr>> {
    let mut v = Vec::new();
    for a in (host, 443).to_socket_addrs().map_err(|_| Error::Protocol)? {
        match a.ip() {
            IpAddr::V4(ip) if public_ipv4(ip) => {}
            _ => return Err(Error::Protocol),
        }
        if !v.contains(&a) {
            if v.len() >= 32 {
                return Err(Error::Limit);
            }
            v.push(a);
        }
    }
    if v.is_empty() {
        return Err(Error::Protocol);
    }
    Ok(v)
}
fn approved(url: &Url, origin: &str, policy: &Egress, redirect: bool) -> Result<String> {
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port_or_known_default() != Some(443)
        || url.fragment().is_some()
        || url.as_str().len() > 8192
    {
        return Err(Error::Protocol);
    }
    let host = url.host_str().ok_or(Error::Protocol)?;
    if !host_ok(host)
        || (host != origin && (!redirect || !policy.redirect_hosts.iter().any(|h| h == host)))
    {
        return Err(Error::Protocol);
    }
    Ok(host.to_owned())
}
fn client(host: &str, policy: &Egress) -> Result<(Client, Vec<SocketAddr>)> {
    let addrs = addresses(host)?;
    let c = Client::builder()
        .https_only(true)
        .redirect(Policy::none())
        .no_proxy()
        .connect_timeout(Duration::from_millis(policy.connect_timeout_ms))
        .timeout(Duration::from_millis(policy.request_timeout_ms))
        .resolve_to_addrs(host, &addrs)
        .build()
        .map_err(|_| Error::Protocol)?;
    Ok((c, addrs))
}
fn value(s: &str) -> Result<HeaderValue> {
    HeaderValue::from_str(s).map_err(|_| Error::Protocol)
}
fn one(headers: &HeaderMap, name: header::HeaderName) -> Result<Option<String>> {
    let all = headers.get_all(name);
    let mut iter = all.iter();
    let v = iter
        .next()
        .map(|v| v.to_str().map(str::to_owned).map_err(|_| Error::Protocol))
        .transpose()?;
    if iter.next().is_some() {
        return Err(Error::Protocol);
    }
    Ok(v)
}
fn identity(h: &HeaderMap) -> Result<bool> {
    Ok(one(h, header::CONTENT_ENCODING)?.is_none_or(|s| s.eq_ignore_ascii_case("identity")))
}
fn send_method(
    endpoint: &Endpoint,
    policy: &Egress,
    headers: &HeaderMap,
    redirects: bool,
    method: Method,
) -> Result<HttpResponse> {
    policy.validate()?;
    let mut url = Url::parse(&endpoint.url()).map_err(|_| Error::Protocol)?;
    for hop in 0..=MAX_REDIRECTS {
        let host = approved(&url, endpoint.host(), policy, hop > 0 && redirects)?;
        let (c, addrs) = client(&host, policy)?;
        // Headers constructed internally only: no Authorization, Cookie or
        // Referer. Signed redirect query is ephemeral; redact reqwest errors.
        let r = c
            .request(method.clone(), url.clone())
            .headers(headers.clone())
            .header(header::ACCEPT_ENCODING, "identity")
            .send()
            .map_err(|_| Error::Protocol)?;
        if r.remote_addr().is_none_or(|a| !addrs.contains(&a)) {
            return Err(Error::Protocol);
        }
        if !matches!(r.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            return Ok(r);
        }
        if !redirects || hop == MAX_REDIRECTS {
            return Err(Error::Protocol);
        }
        let location = one(r.headers(), header::LOCATION)?.ok_or(Error::Protocol)?;
        if location.len() > 8192 {
            return Err(Error::Limit);
        }
        let next = url.join(&location).map_err(|_| Error::Protocol)?;
        approved(&next, endpoint.host(), policy, true)?;
        url = next;
    }
    Err(Error::Protocol)
}
fn send(
    endpoint: &Endpoint,
    policy: &Egress,
    headers: &HeaderMap,
    redirects: bool,
) -> Result<HttpResponse> {
    send_method(endpoint, policy, headers, redirects, Method::GET)
}
/// HEAD only, no fallback to an unbounded GET. Strong validator and exact
/// length must match the selected immutable artifact. No body is stored.
pub fn discover_download_plan(
    query: &Query,
    metadata: &[u8],
    name: &str,
    license: &str,
    review: Review,
    policy: &Egress,
) -> Result<DownloadPlan> {
    if !review.download_confirmed || !review.license_reviewed || !review.source_verified {
        return Err(Error::State);
    }
    let s = super::select(query, metadata, name)?;
    // Validate license and artifact consent before any network request.
    let _ = download_plan(query, metadata, name, "\"probe\"", review, license, true)?;
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/octet-stream"),
    );
    let r = send_method(&s.endpoint, policy, &headers, true, Method::HEAD)?;
    let observed = response(&r)?;
    if observed.status != 200
        || !observed.identity_encoding
        || observed.content_range.is_some()
        || observed.content_length != s.artifact.bytes
    {
        return Err(Error::Protocol);
    }
    let etag = observed.etag.ok_or(Error::Protocol)?;
    download_plan(query, metadata, name, &etag, review, license, true)
}
/// Worker-only bounded response ownership. Callback may feed a local
/// transfer ledger with a borrowed reader, e.g. via a dedicated executor.
/// The response is dropped outside that executor. Never call on UI or
/// inside an async runtime. Caller must obtain and recheck exact offset.
pub fn with_download_response<T>(
    plan: &DownloadPlan,
    metadata: &[u8],
    license: &str,
    review: Review,
    policy: &Egress,
    request: &acquisition::Request,
    consume: impl FnOnce(&acquisition::Response, &mut dyn Read) -> Result<T>,
) -> Result<T> {
    let fresh = download_plan(
        &plan.selection.query,
        metadata,
        &plan.selection.artifact.name,
        &plan.spec.etag,
        review,
        license,
        true,
    )?;
    if &fresh != plan || fresh.spec.request(request.offset)? != *request || request.verify_only {
        return Err(Error::Stale);
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Some(range) = &request.range {
        headers.insert(header::RANGE, value(range)?);
    }
    if let Some(tag) = &request.if_range {
        headers.insert(header::IF_RANGE, value(tag)?);
    }
    let mut r = send(&fresh.selection.endpoint, policy, &headers, true)?;
    let observed = response(&r)?;
    // Host decides transient/restart outcomes from headers; only a Receive
    // decision can be consumed by the CAS receive API.
    consume(&observed, &mut r)
}
fn body(mut r: HttpResponse) -> Result<Vec<u8>> {
    if !identity(r.headers())? || r.content_length().is_some_and(|n| n > MAX_METADATA as u64) {
        return Err(Error::Limit);
    }
    let mut out = Vec::new();
    r.by_ref()
        .take(MAX_METADATA as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|_| Error::Protocol)?;
    if out.len() > MAX_METADATA {
        return Err(Error::Limit);
    }
    Ok(out)
}
/// Explicit metadata refresh. No cache hit causes a network request unless
/// caller confirms it. 304 is bound to a reviewed cached ETag. No redirects
/// for metadata, no pagination links, no private/gated authentication.
pub fn refresh(
    cache: &CatalogCache,
    query: &Query,
    policy: &Egress,
    at: u64,
    confirmed: bool,
) -> Result<Cached> {
    if !confirmed {
        return Err(Error::State);
    }
    let old = cache.latest(query, at, 0)?;
    let mut headers = HeaderMap::new();
    headers.insert(header::ACCEPT,HeaderValue::from_static("application/json, application/vnd.docker.distribution.manifest.v2+json, application/vnd.oci.image.manifest.v1+json"));
    if let Some(etag) = old.as_ref().and_then(|r| r.etag.as_deref()) {
        headers.insert(header::IF_NONE_MATCH, value(etag)?);
    }
    let r = send(&query.endpoint()?, policy, &headers, false)?;
    let etag = one(r.headers(), header::ETAG)?;
    if etag.as_ref().is_some_and(|s| !cache_etag(s)) {
        return Err(Error::Protocol);
    }
    match r.status().as_u16() {
        304 => cache.revalidated(
            query,
            old.as_ref().ok_or(Error::Protocol)?,
            etag.as_deref(),
            at,
        ),
        200 => {
            let b = body(r)?;
            parse(query, &b)?;
            cache.store(query, &b, etag.as_deref(), at)
        }
        _ => Err(Error::Protocol),
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DownloadStep {
    Progress(Progress),
    VerifyComplete,
    RestartRequired,
    Retry { delay_ms: u64 },
    Rejected,
}
fn response(r: &HttpResponse) -> Result<acquisition::Response> {
    let h = r.headers();
    let content_length = one(h, header::CONTENT_LENGTH)?
        .map(|s| s.parse::<u64>().map_err(|_| Error::Protocol))
        .transpose()?;
    Ok(acquisition::Response {
        status: r.status().as_u16(),
        etag: one(h, header::ETAG)?,
        content_range: one(h, header::CONTENT_RANGE)?,
        content_length,
        identity_encoding: identity(h)?,
        transport_verified: true,
    })
}
/// Single bounded step, not an unattended loop. Retry count and jitter
/// supplied by host, no automatic sleeps/restart. Rebuild reviewed plan
/// from metadata bytes every time; no arbitrary URL or mutable plan trust.
pub fn receive_step(
    store: &mut Store,
    plan: &DownloadPlan,
    metadata: &[u8],
    license: &str,
    review: Review,
    policy: &Egress,
    staging: StagingLimits,
    retried: u32,
    base_ms: u64,
    jitter_ms: u64,
    progress: impl FnMut(u64) -> bool,
) -> Result<DownloadStep> {
    let fresh = download_plan(
        &plan.selection.query,
        metadata,
        &plan.selection.artifact.name,
        &plan.spec.etag,
        review,
        license,
        true,
    )?;
    if &fresh != plan {
        return Err(Error::Stale);
    }
    let req = store.download_request(&plan.spec, review, staging)?;
    if req.verify_only {
        return Ok(DownloadStep::VerifyComplete);
    }
    let mut headers = HeaderMap::new();
    headers.insert(
        header::ACCEPT,
        HeaderValue::from_static("application/octet-stream"),
    );
    if let Some(range) = &req.range {
        headers.insert(header::RANGE, value(range)?);
    }
    if let Some(tag) = &req.if_range {
        headers.insert(header::IF_RANGE, value(tag)?);
    }
    let r = send(&fresh.selection.endpoint, policy, &headers, true)?;
    let response = response(&r)?;
    match acquisition::decide(&plan.spec, req.offset, &response)? {
        Decision::Receive { .. } => Ok(DownloadStep::Progress(store.receive_download(
            &plan.spec,
            review,
            staging,
            (&req, &response),
            r,
            progress,
        )?)),
        Decision::RestartRequired => Ok(DownloadStep::RestartRequired),
        Decision::VerifyComplete => Ok(DownloadStep::VerifyComplete),
        Decision::RetryTransient => {
            Ok(
                acquisition::retry_delay(Decision::RetryTransient, retried, base_ms, jitter_ms)
                    .map_or(DownloadStep::Rejected, |delay_ms| DownloadStep::Retry {
                        delay_ms,
                    }),
            )
        }
        Decision::Reject => Ok(DownloadStep::Rejected),
    }
}
/// Publication reuses the legacy verified GGUF import. No CAS catalog
/// admission or runtime start; that remains a separate reviewed migration.
pub fn finalize(
    store: &mut Store,
    plan: &DownloadPlan,
    metadata: &[u8],
    license: &str,
    review: Review,
    staging: StagingLimits,
    limits: Limits,
    progress: impl FnMut(u64) -> bool,
) -> Result<Imported> {
    let fresh = download_plan(
        &plan.selection.query,
        metadata,
        &plan.selection.artifact.name,
        &plan.spec.etag,
        review,
        license,
        true,
    )?;
    if &fresh != plan {
        return Err(Error::Stale);
    }
    store.finalize_download(&plan.spec, review, staging, limits, progress)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn address_policy_rejects_special_ipv4() {
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "100.64.0.1",
            "169.254.169.254",
            "172.16.0.1",
            "192.168.0.1",
            "192.0.2.1",
            "198.18.0.1",
            "198.51.100.1",
            "203.0.113.1",
            "224.0.0.1",
        ] {
            assert!(!ip.parse::<Ipv4Addr>().is_ok_and(public_ipv4));
        }
        assert!("1.1.1.1".parse::<Ipv4Addr>().is_ok_and(public_ipv4));
    }
    #[test]
    fn redirect_policy_rejects_unapproved_hosts_and_credentials() -> Result<()> {
        let p = Egress {
            redirect_hosts: vec!["cdn.example.org".into()],
            connect_timeout_ms: 1000,
            request_timeout_ms: 10000,
        };
        for url in [
            "http://huggingface.co/x",
            "https://127.0.0.1/x",
            "https://huggingface.co.evil.example/x",
            "https://user@huggingface.co/x",
            "https://huggingface.co:444/x",
            "https://huggingface.co/x#fragment",
            "https://other.example/x",
        ] {
            assert!(
                approved(
                    &Url::parse(url).map_err(|_| Error::Protocol)?,
                    "huggingface.co",
                    &p,
                    true
                )
                .is_err()
            );
        }
        let u =
            Url::parse("https://cdn.example.org/x?sig=ephemeral").map_err(|_| Error::Protocol)?;
        assert!(approved(&u, "huggingface.co", &p, false).is_err());
        assert!(approved(&u, "huggingface.co", &p, true).is_ok());
        Ok(())
    }
    #[test]
    fn duplicate_headers_are_rejected() -> Result<()> {
        let mut h = HeaderMap::new();
        h.append(header::ETAG, value("\"a\"")?);
        h.append(header::ETAG, value("\"b\"")?);
        assert!(one(&h, header::ETAG).is_err());
        Ok(())
    }
}
