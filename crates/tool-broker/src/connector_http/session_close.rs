//! Restricted DELETE for explicit legacy MCP session closure.
use super::{Dns, Error, Hash, authorize, dns};
use crate::{
    Action, Approval, Policy, Request,
    connector_oauth::{Binding, Token},
    mcp_legacy::close::{Attempt, Outcome, Receipt, classify},
    web_policy::{HopPlan, RemotePolicy},
};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    net::{IpAddr, Ipv4Addr},
    time::Duration,
};

fn bearer<'a>(
    attempt: &Attempt,
    live: &Binding,
    token: &'a Token,
    now: u64,
) -> Result<&'a str, Error> {
    attempt.check(live, now).map_err(|_| Error::Stale)?;
    if token.authorization_id() != attempt.target().authorization {
        return Err(Error::Stale);
    }
    token
        .bearer(live, attempt.endpoint(), now)
        .map_err(Error::OAuth)
}
pub fn plan_dns(
    remote: &RemotePolicy,
    attempt: &Attempt,
    live: &Binding,
    token: &Token,
    now: u64,
) -> Result<Dns, Error> {
    bearer(attempt, live, token, now)?;
    dns(remote, &live.scope, attempt.endpoint())
}
pub struct Delete<'a> {
    hop: HopPlan<'a>,
    request: Request,
}
impl Delete<'_> {
    pub fn request(&self) -> &Request {
        &self.request
    }
}
pub fn plan_delete<'a>(
    remote: &RemotePolicy,
    attempt: &'a Attempt,
    live: &Binding,
    token: &Token,
    now: u64,
    answers: &[IpAddr],
    selected: Ipv4Addr,
) -> Result<Delete<'a>, Error> {
    bearer(attempt, live, token, now)?;
    let hop = remote
        .plan_hop(&live.scope, attempt.endpoint(), 0, answers, selected)
        .map_err(|_| Error::Denied)?;
    let mut h = Sha256::new();
    h.update(b"f17-legacy-session-delete-v1");
    h.update(attempt.id());
    h.update(hop.request().fingerprint);
    Ok(Delete {
        hop,
        request: Request {
            scope: live.scope.clone(),
            action: Action::Network,
            fingerprint: h.finalize().into(),
        },
    })
}
/// current verifies the exact close fence and live host authority before
/// dispatch and after response. Must be serialized with reconnect/refresh.
/// No retry, redirect, body consumption or provider error logging.
pub async fn send<C: Future<Output = ()>>(
    remote: &RemotePolicy,
    attempt: Attempt,
    live: &Binding,
    token: &Token,
    answers: &[IpAddr],
    selected: Ipv4Addr,
    policy: &Policy,
    approval: Approval,
    mut current: impl FnMut(Hash) -> Option<u64>,
    cancel: C,
) -> Receipt {
    let outcome = async {
        let Some(now) = current(attempt.id()) else {
            return Outcome::NotSent;
        };
        let Ok(delete) = plan_delete(remote, &attempt, live, token, now, answers, selected) else {
            return Outcome::NotSent;
        };
        if authorize(delete.request(), policy, approval, now).is_err() {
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
            .resolve(delete.hop.target().domain(), delete.hop.peer())
            .build()
        else {
            return Outcome::NotSent;
        };
        let Some(now2) = current(attempt.id()) else {
            return Outcome::NotSent;
        };
        if now2 < now {
            return Outcome::NotSent;
        }
        let Ok(access) = bearer(&attempt, live, token, now2) else {
            return Outcome::NotSent;
        };
        let Ok(mut auth) = reqwest::header::HeaderValue::from_str(&format!("Bearer {access}"))
        else {
            return Outcome::NotSent;
        };
        let Ok(mut session) = reqwest::header::HeaderValue::from_str(attempt.session()) else {
            return Outcome::NotSent;
        };
        auth.set_sensitive(true);
        session.set_sensitive(true);
        let request = client
            .delete(attempt.endpoint())
            .header(reqwest::header::AUTHORIZATION, auth)
            .header("Mcp-Session-Id", session)
            .header("MCP-Protocol-Version", attempt.version().as_str())
            .header("Accept-Encoding", "identity");
        let result = tokio::select! {biased;_=cancel=>return Outcome::Unknown,r=request.send()=>r};
        let Ok(response) = result else {
            return Outcome::Unknown;
        };
        let Some(peer) = response.remote_addr() else {
            return Outcome::Unknown;
        };
        if delete.hop.check_peer(peer).is_err() || response.url().as_str() != attempt.endpoint() {
            return Outcome::Unknown;
        }
        let Some(now3) = current(attempt.id()) else {
            return Outcome::Unknown;
        };
        if now3 < now2 || bearer(&attempt, live, token, now3).is_err() {
            return Outcome::Unknown;
        }
        classify(response.status().as_u16())
    }
    .await;
    attempt.receipt(outcome)
}
