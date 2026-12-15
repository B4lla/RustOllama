//! Optional principal-local HTTPS connector consumer. No generic HTTP,
//! arbitrary endpoint, credentials in URLs/arguments, or raw remote output.
//! The daemon MUST authenticate the account, register exact provider IDs,
//! verify read-only scope and zero additional cost, and enforce actual egress.
//! TLS, a fixed origin and a validated response are not an OS firewall.
//! This feature is opt-in until the product host and live tests are ready.
use super::{
    AccountKey, Grant, Hash, Outcome,
    connector_adapter::{Prepared, ReadAction, Request},
    host,
    supervised::{ConnectorSupervisor, Control, LaunchError, Observation, Terminal},
};
use reqwest::{
    Client, Url,
    header::{ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONNECTION, HeaderValue},
};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::time::Duration;
use tokio::{sync::watch, task::JoinHandle};

const MAX_BODY: usize = 1024 * 1024;
const MAX_ID: usize = 128;
const MAX_TOKEN: usize = 2560;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Scope,
    Configuration,
    Consumed,
}

/// Registry-owned exact target. Constructed only from verified provider
/// identifiers, never from a model/worker. The opaque references are derived
/// from the full owner/account/provider/tenant/resource tuple, not tokens.
#[derive(Clone)]
pub struct Target {
    account: AccountKey,
    request: Request,
    tenant: String,
    resource: String,
}

fn identifier(value: &str, prefix: &str) -> bool {
    value.len() > prefix.len()
        && value.len() <= MAX_ID
        && value.starts_with(prefix)
        && value.as_bytes()[0].is_ascii_alphanumeric()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn digest(domain: &[u8], fields: &[&[u8]]) -> Hash {
    let mut h = Sha256::new();
    h.update(domain);
    for field in fields {
        h.update((field.len() as u64).to_be_bytes());
        h.update(field);
    }
    h.finalize().into()
}

impl Target {
    /// Explicit team (Vercel), organization (Neon), or connected account
    /// (Stripe) only. No fallback to a personal/default tenant.
    pub fn new(
        account: AccountKey,
        action: ReadAction,
        tenant: &str,
        resource: &str,
    ) -> Result<Self, Error> {
        if account.provider.as_str() != action.connector().provider_id() {
            return Err(Error::Scope);
        }
        let valid = match action {
            ReadAction::VercelProject => {
                identifier(tenant, "team_") && identifier(resource, "prj_")
            }
            ReadAction::NeonProject => identifier(tenant, "org-") && identifier(resource, ""),
            ReadAction::StripeProduct => {
                identifier(tenant, "acct_") && identifier(resource, "prod_")
            }
        };
        if !valid {
            return Err(Error::Invalid);
        }
        let tenant_id = digest(
            b"rustollama.https.tenant.v1",
            &[
                account.owner.as_str().as_bytes(),
                account.provider.as_str().as_bytes(),
                account.account.as_str().as_bytes(),
                tenant.as_bytes(),
            ],
        );
        let resource_id = digest(
            b"rustollama.https.resource.v1",
            &[&tenant_id, resource.as_bytes()],
        );
        let request = Request::new(action, tenant_id, resource_id).map_err(|_| Error::Invalid)?;
        Ok(Self {
            account,
            request,
            tenant: tenant.to_owned(),
            resource: resource.to_owned(),
        })
    }

    /// Exact registry account, without exposing identifiers or credentials.
    pub fn account(&self) -> &AccountKey { &self.account }

    /// Fixed official origin for the typed action; no URL from a worker.
    pub fn egress_domain(&self) -> &'static str {
        match self.request.action() {
            ReadAction::VercelProject => "api.vercel.com",
            ReadAction::NeonProject => "console.neon.tech",
            ReadAction::StripeProduct => "api.stripe.com",
        }
    }

    /// The current supervisor has a fixed response-body budget. A more
    /// restrictive host policy must refuse this adapter rather than silently
    /// widening that budget.
    pub fn max_response_bytes(&self) -> u64 { MAX_BODY as u64 }


    pub fn request(&self) -> &Request {
        &self.request
    }

    fn url(&self) -> Result<Url, Error> {
        let value = match self.request.action() {
            ReadAction::VercelProject => {
                format!("https://api.vercel.com/v9/projects/{}", self.resource)
            }
            ReadAction::NeonProject => format!(
                "https://console.neon.tech/api/v2/projects/{}",
                self.resource
            ),
            ReadAction::StripeProduct => {
                format!("https://api.stripe.com/v1/products/{}", self.resource)
            }
        };
        let mut url = Url::parse(&value).map_err(|_| Error::Configuration)?;
        if self.request.action() == ReadAction::VercelProject {
            url.query_pairs_mut().append_pair("teamId", &self.tenant);
        }
        Ok(url)
    }

    fn matches(&self, prepared: &Prepared) -> bool {
        &self.account == prepared.account() && &self.request == prepared.request()
    }
}

