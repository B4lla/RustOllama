//! F11 supervised fetch state machine. No DNS, sockets, HTTP client, TLS,
//! HTML parsing or authentication. Host must enforce transport and live
//! policy independently, including while a blocking effect is in progress.
mod source;
use super::{BodyBudget, Error as PolicyError, RemotePolicy};
use crate::{Action, Approval, Policy, Request, Scope};
use sha2::{Digest, Sha256};
pub use source::{SourceRun, SourceRuns};
use std::{
    collections::BTreeSet,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    sync::atomic::{AtomicU64, Ordering},
};

pub type Hash = [u8; 32];
const MAX_TEXT: usize = 256 * 1024;
const MAX_TTL: u64 = 120_000;
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Policy(PolicyError),
    Denied,
    State,
    Stale,
    Clock,
    Limit,
    Transport,
    Content,
    Evidence,
}
impl From<PolicyError> for Error {
    fn from(e: PolicyError) -> Self {
        Self::Policy(e)
    }
}
fn field(h: &mut Sha256, b: &[u8]) {
    h.update((b.len() as u64).to_be_bytes());
    h.update(b);
}
fn nonzero(h: Hash) -> bool {
    h != [0; 32]
}
fn policy_hash(p: &RemotePolicy) -> Hash {
    let mut h = Sha256::new();
    field(&mut h, b"f11-policy-snapshot-v1");
    field(&mut h, &[u8::from(p.enabled), p.limits.redirects]);
    field(&mut h, &p.limits.wire_bytes.to_be_bytes());
    field(&mut h, &p.limits.decoded_bytes.to_be_bytes());
    let domains: BTreeSet<_> = p.domains.iter().collect();
    for d in domains {
        field(&mut h, d.as_bytes());
    }
    h.finalize().into()
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Effect {
    Dns,
    Get,
}
/// Opaque correlation metadata; not authorization or an IPC credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub request: Request,
    pub fetch: u64,
    pub hop: u8,
    pub effect: Effect,
    pub deadline_ms: u64,
    pub peer: Option<SocketAddr>,
    /// Exact reviewed URL; adapter must not recover it from model input.
    pub url: String,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    NeedDns,
    Resolving,
    NeedGet,
    Connecting,
    Receiving,
    Done,
    Failed,
    Unknown,
}
#[derive(Debug, Clone)]
pub struct DnsReceipt {
    pub intent: Intent,
    pub evidence: Hash,
    pub answers: Vec<IpAddr>,
    pub selected: Ipv4Addr,
    /// Host established exact authorized resolver operation and response.
    pub trusted_resolution: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResponseKind {
    PlainUtf8,
    HtmlUtf8,
    JsonUtf8,
    Redirect(String),
}
#[derive(Debug, Clone)]
pub struct ResponseStart {
    pub intent: Intent,
    pub evidence: Hash,
    pub peer: SocketAddr,
    pub status: u16,
    pub kind: ResponseKind,
    /// Adapter has verified TLS hostname/certificate, exact request target,
    /// no proxy/re-resolution/auto redirect, bounded headers, no inherited
    /// auth/cookies, no attachment and no unsolicited protocol upgrade.
    pub transport_verified: bool,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Citation {
    pub final_url: String,
    pub content_sha256: Hash,
    pub transport_evidence: Hash,
    pub start: usize,
    pub end: usize,
    pub excerpt_sha256: Hash,
}
/// Reviewed media selection, bound to the network effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Media {
    Plain,
    Html,
    Json,
}
impl Media {
    pub fn mime(self) -> &'static str {
        match self {
            Self::Plain => "text/plain",
            Self::Html => "text/html",
            Self::Json => "application/json",
        }
    }
}

