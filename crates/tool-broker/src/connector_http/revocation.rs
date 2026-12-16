//! Explicit RFC 7009 HTTPS POST. No retry, redirect, bearer header or
//! provider error body disclosure. HTTP 200 is acknowledgement only.
use super::{Dns, Error, Hash, authorize, digest, dns, field};
use crate::{
    Action, Approval, Policy, Request,
    connector_oauth::{
        Binding,
        revocation::{Attempt, Outcome, Receipt},
    },
    web_policy::{HopPlan, RemotePolicy},
};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

pub fn plan_dns(
    remote: &RemotePolicy,
    attempt: &Attempt,
    retired: &Binding,
    now: u64,
) -> Result<Dns, Error> {
    attempt.check(retired, now).map_err(Error::OAuth)?;
    dns(remote, &retired.scope, attempt.endpoint())
}
pub struct Post<'a> {
    hop: HopPlan<'a>,
    request: Request,
    body: Hash,
}
impl Post<'_> {
    pub fn request(&self) -> &Request {
        &self.request
    }
    pub fn endpoint(&self) -> &str {
        self.hop.target().url()
    }
}
pub fn plan_post<'a>(
    remote: &RemotePolicy,
    attempt: &'a Attempt,
    retired: &Binding,
    now: u64,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Post<'a>, Error> {
    attempt.check(retired, now).map_err(Error::OAuth)?;
    let hop = remote
        .plan_hop(&retired.scope, attempt.endpoint(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let body = digest(attempt.body());
    let mut h = Sha256::new();
    h.update(b"f17-revocation-https-v1");
    h.update(hop.request().fingerprint);
    h.update(attempt.request().fingerprint);
    h.update(body);
    field(&mut h, attempt.endpoint().as_bytes());
    Ok(Post {
        hop,
        request: Request {
            scope: retired.scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        },
        body,
    })
}
/// Every result consumes the attempt; no retry even when preflight rejects.
/// current returns Some only while authoritative host says exact old binding
/// remains retired. Host must serialize new login with remote revocation.
pub async fn send<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    attempt: Attempt,
    retired: &Binding,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    approval: Approval,
    mut current: impl FnMut(Hash) -> Option<u64>,
    cancel: C,
) -> Receipt {
    let outcome = async {
        let Some(now) = current(attempt.batch_id()) else {
            return Outcome::NotSent;
        };
        let Ok(post) = plan_post(remote, &attempt, retired, now, answers, selected) else {
            return Outcome::NotSent;
        };
        if authorize(post.request(), policy, approval, now).is_err()
            || digest(attempt.body()) != post.body
        {
            return Outcome::NotSent;
        }
        let Ok(client) = reqwest::Client::builder()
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
            .resolve(post.hop.target().domain(), post.hop.peer())
            .build()
        else {
            return Outcome::NotSent;
        };
        let Some(now2) = current(attempt.batch_id()) else {
            return Outcome::NotSent;
        };
        if now2 < now || attempt.check(retired, now2).is_err() {
            return Outcome::NotSent;
        }
        let request = client
            .post(post.endpoint())
            .header("Accept-Encoding", "identity")
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(attempt.body().to_vec());
        let result =
            tokio::select! { biased; _=cancel=>return Outcome::Unknown, r=request.send()=>r };
        let Ok(response) = result else {
            return Outcome::Unknown;
        };
        let Some(peer) = response.remote_addr() else {
            return Outcome::Unknown;
        };
        if post.hop.check_peer(peer).is_err() || response.url().as_str() != post.endpoint() {
            return Outcome::Unknown;
        }
        let Some(now3) = current(attempt.batch_id()) else {
            return Outcome::Unknown;
        };
        if now3 < now2 || attempt.check(retired, now3).is_err() {
            return Outcome::Unknown;
        }
        // RFC 7009 ignores the response body. Do not buffer or parse it.
        if response.status() == reqwest::StatusCode::OK {
            Outcome::Acknowledged
        } else {
            Outcome::Unknown
        }
    }
    .await;
    attempt.receipt(outcome)
}