/// Best-effort clearing of application-owned temporary bytes. HTTP/TLS
/// library copies and kernel buffers are outside this guarantee.
struct PrivateBytes(Vec<u8>);
impl Drop for PrivateBytes {
    fn drop(&mut self) {
        self.0.fill(0);
        std::hint::black_box(&mut self.0);
    }
}

fn auth_header(secret: &[u8], action: ReadAction) -> Result<HeaderValue, Error> {
    if secret.is_empty()
        || secret.len() > MAX_TOKEN
        || !secret.iter().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(*b, b'_' | b'-' | b'.' | b'~' | b'+' | b'/' | b'=')
        })
    {
        return Err(Error::Invalid);
    }
    // Stripe must be provisioned with a restricted API key. The host
    // must independently verify its exact read permissions and tenant.
    if action == ReadAction::StripeProduct
        && !(secret.starts_with(b"rk_test_") || secret.starts_with(b"rk_live_"))
    {
        return Err(Error::Scope);
    }
    let mut bytes = PrivateBytes(Vec::with_capacity(7 + secret.len()));
    bytes.0.extend_from_slice(b"Bearer ");
    bytes.0.extend_from_slice(secret);
    let mut value = HeaderValue::from_bytes(&bytes.0).map_err(|_| Error::Invalid)?;
    value.set_sensitive(true);
    Ok(value)
}

fn client() -> Result<Client, Error> {
    // Fresh client, no automatic proxy/redirects, no pooled idle sockets.
    // HTTP/1 only; no application retry. No disabling TLS verification.
    Client::builder()
        .use_rustls_tls()
        .https_only(true)
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .referer(false)
        .http1_only()
        .pool_max_idle_per_host(0)
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|_| Error::Configuration)
}

fn build_request(
    client: &Client,
    target: &Target,
    secret: &[u8],
) -> Result<reqwest::Request, Error> {
    let mut builder = client
        .get(target.url()?)
        .header(AUTHORIZATION, auth_header(secret, target.request.action())?)
        .header(ACCEPT, "application/json")
        .header(ACCEPT_ENCODING, "identity")
        .header(CONNECTION, "close");
    if target.request.action() == ReadAction::StripeProduct {
        builder = builder.header("Stripe-Account", target.tenant.as_str());
    }
    builder.build().map_err(|_| Error::Configuration)
}

#[derive(Deserialize)]
struct VercelProject<'a> {
    id: &'a str,
    #[serde(rename = "accountId")]
    account_id: &'a str,
}
#[derive(Deserialize)]
struct NeonResponse<'a> {
    #[serde(borrow)]
    project: NeonProject<'a>,
}
#[derive(Deserialize)]
struct NeonProject<'a> {
    id: &'a str,
    org_id: &'a str,
}
#[derive(Deserialize)]
struct StripeProduct<'a> {
    id: &'a str,
    object: &'a str,
}

fn verified_body(target: &Target, body: &[u8]) -> bool {
    if body.is_empty() || body.len() > MAX_BODY {
        return false;
    }
    match target.request.action() {
        ReadAction::VercelProject => serde_json::from_slice::<VercelProject<'_>>(body)
            .is_ok_and(|p| p.id == target.resource && p.account_id == target.tenant),
        ReadAction::NeonProject => serde_json::from_slice::<NeonResponse<'_>>(body)
            .is_ok_and(|p| p.project.id == target.resource && p.project.org_id == target.tenant),
        // Stripe scopes the product request by the explicit Stripe-Account
        // header. The product response does not itself echo the account.
        ReadAction::StripeProduct => serde_json::from_slice::<StripeProduct<'_>>(body)
            .is_ok_and(|p| p.id == target.resource && p.object == "product"),
    }
}