/// Exact inert UTF-8 source, not trusted instructions. Never auto-log URL/body.
pub struct Document {
    final_url: String,
    media: Media,
    body: String,
    sha256: Hash,
    evidence: Hash,
}
impl Document {
    pub fn media(&self) -> Media {
        self.media
    }
    pub fn text(&self) -> &str {
        &self.body
    }
    pub fn final_url(&self) -> &str {
        &self.final_url
    }
    pub fn sha256(&self) -> Hash {
        self.sha256
    }
    /// Byte offsets must be UTF-8 boundaries. Return excerpt with exact
    /// provenance; no HTML/JS execution or claims of semantic truth.
    pub fn cite(&self, start: usize, end: usize) -> Result<(&str, Citation), Error> {
        if start >= end || end - start > 8192 {
            return Err(Error::Limit);
        }
        let excerpt = self.body.get(start..end).ok_or(Error::Content)?;
        Ok((
            excerpt,
            Citation {
                final_url: self.final_url.clone(),
                content_sha256: self.sha256,
                transport_evidence: self.evidence,
                start,
                end,
                excerpt_sha256: Sha256::digest(excerpt.as_bytes()).into(),
            },
        ))
    }
}
enum State {
    NeedDns,
    Resolving(Intent),
    NeedGet { peer: SocketAddr, request: Request },
    Connecting(Intent),
    Receiving { start: ResponseStart, body: Vec<u8> },
    Done,
    Failed,
    Unknown,
}
pub enum Progress {
    Redirect,
    Document(Document),
}
pub struct Fetch {
    scope: Scope,
    instance: u64,
    policy_revision: Hash,
    media: Media,
    policy: Hash,
    deadline: u64,
    now: u64,
    url: String,
    hop: u8,
    visited: BTreeSet<String>,
    budget: BodyBudget,
    state: State,
    evidence: BTreeSet<Hash>,
    approval_expires: Option<u64>,
    active_request: Option<Request>,
}
impl Fetch {
    pub fn new(
        policy: &RemotePolicy,
        scope: Scope,
        url: String,
        policy_revision: Hash,
        now: u64,
        ttl: u64,
    ) -> Result<Self, Error> {
        Self::new_for(policy, scope, url, policy_revision, now, ttl, Media::Plain)
    }

