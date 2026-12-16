//! Codex-only browser OAuth onboarding contract, isolated from inference.
//! It owns no subprocess, browser, vault, token or account-switching API.
//! The principal host must launch a reviewed, exclusive, fresh login process,
//! initialize it using the pinned schema, and serialize its bounded I/O.
//! An authenticated account receipt is registry input, not a broker grant.
use super::{Decoder, SOURCE_COMMIT, body, checked_id};
use crate::lifecycle::Digest;
use crate::{
    AccountKey, Billing,
    codex::{self, ConnectionId, Incoming},
};
use ai_domain::EvidenceId;
use serde::Deserialize;
use serde_json::{Value, json};

const MAX_TTL_MS: u64 = 10 * 60 * 1000;
const MAX_URL_BYTES: usize = 8192;
const MAX_EVENTS: usize = 128;
const AUTH_PREFIX: &str = "https://auth.openai.com/oauth/authorize?";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Review,
    Clock,
    Correlation,
    State,
    Decode,
    Unsupported,
    Limit,
    Io,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Fresh,
    CheckingEmpty,
    Empty,
    Starting,
    BrowserReady,
    AwaitingLogin,
    LoginSucceeded,
    CheckingAccount,
    Verified,
    Cancelling,
    Reconcile,
}
/// Trusted host review. AccountKey is an intended registry slot, not an
/// assertion that the provider authenticated that identity. No credentials.
#[derive(Clone, PartialEq, Eq)]
pub struct Review {
    pub account: AccountKey,
    pub profile_root: Digest,
    pub release: Digest,
    pub schema: Digest,
    pub policy_revision: Digest,
    pub connection: ConnectionId,
    pub expected_identity: Option<Digest>,
    pub first_rpc: u64,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub evidence: EvidenceId,
    pub confirmed: bool,
    pub principal_local: bool,
    pub fresh_exclusive_profile: bool,
    pub no_active_runs: bool,
    pub official_config_verified: bool,
}
/// Borrowed provider metadata only. The host resolves identity through an
/// authenticated registry; never derive it from email or plan type alone.
pub struct AccountView<'a> {
    pub user_id: &'a str,
    pub email: Option<&'a str>,
    pub plan_type: &'a str,
    pub workspace_name: Option<&'a str>,
}
pub struct Verification {
    pub account: AccountKey,
    pub identity: Digest,
    pub profile_root: Digest,
    pub policy_revision: Digest,
    pub billing: Billing,
    pub evidence: EvidenceId,
    pub registry_slot_verified: bool,
    pub official_route_verified: bool,
    pub zero_additional_api_cost: bool,
    pub workspace_routing_verified: bool,
}
/// Registry metadata only; no secrets, OAuth URL or login ID.
/// A new broker grant and ordinary lifecycle/bootstrap review are still
/// required for inference. No provider session may be admitted from this
/// receipt alone. The receipt is deliberately not Clone or Serialize.
pub struct Receipt {
    account: AccountKey,
    identity: Digest,
    profile_root: Digest,
    release: Digest,
    schema: Digest,
    policy_revision: Digest,
    evidence: EvidenceId,
    verified_ms: u64,
}
impl Receipt {
    pub fn account(&self) -> &AccountKey {
        &self.account
    }
    pub fn identity(&self) -> Digest {
        self.identity
    }
    pub fn profile_root(&self) -> Digest {
        self.profile_root
    }
    pub fn release(&self) -> Digest {
        self.release
    }
    pub fn schema(&self) -> Digest {
        self.schema
    }
    pub fn policy_revision(&self) -> Digest {
        self.policy_revision
    }
    pub fn evidence(&self) -> &EvidenceId {
        &self.evidence
    }
    pub fn verified_ms(&self) -> u64 {
        self.verified_ms
    }
}
pub trait Host {
    /// Recheck exclusive physical ownership, no active runs, registry
    /// generation, revocation, release and policy at every step. The host
    /// must keep the profile locked until cleanup or successful registration.
    fn revalidate(&mut self, review: &Review, now: u64) -> bool;
    /// Verify the exact OAuth destination, redirect URI and official client
    /// configuration independently. Never log the full URL or its query.
    fn verify_oauth_url(&mut self, url: &str, review: &Review) -> bool;
    /// Open the official URL in the user's browser, not an embedded login
    /// scraper. Called only after explicit user confirmation.
    fn open_browser(&mut self, url: &str) -> Result<(), Error>;
    /// Resolve authenticated identity + workspace routing + effective
    /// configuration independently of the untrusted account payload.
    fn verify_account(
        &mut self,
        review: &Review,
        account: AccountView<'_>,
    ) -> Result<Verification, Error>;
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum Account {
    ApiKey,
    #[serde(rename_all = "camelCase")]
    Chatgpt {
        email: Option<String>,
        plan_type: String,
        workspace_name: Option<String>,
    },
    AmazonBedrock,
    Gcp,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountResponse {
    account: Option<Account>,
    user_id: Option<String>,
    requires_openai_auth: bool,
}
#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase")]
enum LoginResponse {
    #[serde(rename_all = "camelCase")]
    Chatgpt { login_id: String, auth_url: String },
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginCompleted {
    login_id: Option<String>,
    success: bool,
    error: Option<serde::de::IgnoredAny>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AccountUpdated {
    auth_mode: Option<String>,
    plan_type: Option<String>,
    reason: Option<String>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
enum CancelStatus {
    Canceled,
    NotFound,
}
#[derive(Deserialize)]
struct CancelResponse {
    status: CancelStatus,
}
#[derive(Deserialize)]
struct Notice {
    method: String,
}

fn id(s: &str) -> Result<(), Error> {
    checked_id(s).map(|_| ()).map_err(|_| Error::Decode)
}
fn safe_destination(url: &str) -> bool {
    // Deliberately narrow lexical filter in addition to the host's real URL
    // parser/redirect review. No other issuer, userinfo, port, fragment,
    // whitespace, backslash or encoded authority is accepted.
    url.len() <= MAX_URL_BYTES
        && url.starts_with(AUTH_PREFIX)
        && url.len() > AUTH_PREFIX.len()
        && url
            .bytes()
            .all(|b| b.is_ascii_graphic() && b != b'\\' && b != b'#')
}
fn nonzero(d: Digest) -> bool {
    d != [0; 32]
}

pub struct Attempt {
    review: Review,
    now: u64,
    next_id: u64,
    pending: Option<u64>,
    phase: Phase,
    login_id: Option<String>,
    browser_url: Option<String>,
    events: usize,
    receipt: Option<Receipt>,
}
impl Attempt {
    /// The caller supplies a fresh connection whose initialize handshake has
    /// completed, along with its next unused RPC ID. The normal inference
    /// bootstrap must run on a NEW connection after successful onboarding.
    pub fn new(
        review: Review,
        decoder: &Decoder,
        source_commit: &str,
        now: u64,
    ) -> Result<Self, Error> {
        if source_commit != SOURCE_COMMIT
            || decoder.release() != review.release
            || ![
                review.profile_root,
                review.release,
                review.schema,
                review.policy_revision,
            ]
            .into_iter()
            .all(nonzero)
            || review.expected_identity.is_some_and(|d| !nonzero(d))
            || review.first_rpc == 0
            || review.first_rpc > u64::MAX - 4
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms.saturating_sub(review.observed_ms) > MAX_TTL_MS
            || !review.confirmed
            || !review.principal_local
            || !review.fresh_exclusive_profile
            || !review.no_active_runs
            || !review.official_config_verified
        {
            return Err(Error::Review);
        }
        let next_id = review.first_rpc;
        Ok(Self {
            review,
            now,
            next_id,
            pending: None,
            phase: Phase::Fresh,
            login_id: None,
            browser_url: None,
            events: 0,
            receipt: None,
        })
    }
    pub fn phase(&self) -> Phase {
        self.phase
    }
    pub fn fail(&mut self) {
        self.phase = Phase::Reconcile;
        self.pending = None;
        self.browser_url = None;
        self.login_id = None;
        self.receipt = None;
    }
    /// A failed/cancelled/expired attempt is not permission to retry; a
    /// host must stop the login process and independently reconcile profile.
    fn live(&mut self, now: u64, host: &mut impl Host) -> Result<(), Error> {
        if self.phase == Phase::Reconcile {
            return Err(Error::State);
        }
        if now < self.now || now >= self.review.expires_ms {
            self.fail();
            return Err(Error::Clock);
        }
        self.now = now;
        if !host.revalidate(&self.review, now) {
            self.fail();
            return Err(Error::Review);
        }
        Ok(())
    }
    fn send(
        &mut self,
        method: &'static str,
        params: Value,
        next: Phase,
        write: impl FnOnce(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        if self.pending.is_some() {
            return Err(Error::State);
        }
        let rpc = self.next_id;
        self.next_id = rpc.checked_add(1).ok_or(Error::Limit)?;
        let mut frame = serde_json::to_vec(&json!({"id":rpc,"method":method,"params":params}))
            .map_err(|_| Error::Decode)?;
        frame.push(b'\n');
        if frame.len() > crate::framing::MAX_FRAME_BYTES {
            return Err(Error::Limit);
        }
        self.pending = Some(rpc);
        self.phase = next;
        // An error may mean a partial physical write. Never resend.
        if write(&frame).is_err() {
            self.fail();
            return Err(Error::Io);
        }
        Ok(())
    }
    pub fn read_account(
        &mut self,
        now: u64,
        host: &mut impl Host,
        write: impl FnOnce(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.live(now, host)?;
        let next = match self.phase {
            Phase::Fresh => Phase::CheckingEmpty,
            Phase::LoginSucceeded => Phase::CheckingAccount,
            _ => return Err(Error::State),
        };
        self.send("account/read", json!({"refreshToken":false}), next, write)
    }
    /// Explicit second step after confirming that the dedicated profile is
    /// actually signed out. No token, API key, device code or switch route.
    pub fn start(
        &mut self,
        now: u64,
        host: &mut impl Host,
        confirmed: bool,
        write: impl FnOnce(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.live(now, host)?;
        if self.phase != Phase::Empty || !confirmed {
            return Err(Error::State);
        }
        self.send(
            "account/login/start",
            json!({"type":"chatgpt"}),
            Phase::Starting,
            write,
        )
    }
    pub fn open(&mut self, now: u64, host: &mut impl Host, confirmed: bool) -> Result<(), Error> {
        self.live(now, host)?;
        if self.phase != Phase::BrowserReady || !confirmed {
            return Err(Error::State);
        }
        let url = self.browser_url.take().ok_or(Error::State)?;
        self.phase = Phase::AwaitingLogin;
        if !host.verify_oauth_url(&url, &self.review) || host.open_browser(&url).is_err() {
            self.fail();
            return Err(Error::Review);
        }
        Ok(())
    }
    pub fn cancel(
        &mut self,
        now: u64,
        host: &mut impl Host,
        write: impl FnOnce(&[u8]) -> Result<(), Error>,
    ) -> Result<(), Error> {
        self.live(now, host)?;
        if !matches!(self.phase, Phase::BrowserReady | Phase::AwaitingLogin) {
            return Err(Error::State);
        }
        let login = self.login_id.as_ref().ok_or(Error::State)?.clone();
        self.browser_url = None;
        self.send(
            "account/login/cancel",
            json!({"loginId":login}),
            Phase::Cancelling,
            write,
        )
    }

    /// Input is one bounded JSONL frame from the exact exclusive login
    /// process. Host may feed this using the existing framing::Decoder.
    /// No account event is accepted as proof of authentication.
    pub fn receive(
        &mut self,
        now: u64,
        connection: &ConnectionId,
        line: &str,
        host: &mut impl Host,
    ) -> Result<(), Error> {
        if connection != &self.review.connection {
            return Err(Error::Correlation);
        }
        self.live(now, host)?;
        if self.events >= MAX_EVENTS {
            self.fail();
            return Err(Error::Limit);
        }
        self.events += 1;
        let result = self.receive_inner(now, line, host);
        if result.is_err() {
            self.fail();
        }
        result
    }
    fn receive_inner(&mut self, now: u64, line: &str, host: &mut impl Host) -> Result<(), Error> {
        let incoming = codex::classify_line(line.as_bytes()).map_err(|_| Error::Decode)?;
        match incoming {
            Incoming::Success(rpc) if self.pending == Some(rpc) => {
                match self.phase {
                    Phase::CheckingEmpty => {
                        let v: AccountResponse = body(line, false).map_err(|_| Error::Decode)?;
                        if v.account.is_some() || v.user_id.is_some() || !v.requires_openai_auth {
                            return Err(Error::Review);
                        }
                        self.phase = Phase::Empty;
                    }
                    Phase::Starting => {
                        let LoginResponse::Chatgpt { login_id, auth_url } =
                            body(line, false).map_err(|_| Error::Decode)?;
                        id(&login_id)?;
                        if !safe_destination(&auth_url)
                            || !host.verify_oauth_url(&auth_url, &self.review)
                        {
                            return Err(Error::Review);
                        }
                        self.login_id = Some(login_id);
                        self.browser_url = Some(auth_url);
                        self.phase = Phase::BrowserReady;
                    }
                    Phase::CheckingAccount => {
                        let v: AccountResponse = body(line, false).map_err(|_| Error::Decode)?;
                        let Some(Account::Chatgpt {
                            email,
                            plan_type,
                            workspace_name,
                        }) = v.account
                        else {
                            return Err(Error::Review);
                        };
                        let user_id = v.user_id.as_deref().ok_or(Error::Review)?;
                        id(user_id)?;
                        id(&plan_type)?;
                        if !v.requires_openai_auth || plan_type == "unknown" {
                            return Err(Error::Review);
                        }
                        let v = host.verify_account(
                            &self.review,
                            AccountView {
                                user_id,
                                email: email.as_deref(),
                                plan_type: &plan_type,
                                workspace_name: workspace_name.as_deref(),
                            },
                        )?;
                        if v.account != self.review.account
                            || v.profile_root != self.review.profile_root
                            || v.policy_revision != self.review.policy_revision
                            || !nonzero(v.identity)
                            || self
                                .review
                                .expected_identity
                                .is_some_and(|d| d != v.identity)
                            || v.billing != Billing::Subscription
                            || v.evidence == self.review.evidence
                            || !v.registry_slot_verified
                            || !v.official_route_verified
                            || !v.zero_additional_api_cost
                            || !v.workspace_routing_verified
                        {
                            return Err(Error::Review);
                        }
                        self.receipt = Some(Receipt {
                            account: v.account,
                            identity: v.identity,
                            profile_root: v.profile_root,
                            release: self.review.release,
                            schema: self.review.schema,
                            policy_revision: v.policy_revision,
                            evidence: v.evidence,
                            verified_ms: now,
                        });
                        self.login_id = None;
                        self.phase = Phase::Verified;
                    }
                    Phase::Cancelling => {
                        let v: CancelResponse = body(line, false).map_err(|_| Error::Decode)?;
                        // Even a positive cancel ACK needs independent cleanup;
                        // a notFound may be a race with completed login.
                        match v.status {
                            CancelStatus::Canceled | CancelStatus::NotFound => self.fail(),
                        }
                        return Ok(());
                    }
                    _ => return Err(Error::State),
                }
                self.pending = None;
                Ok(())
            }
            Incoming::Notification(_) => {
                let v: Notice = serde_json::from_str(line).map_err(|_| Error::Decode)?;
                match v.method.as_str() {
                    "account/login/completed" => {
                        let v: LoginCompleted = body(line, true).map_err(|_| Error::Decode)?;
                        if !matches!(self.phase, Phase::AwaitingLogin | Phase::Cancelling)
                            || v.login_id.is_none()
                            || v.login_id != self.login_id
                        {
                            return Err(Error::Correlation);
                        }
                        if self.phase == Phase::Cancelling || !v.success || v.error.is_some() {
                            self.fail();
                            return Ok(());
                        }
                        self.phase = Phase::LoginSucceeded;
                        Ok(())
                    }
                    "account/updated" => {
                        let v: AccountUpdated = body(line, true).map_err(|_| Error::Decode)?;
                        if !matches!(
                            self.phase,
                            Phase::Starting
                                | Phase::BrowserReady
                                | Phase::AwaitingLogin
                                | Phase::LoginSucceeded
                                | Phase::CheckingAccount
                                | Phase::Cancelling
                        ) || v.auth_mode.as_deref().is_some_and(|m| m != "chatgpt")
                            || v.plan_type.as_deref().is_some_and(|p| p == "unknown")
                            || v.reason
                                .as_deref()
                                .is_some_and(|r| r != "workspaceRoutingReady" && r != "unknown")
                        {
                            return Err(Error::Review);
                        }
                        // Snapshot only. Read authoritative account + routing
                        // after success; this notification does not advance.
                        Ok(())
                    }
                    _ => Err(Error::Unsupported),
                }
            }
            _ => Err(Error::Correlation),
        }
    }

    /// Consume the one-time receipt after a final revalidation. Registration
    /// and credential generation belong to the separate central registry.
    pub fn take_receipt(&mut self, now: u64, host: &mut impl Host) -> Result<Receipt, Error> {
        self.live(now, host)?;
        if self.phase != Phase::Verified {
            return Err(Error::State);
        }
        self.receipt.take().ok_or(Error::State)
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountId, ProviderId};
    use ai_domain::OwnerId;
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn review() -> Review {
        Review {
            account: AccountKey {
                owner: OwnerId::parse("owner").unwrap(),
                provider: ProviderId::parse("codex").unwrap(),
                account: AccountId::parse("slot").unwrap(),
            },
            profile_root: [1; 32],
            release: [2; 32],
            schema: [3; 32],
            policy_revision: [4; 32],
            connection: ConnectionId::parse("login").unwrap(),
            expected_identity: Some([5; 32]),
            first_rpc: 2,
            observed_ms: 0,
            expires_ms: 100,
            evidence: ev("review"),
            confirmed: true,
            principal_local: true,
            fresh_exclusive_profile: true,
            no_active_runs: true,
            official_config_verified: true,
        }
    }
    fn attempt() -> Attempt {
        let r = review();
        let d = Decoder::new(
            super::super::Pin {
                source_commit: SOURCE_COMMIT.into(),
                release: r.release,
                schema_verified: true,
            },
            r.release,
        )
        .unwrap();
        Attempt::new(r, &d, SOURCE_COMMIT, 1).unwrap()
    }
    struct Fake {
        current: bool,
        opens: usize,
        identity: Digest,
    }
    impl Host for Fake {
        fn revalidate(&mut self, _: &Review, _: u64) -> bool {
            self.current
        }
        fn verify_oauth_url(&mut self, _: &str, _: &Review) -> bool {
            true
        }
        fn open_browser(&mut self, _: &str) -> Result<(), Error> {
            self.opens += 1;
            Ok(())
        }
        fn verify_account(
            &mut self,
            r: &Review,
            v: AccountView<'_>,
        ) -> Result<Verification, Error> {
            Ok(Verification {
                account: r.account.clone(),
                identity: self.identity,
                profile_root: r.profile_root,
                policy_revision: r.policy_revision,
                billing: Billing::Subscription,
                evidence: ev("identity"),
                registry_slot_verified: v.user_id == "expected",
                official_route_verified: true,
                zero_additional_api_cost: true,
                workspace_routing_verified: true,
            })
        }
    }
    fn host() -> Fake {
        Fake {
            current: true,
            opens: 0,
            identity: [5; 32],
        }
    }
    fn recv(a: &mut Attempt, h: &mut Fake, line: &str) -> Result<(), Error> {
        a.receive(2, &review().connection, line, h)
    }
    const EMPTY: &str =
        r#"{"id":2,"result":{"account":null,"userId":null,"requiresOpenaiAuth":true}}"#;
    const LOGIN: &str = r#"{"id":3,"result":{"type":"chatgpt","loginId":"login-id","authUrl":"https://auth.openai.com/oauth/authorize?state=opaque"}}"#;
    const DONE: &str = r#"{"method":"account/login/completed","params":{"loginId":"login-id","success":true,"error":null}}"#;
    const ACCOUNT: &str = r#"{"id":4,"result":{"account":{"type":"chatgpt","email":null,"planType":"plus"},"userId":"expected","requiresOpenaiAuth":true}}"#;
    fn start(a: &mut Attempt, h: &mut Fake) {
        a.read_account(2, h, |_| Ok(())).unwrap();
        recv(a, h, EMPTY).unwrap();
        a.start(2, h, true, |bytes| {
            let v: Value = serde_json::from_slice(bytes).unwrap();
            assert_eq!(v["params"], json!({"type":"chatgpt"}));
            Ok(())
        })
        .unwrap();
    }
    #[test]
    fn exact_read_login_browser_completion_and_account_read_required() {
        let mut a = attempt();
        let mut h = host();
        start(&mut a, &mut h);
        recv(&mut a, &mut h, LOGIN).unwrap();
        assert_eq!(h.opens, 0);
        assert!(a.take_receipt(2, &mut h).is_err());
        a.open(2, &mut h, true).unwrap();
        assert_eq!(h.opens, 1);
        assert!(a.open(2, &mut h, true).is_err());
        recv(&mut a, &mut h, DONE).unwrap();
        assert!(a.take_receipt(2, &mut h).is_err());
        a.read_account(2, &mut h, |_| Ok(())).unwrap();
        recv(&mut a, &mut h, ACCOUNT).unwrap();
        let receipt = a.take_receipt(2, &mut h).unwrap();
        assert_eq!(receipt.identity(), [5; 32]);
        assert!(a.take_receipt(2, &mut h).is_err());
    }
    #[test]
    fn existing_account_never_gets_overwritten() {
        let mut a = attempt();
        let mut h = host();
        a.read_account(2, &mut h, |_| Ok(())).unwrap();
        let existing = ACCOUNT.replace("\"id\":4", "\"id\":2");
        assert!(recv(&mut a, &mut h, &existing).is_err());
        assert_eq!(a.phase(), Phase::Reconcile);
        assert!(
            a.start(2, &mut h, true, |_| panic!("unexpected write"))
                .is_err()
        );
    }
    #[test]
    fn oauth_url_must_have_exact_issuer_and_path() {
        for bad in [
            "https://auth.openai.com.evil.test/oauth/authorize?x=1",
            "https://auth.openai.com@evil.test/oauth/authorize?x=1",
            "https://auth.openai.com/oauth/authorize?x=1#fragment",
            "https://auth.openai.com/oauth/authorize?x=1\\x",
            "http://auth.openai.com/oauth/authorize?x=1",
        ] {
            assert!(!safe_destination(bad));
        }
        let mut a = attempt();
        let mut h = host();
        start(&mut a, &mut h);
        assert!(
            recv(
                &mut a,
                &mut h,
                &LOGIN.replace("auth.openai.com", "evil.test")
            )
            .is_err()
        );
        assert_eq!(h.opens, 0);
    }
    #[test]
    fn wrong_login_id_or_unconfirmed_browser_fails_closed() {
        let mut a = attempt();
        let mut h = host();
        start(&mut a, &mut h);
        recv(&mut a, &mut h, LOGIN).unwrap();
        assert!(a.open(2, &mut h, false).is_err());
        a.open(2, &mut h, true).unwrap();
        assert!(recv(&mut a, &mut h, &DONE.replace("login-id", "other")).is_err());
        assert_eq!(a.phase(), Phase::Reconcile);
    }
    #[test]
    fn update_notification_never_authorizes_and_wrong_identity_rejected() {
        let mut a = attempt();
        let mut h = host();
        start(&mut a, &mut h);
        recv(&mut a, &mut h, LOGIN).unwrap();
        a.open(2, &mut h, true).unwrap();
        recv(&mut a, &mut h, r#"{"method":"account/updated","params":{"authMode":"chatgpt","planType":"plus","reason":"workspaceRoutingReady"}}"#).unwrap();
        assert_eq!(a.phase(), Phase::AwaitingLogin);
        recv(&mut a, &mut h, DONE).unwrap();
        a.read_account(2, &mut h, |_| Ok(())).unwrap();
        h.identity = [9; 32];
        assert!(recv(&mut a, &mut h, ACCOUNT).is_err());
        assert_eq!(a.phase(), Phase::Reconcile);
    }
    #[test]
    fn cancellation_and_partial_write_are_not_retryable() {
        let mut a = attempt();
        let mut h = host();
        start(&mut a, &mut h);
        recv(&mut a, &mut h, LOGIN).unwrap();
        a.cancel(2, &mut h, |_| Ok(())).unwrap();
        recv(&mut a, &mut h, r#"{"id":4,"result":{"status":"canceled"}}"#).unwrap();
        assert_eq!(a.phase(), Phase::Reconcile);
        let mut a = attempt();
        assert!(a.read_account(2, &mut h, |_| Err(Error::Io)).is_err());
        assert_eq!(a.phase(), Phase::Reconcile);
    }
    #[test]
    fn stale_connection_revocation_and_expiry_cannot_emit_login() {
        let mut a = attempt();
        let mut h = host();
        let other = ConnectionId::parse("other").unwrap();
        assert!(a.receive(2, &other, EMPTY, &mut h).is_err());
        assert_eq!(a.phase(), Phase::Fresh);
        a.read_account(2, &mut h, |_| Ok(())).unwrap();
        recv(&mut a, &mut h, EMPTY).unwrap();
        h.current = false;
        assert!(a.start(2, &mut h, true, |_| panic!("revoked")).is_err());
        let mut a = attempt();
        let mut h = host();
        assert!(a.read_account(100, &mut h, |_| panic!("expired")).is_err());
    }
}