async fn read_once(client: Client, request: reqwest::Request, target: Target) -> Outcome {
    let Ok(mut response) = client.execute(request).await else {
        return Outcome::Ambiguous;
    };
    if response.status() != reqwest::StatusCode::OK
        || response
            .content_length()
            .is_some_and(|n| n > MAX_BODY as u64)
    {
        return Outcome::Ambiguous;
    }
    // Only the required fields are borrowed during JSON verification.
    // Never return or print response body, headers, errors, or identifiers.
    let mut body = PrivateBytes(Vec::with_capacity(MAX_BODY));
    loop {
        match response.chunk().await {
            Ok(Some(chunk)) if chunk.len() <= MAX_BODY.saturating_sub(body.0.len()) => {
                body.0.extend_from_slice(&chunk)
            }
            Ok(None) => break,
            _ => return Outcome::Ambiguous,
        }
    }
    if verified_body(&target, &body.0) {
        Outcome::Completed
    } else {
        Outcome::Ambiguous
    }
}

async fn stop_wait(receiver: &mut watch::Receiver<bool>) {
    loop {
        if *receiver.borrow() {
            return;
        }
        if receiver.changed().await.is_err() {
            return;
        }
    }
}

struct Flight {
    grant: Grant,
    handle: Hash,
    stop: watch::Sender<bool>,
    join: Option<JoinHandle<Outcome>>,
}

/// One-shot supervisor for one registered target. Network I/O is outside
/// the service mutex. Dropping or cancelling a pending request does not
/// prove the server stopped: ambiguous reports never authorize completion.
pub struct HttpsSupervisor {
    target: Target,
    flight: Option<Flight>,
}

impl HttpsSupervisor {
    pub fn new(target: Target) -> Self {
        Self {
            target,
            flight: None,
        }
    }

    /// Principal-local entrypoint for the registered target. Derive the
    /// request from that same target, rather than accepting a second
    /// separately supplied resource. The broker still validates the grant
    /// and independently verified host observation.
    pub async fn start<B: crate::credential_vault::OsStore>(
        service: std::sync::Arc<tokio::sync::Mutex<host::Service<B>>>,
        clock: &impl host::Clock,
        grant: Grant,
        peer: super::Node,
        live: &super::Live,
        observation: &super::connector_adapter::HostObservation,
        target: Target,
    ) -> Result<host::ConnectorRun<B, Self>, host::Error> {
        let request = target.request().clone();
        host::ConnectorRun::start(
            service,
            clock,
            grant,
            peer,
            live,
            &request,
            observation,
            Self::new(target),
        )
        .await
    }

    /// Registered launch for a host running the maintenance loop.
    pub async fn start_registered<B: crate::credential_vault::OsStore>(
        service: std::sync::Arc<tokio::sync::Mutex<host::Service<B>>>,
        clock: &impl host::Clock,
        grant: Grant,
        peer: super::Node,
        live: &super::Live,
        observation: &super::connector_adapter::HostObservation,
        target: Target,
        registry: host::StopRegistry,
    ) -> Result<host::ConnectorRun<B, Self>, host::Error> {
        let request = target.request().clone();
        host::ConnectorRun::start_registered(
            service,
            clock,
            grant,
            peer,
            live,
            &request,
            observation,
            Self::new(target),
            registry,
        )
        .await
    }

    /// Local correlation only; this handle is not an authorization or
    /// a credential. Never send the supervisor itself to an IPC client.
    pub fn handle(&self) -> Option<Hash> {
        self.flight.as_ref().map(|flight| flight.handle)
    }

    pub async fn collect(&mut self, grant: &Grant, handle: Hash) -> Result<Observation, Error> {
        let flight = self.flight.as_mut().ok_or(Error::Consumed)?;
        if flight.grant != *grant || flight.handle != handle {
            return Err(Error::Scope);
        }
        let join = flight.join.as_mut().ok_or(Error::Consumed)?;
        let result = (&mut *join).await;
        flight.join = None;
        let outcome = result.unwrap_or(Outcome::Ambiguous);
        let completed = outcome == Outcome::Completed;
        Ok(Observation {
            grant: *grant,
            handle,
            terminal: Terminal::Connector {
                outcome,
                effects_resolved: completed,
                // The host's mandatory preflight must establish this policy.
                // A successful HTTP response alone does not verify billing.
                zero_additional_cost: completed,
            },
        })
    }