    /// The caller's reviewed media selection is immutable and bound to effects.
    pub fn new_for(
        policy: &RemotePolicy,
        scope: Scope,
        url: String,
        policy_revision: Hash,
        now: u64,
        ttl: u64,
        media: Media,
    ) -> Result<Self, Error> {
        policy.check_target(&scope, &url, 0)?;
        if !nonzero(policy_revision) || !(1..=MAX_TTL).contains(&ttl) {
            return Err(Error::Limit);
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        let deadline = now.checked_add(ttl).ok_or(Error::Limit)?;
        Ok(Self {
            scope,
            instance,
            policy_revision,
            media,
            policy: policy_hash(policy),
            deadline,
            now,
            visited: BTreeSet::from([url.clone()]),
            url,
            hop: 0,
            budget: policy.body_budget(),
            state: State::NeedDns,
            evidence: BTreeSet::new(),
            approval_expires: None,
            active_request: None,
        })
    }
    pub fn phase(&self) -> Phase {
        match self.state {
            State::NeedDns => Phase::NeedDns,
            State::Resolving(_) => Phase::Resolving,
            State::NeedGet { .. } => Phase::NeedGet,
            State::Connecting(_) => Phase::Connecting,
            State::Receiving { .. } => Phase::Receiving,
            State::Done => Phase::Done,
            State::Failed => Phase::Failed,
            State::Unknown => Phase::Unknown,
        }
    }
    pub fn usage(&self) -> (u64, u64) {
        self.budget.usage()
    }
    fn interrupt_state(&mut self) {
        self.state = match self.state {
            State::Resolving(_)
            | State::Connecting(_)
            | State::Receiving { .. }
            | State::Unknown => State::Unknown,
            State::Done => State::Done,
            _ => State::Failed,
        };
    }
    pub fn cancel(&mut self) {
        self.interrupt_state();
    }
    pub fn check_live(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
    ) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        if matches!(self.state, State::Done | State::Failed | State::Unknown) {
            return Err(Error::State);
        }
        if now >= self.deadline
            || self.approval_expires.is_some_and(|end| now >= end)
            || revision != self.policy_revision
            || policy_hash(policy) != self.policy
            || policy
                .check_target(&self.scope, &self.url, self.hop)
                .is_err()
        {
            self.interrupt_state();
            return Err(Error::Stale);
        }
        Ok(())
    }
    fn intent(&self, base: &Request, effect: Effect, peer: Option<SocketAddr>) -> Intent {
        let mut h = Sha256::new();
        field(&mut h, b"f11-fetch-effect-v1");
        field(&mut h, &base.fingerprint);
        field(&mut h, &self.instance.to_be_bytes());
        field(&mut h, &self.policy_revision);
        field(&mut h, &self.policy);
        field(&mut h, self.media.mime().as_bytes());
        field(
            &mut h,
            &[
                self.hop,
                match effect {
                    Effect::Dns => 1,
                    Effect::Get => 2,
                },
            ],
        );
        field(&mut h, &self.deadline.to_be_bytes());
        Intent {
            request: Request {
                scope: self.scope.clone(),
                action: Action::Network,
                fingerprint: h.finalize().into(),
            },
            fetch: self.instance,
            hop: self.hop,
            effect,
            deadline_ms: self.deadline,
            peer,
            url: self.url.clone(),
        }
    }
    pub fn preview(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
    ) -> Result<Intent, Error> {
        self.check_live(policy, revision, now)?;
        match &self.state {
            State::NeedDns => Ok(self.intent(
                &policy.dns_request(&self.scope, &self.url, self.hop)?,
                Effect::Dns,
                None,
            )),
            State::NeedGet { peer, request } => Ok(self.intent(request, Effect::Get, Some(*peer))),
            _ => Err(Error::State),
        }
    }
    /// Exactly one authorization per DNS or GET. Policy evaluation is
    /// separate from the network target review. This returns no socket.
    pub fn authorize(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        broker: &Policy,
        reviewed: &Intent,
        approval: Option<Approval>,
        now: u64,
    ) -> Result<Intent, Error> {
        let intent = self.preview(policy, revision, now)?;
        if &intent != reviewed {
            return Err(Error::Stale);
        }
        let expires = approval.as_ref().map(|a| a.expires_ms);
        let a = broker
            .authorize(&intent.request, approval, now)
            .map_err(|_| Error::Denied)?;
        if !a.matches(&intent.request, now) {
            return Err(Error::Denied);
        }
        self.approval_expires = expires;
        self.active_request = Some(intent.request.clone());
        self.state = match intent.effect {
            Effect::Dns => State::Resolving(intent.clone()),
            Effect::Get => State::Connecting(intent.clone()),
        };
        Ok(intent)
    }
    /// Called by the supervised adapter before continuing an effect.
    /// No grant renewal, no automatic retry. Real transport must serialize
    /// revocation with send/receive and stop blocked operations separately.
    pub fn revalidate(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        broker: &Policy,
        now: u64,
    ) -> Result<(), Error> {
        self.check_live(policy, revision, now)?;
        let Some(request) = &self.active_request else {
            return Err(Error::State);
        };
        let decision = broker.decide(request);
        if decision == crate::Decision::Deny
            || decision == crate::Decision::Ask && self.approval_expires.is_none()
        {
            self.interrupt_state();
            return Err(Error::Denied);
        }
        Ok(())
    }
    fn evidence(&mut self, evidence: Hash) -> Result<(), Error> {
        if !nonzero(evidence) || !self.evidence.insert(evidence) {
            self.interrupt_state();
            return Err(Error::Evidence);
        }
        Ok(())
    }
    pub fn resolved(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
        r: DnsReceipt,
    ) -> Result<(), Error> {
        self.check_live(policy, revision, now)?;
        if !matches!(&self.state,State::Resolving(i) if i==&r.intent) {
            return Err(Error::Stale);
        }
        if !r.trusted_resolution {
            self.interrupt_state();
            return Err(Error::Evidence);
        }
        self.evidence(r.evidence)?;
        let result = policy.plan_hop(&self.scope, &self.url, self.hop, &r.answers, r.selected);
        match result {
            Ok(p) => {
                self.state = State::NeedGet {
                    peer: p.peer(),
                    request: p.request().clone(),
                };
                self.approval_expires = None;
                self.active_request = None;
                Ok(())
            }
            Err(e) => {
                self.state = State::Failed;
                Err(e.into())
            }
        }
    }
    pub fn response(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
        start: ResponseStart,
    ) -> Result<(), Error> {
        self.check_live(policy, revision, now)?;
        if !matches!(&self.state,State::Connecting(i) if i==&start.intent) {
            return Err(Error::Stale);
        }
        if !start.transport_verified || start.intent.peer != Some(start.peer) {
            self.interrupt_state();
            return Err(Error::Transport);
        }
        self.evidence(start.evidence)?;
        match &start.kind {
            ResponseKind::PlainUtf8 if start.status == 200 && self.media == Media::Plain => {}
            ResponseKind::HtmlUtf8 if start.status == 200 && self.media == Media::Html => {}
            ResponseKind::JsonUtf8 if start.status == 200 && self.media == Media::Json => {}
            ResponseKind::Redirect(url) if matches!(start.status, 301 | 302 | 303 | 307 | 308) => {
                let next = self.hop.checked_add(1).ok_or(Error::Limit)?;
                if self.visited.contains(url)
                    || policy.check_target(&self.scope, url, next).is_err()
                {
                    self.interrupt_state();
                    return Err(Error::Denied);
                }
            }
            _ => {
                self.interrupt_state();
                return Err(Error::Content);
            }
        }
        self.state = State::Receiving {
            start,
            body: Vec::new(),
        };
        Ok(())
    }
    /// Adapter charges decoded bytes as they arrive, before storing them.
    /// Wire count is host-attested; this cannot prevent buffering upstream.
    pub fn chunk(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
        intent: &Intent,
        wire: u64,
        decoded: &[u8],
    ) -> Result<(), Error> {
        self.check_live(policy, revision, now)?;
        let State::Receiving { start, body } = &mut self.state else {
            return Err(Error::State);
        };
        if &start.intent != intent {
            return Err(Error::Stale);
        }
        if let Err(e) = self.budget.charge(wire, decoded.len() as u64) {
            self.interrupt_state();
            return Err(e.into());
        }
        if matches!(
            start.kind,
            ResponseKind::PlainUtf8 | ResponseKind::HtmlUtf8 | ResponseKind::JsonUtf8
        ) {
            if body
                .len()
                .checked_add(decoded.len())
                .is_none_or(|n| n > MAX_TEXT)
            {
                self.interrupt_state();
                return Err(Error::Limit);
            }
            body.extend_from_slice(decoded);
        }
        Ok(())
    }
    /// A positive EOF receipt must establish complete response, framing and
    /// resource closure. Redirect bodies were charged and never exposed.
    pub fn finish(
        &mut self,
        policy: &RemotePolicy,
        revision: Hash,
        now: u64,
        intent: &Intent,
        evidence: Hash,
        complete_and_closed: bool,
    ) -> Result<Progress, Error> {
        self.check_live(policy, revision, now)?;
        if !matches!(&self.state,State::Receiving{start,..} if &start.intent==intent) {
            return Err(Error::Stale);
        }
        if !complete_and_closed {
            self.interrupt_state();
            return Err(Error::Transport);
        }
        self.evidence(evidence)?;
        self.approval_expires = None;
        self.active_request = None;
        let State::Receiving { start, body } = std::mem::replace(&mut self.state, State::Failed)
        else {
            return Err(Error::State);
        };
        match start.kind {
            ResponseKind::Redirect(url) => {
                let next = self.hop.checked_add(1).ok_or(Error::Limit)?;
                policy.check_target(&self.scope, &url, next)?;
                if !self.visited.insert(url.clone()) {
                    return Err(Error::Denied);
                }
                self.hop = next;
                self.url = url;
                self.state = State::NeedDns;
                Ok(Progress::Redirect)
            }
            ResponseKind::PlainUtf8 | ResponseKind::HtmlUtf8 | ResponseKind::JsonUtf8 => {
                let body = String::from_utf8(body).map_err(|_| Error::Content)?;
                if body
                    .chars()
                    .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
                {
                    return Err(Error::Content);
                }
                let sha256 = Sha256::digest(body.as_bytes()).into();
                self.state = State::Done;
                Ok(Progress::Document(Document {
                    final_url: self.url.clone(),
                    media: self.media,
                    body,
                    sha256,
                    evidence,
                }))
            }
        }
    }
}