    pub fn request_stop(&self, grant: &Grant) -> Result<(), Error> {
        let flight = self.flight.as_ref().ok_or(Error::Consumed)?;
        if flight.grant != *grant {
            return Err(Error::Scope);
        }
        flight.stop.send_replace(true);
        Ok(())
    }
}

impl ConnectorSupervisor for HttpsSupervisor {
    fn launch(
        &mut self,
        grant: &Grant,
        prepared: &Prepared,
        secret: &[u8],
        mut control: Control,
    ) -> Result<Hash, LaunchError> {
        if self.flight.is_some() || !self.target.matches(prepared) || control.stop_requested() {
            return Err(LaunchError::Unavailable);
        }
        let runtime =
            tokio::runtime::Handle::try_current().map_err(|_| LaunchError::Unavailable)?;
        let client = client().map_err(|_| LaunchError::Unavailable)?;
        let request =
            build_request(&client, &self.target, secret).map_err(|_| LaunchError::Unavailable)?;
        let handle = digest(
            b"rustollama.https.flight.v1",
            &[
                &grant.broker_epoch,
                &grant.incarnation.to_be_bytes(),
                &grant.id.to_be_bytes(),
                &grant.nonce,
                &grant.audience.id,
                &grant.audience.epoch.to_be_bytes(),
                &grant.audience.certificate_spki,
                &grant.expires_ms.to_be_bytes(),
                &self.target.request.operation().digest(),
            ],
        );
        if handle == [0; 32] || control.stop_requested() {
            return Err(LaunchError::Unavailable);
        }
        let target = self.target.clone();
        let (stop, mut receiver) = watch::channel(false);
        let join=runtime.spawn(async move {
            let result=tokio::select! {
                biased;
                _=stop_wait(&mut receiver)=>Outcome::Ambiguous,
                observed=control.observe(read_once(client,request,target))=>observed.unwrap_or(Outcome::Ambiguous),
            };
            // A stop racing a ready result wins locally.
            if *receiver.borrow() || control.stop_requested() { Outcome::Ambiguous } else { result }
        });
        self.flight = Some(Flight {
            grant: *grant,
            handle,
            stop,
            join: Some(join),
        });
        Ok(handle)
    }
}
impl host::ConnectorCollector for HttpsSupervisor {
    fn stop_signal(&self) -> Option<host::StopSignal> {
        let flight = self.flight.as_ref()?;
        host::StopSignal::new(flight.grant, flight.handle, flight.stop.clone()).ok()
    }

    fn collect_terminal(
        &mut self,
        grant: Grant,
        handle: Hash,
    ) -> impl std::future::Future<Output = Result<Observation, host::Error>> + '_ {
        async move {
            self.collect(&grant, handle)
                .await
                .map_err(|_| host::Error::Recovery)
        }
    }
}

impl host::Stopper for HttpsSupervisor {
    fn request_stop(&mut self, grant: &Grant) -> Result<(), host::Error> {
        HttpsSupervisor::request_stop(self, grant).map_err(|_| host::Error::StopFailed)
    }
}
impl Drop for HttpsSupervisor {
    fn drop(&mut self) {
        if let Some(flight) = &self.flight {
            flight.stop.send_replace(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{AccountId, ProviderId};
    use ai_domain::OwnerId;
    fn account(provider: &str, name: &str) -> AccountKey {
        AccountKey {
            owner: OwnerId::parse("owner").unwrap_or_else(|_| panic!("owner")),
            provider: ProviderId::parse(provider).unwrap_or_else(|_| panic!("provider")),
            account: AccountId::parse(name).unwrap_or_else(|_| panic!("account")),
        }
    }
    fn target(action: ReadAction, tenant: &str, resource: &str) -> Target {
        Target::new(
            account(action.connector().provider_id(), "account"),
            action,
            tenant,
            resource,
        )
        .unwrap_or_else(|_| panic!("target"))
    }

    #[test]
    fn exact_origin_and_tenant_no_arbitrary_paths() {
        let v = target(ReadAction::VercelProject, "team_fixture", "prj_fixture");
        assert_eq!(
            v.url().ok().map(|u| u.to_string()).as_deref(),
            Some("https://api.vercel.com/v9/projects/prj_fixture?teamId=team_fixture")
        );
        let n = target(ReadAction::NeonProject, "org-fixture", "project-fixture");
        assert_eq!(
            n.url().ok().map(|u| u.to_string()).as_deref(),
            Some("https://console.neon.tech/api/v2/projects/project-fixture")
        );
        let s = target(ReadAction::StripeProduct, "acct_fixture", "prod_fixture");
        assert_eq!(
            s.url().ok().map(|u| u.to_string()).as_deref(),
            Some("https://api.stripe.com/v1/products/prod_fixture")
        );
        for value in [
            "prj_",
            "prj_../other",
            "prj_a%2fb",
            "prj_a?x=1",
            "prj_a#x",
            "prj_a@evil",
            "https://evil",
        ] {
            assert!(
                Target::new(
                    account("vercel", "account"),
                    ReadAction::VercelProject,
                    "team_fixture",
                    value
                )
                .is_err()
            );
        }
        assert!(
            Target::new(
                account("stripe", "account"),
                ReadAction::VercelProject,
                "team_fixture",
                "prj_fixture"
            )
            .is_err()
        );
    }

    #[test]
    fn opaque_references_bind_exact_account_and_target() {
        let a = target(ReadAction::VercelProject, "team_fixture", "prj_fixture");
        let b = target(ReadAction::VercelProject, "team_other", "prj_fixture");
        let c = target(ReadAction::VercelProject, "team_fixture", "prj_other");
        let d = Target::new(
            account("vercel", "other"),
            ReadAction::VercelProject,
            "team_fixture",
            "prj_fixture",
        )
        .unwrap_or_else(|_| panic!("target"));
        for other in [b, c, d] {
            assert_ne!(a.request(), other.request());
        }
    }

    #[tokio::test]
    async fn request_has_sensitive_header_and_explicit_stripe_account_without_network() {
        let s = target(ReadAction::StripeProduct, "acct_fixture", "prod_fixture");
        let c = client().unwrap_or_else(|_| panic!("client"));
        assert!(build_request(&c, &s, b"sk_test_fixture").is_err());
        assert!(build_request(&c, &s, b"rk_test_fixture\r\nInjected").is_err());
        let request =
            build_request(&c, &s, b"rk_test_fixture").unwrap_or_else(|_| panic!("request"));
        assert_eq!(request.method(), &reqwest::Method::GET);
        assert!(
            request
                .headers()
                .get(AUTHORIZATION)
                .is_some_and(HeaderValue::is_sensitive)
        );
        assert_eq!(
            request
                .headers()
                .get("stripe-account")
                .and_then(|h| h.to_str().ok()),
            Some("acct_fixture")
        );
        assert!(request.url().query().is_none());
        assert!(!request.url().as_str().contains("rk_test"));
    }

    #[test]
    fn response_verifies_identity_without_returning_payload() {
        let v = target(ReadAction::VercelProject, "team_fixture", "prj_fixture");
        assert!(verified_body(
            &v,
            br#"{"id":"prj_fixture","accountId":"team_fixture","private":"ignored"}"#
        ));
        assert!(!verified_body(
            &v,
            br#"{"id":"prj_fixture","accountId":"team_other"}"#
        ));
        assert!(!verified_body(
            &v,
            br#"{"id":"prj_fixture","id":"prj_fixture","accountId":"team_fixture"}"#
        ));
        let n = target(ReadAction::NeonProject, "org-fixture", "project-fixture");
        assert!(verified_body(
            &n,
            br#"{"project":{"id":"project-fixture","org_id":"org-fixture"}}"#
        ));
        assert!(!verified_body(
            &n,
            br#"{"project":{"id":"project-fixture"}}"#
        ));
        let s = target(ReadAction::StripeProduct, "acct_fixture", "prod_fixture");
        assert!(verified_body(
            &s,
            br#"{"id":"prod_fixture","object":"product"}"#
        ));
        assert!(!verified_body(
            &s,
            br#"{"id":"prod_fixture","object":"price"}"#
        ));
        assert!(!verified_body(&s, &vec![0; MAX_BODY + 1]));
    }
}
