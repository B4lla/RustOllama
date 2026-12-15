//! Pre-ready, read-only bootstrap of a single supervised Codex process.
//! The pinned schema decoder and authenticated account/configuration review
//! are provided by the host. A model catalog is NOT an entitlement proof.
//! No login, token refresh request, tool invocation, thread or inference.
use super::{Error, Process, READ_BYTES};
use crate::{codex, framing, AccountSnapshot, Billing, Negotiated};
use crate::lifecycle::{Digest, Lease, Observation, Pool, State, Surface, Uncertain};
use crate::ThreadBinding;
use ai_domain::{EvidenceId, Support};
use serde_json::{Map, Value};
use std::io::Write;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step { Initialize, Account, Models }
impl Step {
    fn operation(self) -> codex::Operation {
        match self {
            Self::Initialize => codex::Operation::Initialize,
            Self::Account => codex::Operation::Account,
            Self::Models => codex::Operation::Models,
        }
    }
}

/// A reviewed profile must use the official subscription surface, without
/// custom providers, credential exporters, automatic gateway login or other
/// billable inference routes. Host verifies the effective config and schema.
/// These booleans are not self-attesting claims from the child.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub release: Digest,
    pub schema: Digest,
    pub profile_root: Digest,
    pub policy_revision: Digest,
    pub evidence: EvidenceId,
    pub expires_ms: u64,
    pub official_subscription_route_verified: bool,
    pub no_automatic_login_verified: bool,
    pub config_verified: bool,
}

/// Redacted output of a trusted pinned decoder. Native identity is an opaque
/// host mapping, not an email hash or an assertion of authentication by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    Initialized,
    Account {
        native_identity: Digest,
        billing: Billing,
        authenticated: bool,
        official_route_verified: bool,
        evidence: EvidenceId,
    },
    Models {
        negotiated: Negotiated,
        selected_model_listed: bool,
        entitlement_verified: bool,
        evidence: EvidenceId,
    },
}

struct Gate {
    review: Review,
    account_evidence: Option<EvidenceId>,
    model_evidence: Option<EvidenceId>,
}
impl Gate {
    fn new(review: Review, release: Digest, profile: Digest, policy: Digest,
        now: u64, deadline: u64) -> Result<Self, Error> {
        if review.release != release || review.profile_root != profile || review.policy_revision != policy
            || review.schema == [0; 32] || now >= review.expires_ms || review.expires_ms > deadline
            || !review.official_subscription_route_verified || !review.no_automatic_login_verified
            || !review.config_verified {
            return Err(Error::Review);
        }
        Ok(Self { review, account_evidence: None, model_evidence: None })
    }

    fn accept(&mut self, step: Step, decoded: Decoded, identity: Digest,
        expected: &Negotiated) -> Result<codex::Reply, Error> {
        match (step, decoded) {
            (Step::Initialize, Decoded::Initialized) if self.account_evidence.is_none() => Ok(codex::Reply::Initialized),
            (Step::Account, Decoded::Account { native_identity, billing: Billing::Subscription,
                authenticated: true, official_route_verified: true, evidence })
                if self.account_evidence.is_none() && native_identity == identity && identity != [0; 32]
                    && evidence != self.review.evidence => {
                self.account_evidence = Some(evidence);
                Ok(codex::Reply::Read)
            },
            (Step::Models, Decoded::Models { negotiated, selected_model_listed: true,
                entitlement_verified: true, evidence })
                if self.account_evidence.is_some() && self.model_evidence.is_none()
                    && &negotiated == expected && negotiated.capabilities.agent == Support::Supported
                    && evidence != self.review.evidence && self.account_evidence.as_ref() != Some(&evidence) => {
                self.model_evidence = Some(evidence);
                Ok(codex::Reply::Read)
            },
            _ => Err(Error::Review),
        }
    }
    fn complete(&self, observation: &Observation) -> bool {
        self.account_evidence.is_some() && self.model_evidence.is_some()
            && observation.evidence != self.review.evidence
            && self.account_evidence.as_ref() != Some(&observation.evidence)
            && self.model_evidence.as_ref() != Some(&observation.evidence)
    }
    /// The launch observation is a reviewed seed, not proof the child
    /// bootstrapped. Compose its evidence with the actual accepted account
    /// and model responses only after all RPCs and the physical liveness
    /// check have succeeded. Neither the seed nor a replayed account/model
    /// proof can stand alone as the final Ready observation.
    fn ready_observation(&self,mut seed:Observation,start:&crate::lifecycle::Start,
        connection:&codex::ConnectionId,identity:Digest,now:u64)->Result<Observation,Error>{
        if !self.complete(&seed)||seed.worker!=start.worker||seed.release!=start.release
            ||seed.profile_root!=start.profile_root||seed.native_identity!=identity||identity==[0;32]
            ||seed.policy_revision!=self.review.policy_revision||seed.sequence==0
            ||now>=self.review.expires_ms||now>=start.deadline_ms{return Err(Error::Review);}
        let account=self.account_evidence.as_ref().ok_or(Error::Review)?;
        let model=self.model_evidence.as_ref().ok_or(Error::Review)?;
        use sha2::{Digest as _,Sha256};
        let mut h=Sha256::new();
        h.update(b"rust-ai/codex-bootstrap-ready/v1");
        for field in [start.worker.epoch.as_slice(),start.worker.id.to_le_bytes().as_slice(),
            start.run.as_str().as_bytes(),connection.as_str().as_bytes(),start.release.as_slice(),
            start.profile_root.as_slice(),identity.as_slice(),seed.policy_revision.as_slice(),
            self.review.schema.as_slice(),self.review.evidence.as_str().as_bytes(),
            seed.evidence.as_str().as_bytes(),seed.sequence.to_le_bytes().as_slice(),
            account.as_str().as_bytes(),model.as_str().as_bytes(),now.to_le_bytes().as_slice(),
            start.deadline_ms.to_le_bytes().as_slice()]{
            h.update((field.len() as u64).to_le_bytes());h.update(field);
        }
        let proof=EvidenceId::parse(&format!("ready-{:x}",h.finalize())).map_err(|_|Error::Review)?;
        if proof==seed.evidence||proof==self.review.evidence||&proof==account||&proof==model{return Err(Error::Review);}
        seed.evidence=proof;Ok(seed)
    }
}

/// Bounded buffer for startup requests. The caller cannot inject method or id.
struct Buffer(Vec<u8>);
impl Write for Buffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self.0.len().checked_add(bytes.len()).is_none_or(|n| n > framing::MAX_FRAME_BYTES) {
            return Err(std::io::Error::other("bootstrap frame limit"));
        }
        self.0.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}
fn encode(method: &str, id: Option<u64>, params: Option<Map<String, Value>>) -> Result<Vec<u8>, Error> {
    let mut object = Map::new();
    object.insert("method".to_owned(), Value::String(method.to_owned()));
    if let Some(id) = id { object.insert("id".to_owned(), Value::from(id)); }
    if let Some(params) = params { object.insert("params".to_owned(), Value::Object(params)); }
    let mut buf = Buffer(Vec::new());
    serde_json::to_writer(&mut buf, &object).map_err(|_| Error::Limit)?;
    buf.write_all(b"\n").map_err(|_| Error::Limit)?;
    Ok(buf.0)
}

impl Process {
    fn bootstrap_live(&mut self, pool: &mut Pool, now: u64, gate: &Gate,
        account: &AccountSnapshot, negotiated: &Negotiated,
        authorize: &mut impl FnMut(u64) -> Result<(), Error>) -> Result<(), Error> {
        pool.advance(now)?;
        authorize(now)?;
        let w = pool.worker(self.start.worker)?;
        if self.closed || !w.launch_claimed || self.start.surface != Surface::CodexAppServer
            || !matches!(&w.state, State::Starting(s) if s == &self.start)
            || now >= gate.review.expires_ms || account.billing != Billing::Subscription {
            return Err(Error::State);
        }
        w.review.check(&w.thread, account, negotiated, now, true)?;
        self.broker_check(now, &self.start.run, &w.thread, w.review.policy_revision)?;
        if !matches!(self.child.try_wait(), Ok(None)) { return Err(Error::Disconnected); }
        self.check_group()?;
        Ok(())
    }
    fn bootstrap_failed(&mut self, pool: &mut Pool) {
        self.closed = true;
        if let Ok(w) = pool.worker_mut(self.start.worker) {
            if matches!(&w.state, State::Starting(s) if s == &self.start) && w.launch_claimed {
                Pool::quarantine(w, Uncertain::Ambiguous);
            }
        }
        // Physical exit/reconciliation remains the caller's responsibility.
        self.signal_failure();
    }
    async fn bootstrap_write(&mut self, pool: &mut Pool, gate: &Gate, account: &AccountSnapshot,
        negotiated: &Negotiated, bytes: &[u8], timeout_ms: u64, clock: &mut impl FnMut() -> u64,
        authorize: &mut impl FnMut(u64) -> Result<(), Error>,
    ) -> Result<(), Error> {
        let now = clock();
        self.bootstrap_live(pool, now, gate, account, negotiated, authorize)?;
        let duration = Self::budget(self.broker_deadline(gate.review.expires_ms.min(self.start.deadline_ms)), now, timeout_ms)?;
        let input = self.input.as_mut().ok_or(Error::State)?;
        let io = tokio::time::timeout(duration, async {
            input.write_all(bytes).await?;
            input.flush().await
        });
        let result = match &mut self.broker_permit {
            Some(permit) => permit.observe(io).await.map_err(|_| Error::Review)?,
            None => io.await,
        };
        result.map_err(|_| Error::Timeout)?.map_err(|_| Error::Io)?;
        self.bootstrap_live(pool, clock(), gate, account, negotiated, authorize)
    }

    async fn bootstrap_reply(&mut self, pool: &mut Pool, gate: &Gate,
        account: &AccountSnapshot, negotiated: &Negotiated, ticket: &codex::Ticket,
        step: Step, timeout_ms: u64, clock: &mut impl FnMut() -> u64,
        decode: &mut impl FnMut(Step, &str, Digest) -> Result<Decoded, Error>,
        authorize: &mut impl FnMut(u64) -> Result<(), Error>,
    ) -> Result<Decoded, Error> {
        let mut frames = framing::Decoder::new(framing::MAX_FRAME_BYTES).map_err(|_| Error::Limit)?;
        // One absolute per-RPC bound across all fragmented reads, not per chunk.
        let now = clock();
        let budget = Self::budget(self.broker_deadline(gate.review.expires_ms.min(self.start.deadline_ms)), now, timeout_ms)?;
        let wall = tokio::time::Instant::now() + budget;
        loop {
            self.bootstrap_live(pool, clock(), gate, account, negotiated, authorize)?;
            let mut chunk = [0; READ_BYTES];
            let out = self.output.as_mut().ok_or(Error::State)?;
            let io = tokio::time::timeout_at(wall, out.read(&mut chunk));
            let result = match &mut self.broker_permit {
                Some(permit) => permit.observe(io).await.map_err(|_| Error::Review)?,
                None => io.await,
            };
            let n = result.map_err(|_| Error::Timeout)?.map_err(|_| Error::Io)?;
            if n == 0 { return Err(Error::Disconnected); }
            self.bootstrap_live(pool, clock(), gate, account, negotiated, authorize)?;
            let mut decoded = None;
            let mut cause = None;
            let result = frames.push(&chunk[..n], |line| {
                let value = (|| {
                    if decoded.is_some() || codex::classify_line(line.as_bytes()).ok()
                        != Some(codex::Incoming::Success(ticket.id())) {
                        return Err(Error::Review);
                    }
                    decode(step, line, gate.review.schema)
                })();
                match value {
                    Ok(value) => { decoded = Some(value); Ok(()) },
                    Err(error) => { cause = Some(error); Err(framing::Error::Consumer) },
                }
            });
            if result.is_err() { return Err(cause.unwrap_or(Error::Review)); }
            if let Some(decoded) = decoded {
                // Do not discard trailing bytes or silently skip notifications.
                if frames.pending_bytes() != 0 { return Err(Error::Review); }
                return Ok(decoded);
            }
        }
    }

    /// Typed pinned startup: no arbitrary request params and no fallback to
    /// a host-defined decoder. Host verifies the binary/profile and entitlement.
    pub async fn bootstrap_pinned(
        &mut self, pool: &mut Pool, review: Review, connection: codex::ConnectionId,
        resume: Option<codex::NativeThreadRef>, account: &AccountSnapshot, negotiated: &Negotiated,
        decoder: &mut codex::wire_v2::startup::Decoder,
        host: &mut impl codex::wire_v2::startup::Host,
        observation: Observation, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<(Lease, codex::Session), Error> {
        self.bootstrap_pinned_checked(pool, review, connection, resume, account, negotiated,
            decoder, host, observation, timeout_ms, clock, |_| Ok(())).await
    }

    pub(super) async fn bootstrap_pinned_checked(
        &mut self, pool: &mut Pool, review: Review, connection: codex::ConnectionId,
        resume: Option<codex::NativeThreadRef>, account: &AccountSnapshot, negotiated: &Negotiated,
        decoder: &mut codex::wire_v2::startup::Decoder,
        host: &mut impl codex::wire_v2::startup::Host,
        observation: Observation, timeout_ms: u64, clock: impl FnMut() -> u64,
        authorize: impl FnMut(u64) -> Result<(), Error>,
    ) -> Result<(Lease, codex::Session), Error> {
        if decoder.release() != self.start.release || decoder.schema() != review.schema {
            return Err(Error::Review);
        }
        let params = codex::wire_v2::requests::initialize(env!("CARGO_PKG_VERSION"))
            .map_err(|_| Error::Review)?;
        let models = codex::wire_v2::requests::model_list().map_err(|_| Error::Review)?;
        self.bootstrap_checked(pool, review, connection, resume, account, negotiated, params,
            Some(models), observation, timeout_ms, clock, |step, line, schema| {
                decoder.decode(step, line, schema, negotiated, host)
            }, authorize).await
    }

    /// Low-level reviewed bootstrap (laboratory API). All bootstrap requests stay on the
    /// same physical connection and Session, preserving RPC ID monotonicity.
    /// Caller supplies reviewed initialize/model params for the pinned schema.
    /// No account login, fallback, token read or automatic refresh requested.
    /// If this future is cancelled, the one-shot latch remains set; the host
    /// must stop/reconcile the process instead of calling bootstrap again.
    pub async fn bootstrap(
        &mut self, pool: &mut Pool, review: Review, connection: codex::ConnectionId,
        resume: Option<codex::NativeThreadRef>, account: &AccountSnapshot, negotiated: &Negotiated,
        initialize_params: Map<String, Value>, model_params: Option<Map<String, Value>>,
        observation: Observation, timeout_ms: u64, clock: impl FnMut() -> u64,
        decode: impl FnMut(Step, &str, Digest) -> Result<Decoded, Error>,
    ) -> Result<(Lease, codex::Session), Error> {
        self.bootstrap_checked(pool, review, connection, resume, account, negotiated, initialize_params,
            model_params, observation, timeout_ms, clock, decode, |_| Ok(())).await
    }
    async fn bootstrap_checked(
        &mut self, pool: &mut Pool, review: Review, connection: codex::ConnectionId,
        resume: Option<codex::NativeThreadRef>, account: &AccountSnapshot, negotiated: &Negotiated,
        initialize_params: Map<String, Value>, model_params: Option<Map<String, Value>>,
        observation: Observation, timeout_ms: u64, mut clock: impl FnMut() -> u64,
        mut decode: impl FnMut(Step, &str, Digest) -> Result<Decoded, Error>,
        mut authorize: impl FnMut(u64) -> Result<(), Error>,
    ) -> Result<(Lease, codex::Session), Error> {
        if self.bootstrap_attempted || self.interrupted_io || self.connection.is_some() || self.closed {
            return Err(Error::State);
        }
        self.bootstrap_attempted = true;
        self.interrupted_io = true;
        let result = async {
            let now = clock();
            pool.advance(now)?;
            let w = pool.worker(self.start.worker)?;
            let thread: ThreadBinding = w.thread.clone();
            let identity = w.review.native_identity;
            let mut gate = Gate::new(review, self.start.release, self.start.profile_root,
                w.review.policy_revision, now, self.start.deadline_ms)?;
            if gate.review.evidence == w.review.evidence { return Err(Error::Review); }
            self.bootstrap_live(pool, now, &gate, account, negotiated, &mut authorize)?;
            let duration = Self::budget(self.broker_deadline(gate.review.expires_ms.min(self.start.deadline_ms)), now, timeout_ms)?;
            let release = self.tree.release_gate(&mut self.child, self.input.as_mut().ok_or(Error::State)?,
                self.output.as_mut().ok_or(Error::State)?, tokio::time::Instant::now() + duration);
            match &mut self.broker_permit {
                Some(permit) => permit.observe(release).await.map_err(|_| Error::Review)??,
                None => release.await?,
            }
            self.bootstrap_live(pool, clock(), &gate, account, negotiated, &mut authorize)?;
            let mut session = codex::Session::new(connection.clone(), thread, resume).map_err(|_| Error::Review)?;
            let account_params = codex::wire_v2::requests::account_read().map_err(|_| Error::Review)?;
            for (step, params) in [
                (Step::Initialize, Some(initialize_params)),
                (Step::Account, Some(account_params)),
                (Step::Models, model_params),
            ] {
                let operation = step.operation();
                let ticket = session.begin(operation, account, negotiated, clock()).map_err(|_| Error::Review)?;
                let bytes = encode(operation.method(), Some(ticket.id()), params)?;
                self.bootstrap_write(pool, &gate, account, negotiated, &bytes, timeout_ms, &mut clock, &mut authorize).await?;
                let decoded = self.bootstrap_reply(pool, &gate, account, negotiated, &ticket, step,
                    timeout_ms, &mut clock, &mut decode, &mut authorize).await?;
                let reply = gate.accept(step, decoded, identity, negotiated)?;
                session.reply_from_envelope(&connection, codex::Incoming::Success(ticket.id()), reply)
                    .map_err(|_| Error::Review)?;
                if step == Step::Initialize {
                    let bytes = encode("initialized", None, None)?;
                    self.bootstrap_write(pool, &gate, account, negotiated, &bytes, timeout_ms, &mut clock, &mut authorize).await?;
                    session.initialized_sent(&connection).map_err(|_| Error::Review)?;
                }
            }
            if !gate.complete(&observation) || session.phase() != codex::Phase::Ready {
                return Err(Error::Review);
            }
            let now = clock();
            self.bootstrap_live(pool, now, &gate, account, negotiated, &mut authorize)?;
            let observation=if self.broker_permit.is_some(){
                gate.ready_observation(observation,&self.start,&connection,identity,now)?
            }else{observation};
            self.interrupted_io = false;
            let lease = self.ready(pool, now, observation, account, negotiated)?;
            self.connection = Some(connection);
            Ok((lease, session))
        }.await;
        if result.is_err() { self.bootstrap_failed(pool); }
        result
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::{AccountKey, AccountId, Capabilities, ModelId, NegotiationId, ProviderId};
    use ai_domain::{OwnerId, Version};

    fn ev(name: &str) -> EvidenceId { EvidenceId::parse(name).unwrap() }
    fn review() -> Review {
        Review { release: [1;32], schema: [2;32], profile_root: [3;32], policy_revision: [4;32],
            evidence: ev("review"), expires_ms: 20, official_subscription_route_verified: true,
            no_automatic_login_verified: true, config_verified: true }
    }
    fn gate() -> Gate { Gate::new(review(), [1;32], [3;32], [4;32], 1, 21).unwrap() }
    fn negotiated() -> Negotiated {
        Negotiated { account: AccountKey { owner: OwnerId::parse("owner").unwrap(),
            provider: ProviderId::parse("codex").unwrap(), account: AccountId::parse("account").unwrap() },
            model: ModelId::parse("model").unwrap(), revision: NegotiationId::parse("revision").unwrap(),
            contract: Version::V1, valid_until_ms: 100,
            capabilities: Capabilities { agent: Support::Supported, ..Capabilities::default() }, efforts: vec![] }
    }
    fn account(billing: Billing, identity: Digest) -> Decoded {
        Decoded::Account { native_identity: identity, billing, authenticated: true,
            official_route_verified: true, evidence: ev("account") }
    }
    fn models(n: Negotiated, entitlement_verified: bool) -> Decoded {
        Decoded::Models { negotiated: n, selected_model_listed: true, entitlement_verified, evidence: ev("models") }
    }
    #[test]
    fn exact_release_profile_config_and_expiry_required() {
        let mut r = review(); r.no_automatic_login_verified = false;
        assert!(Gate::new(r, [1;32], [3;32], [4;32], 1, 21).is_err());
        assert!(Gate::new(review(), [9;32], [3;32], [4;32], 1, 21).is_err());
        assert!(Gate::new(review(), [1;32], [3;32], [4;32], 20, 21).is_err());
        assert!(Gate::new(review(), [1;32], [3;32], [4;32], 1, 19).is_err());
    }
    #[test]
    fn wrong_account_or_api_billing_never_passes() {
        let mut g = gate(); let n = negotiated();
        assert_eq!(g.accept(Step::Account, account(Billing::Api, [5;32]), [5;32], &n), Err(Error::Review));
        assert_eq!(g.accept(Step::Account, account(Billing::Subscription, [6;32]), [5;32], &n), Err(Error::Review));
        assert!(g.account_evidence.is_none());
        assert!(g.accept(Step::Account, account(Billing::Subscription, [5;32]), [5;32], &n).is_ok());
    }
    #[test]
    fn catalog_is_not_entitlement_and_exact_negotiation_is_required() {
        let mut g = gate(); let n = negotiated();
        assert_eq!(g.accept(Step::Models, models(n.clone(), true), [5;32], &n), Err(Error::Review));
        g.accept(Step::Account, account(Billing::Subscription, [5;32]), [5;32], &n).unwrap();
        assert_eq!(g.accept(Step::Models, models(n.clone(), false), [5;32], &n), Err(Error::Review));
        let mut changed = n.clone(); changed.capabilities.resume = Support::Supported;
        assert_eq!(g.accept(Step::Models, models(changed, true), [5;32], &n), Err(Error::Review));
        assert!(g.accept(Step::Models, models(n.clone(), true), [5;32], &n).is_ok());
        assert_eq!(g.accept(Step::Models, models(n.clone(), true), [5;32], &n), Err(Error::Review));
    }
    #[test]
    fn ready_observation_binds_accepted_account_and_model_to_connection(){
        let mut g=gate();
        let n=negotiated();
        let start=crate::lifecycle::Start{worker:crate::lifecycle::WorkerId{epoch:[7;32],id:1},
            run:ai_domain::RunId::parse("run").unwrap(),deadline_ms:21,surface:Surface::CodexAppServer,
            release:[1;32],profile_root:[3;32]};
        let seed=Observation{worker:start.worker,release:start.release,profile_root:start.profile_root,
            native_identity:[5;32],policy_revision:[4;32],sequence:1,evidence:ev("seed")};
        let connection=codex::ConnectionId::parse("connection").unwrap();
        assert!(g.ready_observation(seed.clone(),&start,&connection,[5;32],2).is_err());
        g.accept(Step::Account,account(Billing::Subscription,[5;32]),[5;32],&n).unwrap();
        assert!(g.ready_observation(seed.clone(),&start,&connection,[5;32],2).is_err());
        g.accept(Step::Models,models(n,true),[5;32],&negotiated()).unwrap();
        let ready=g.ready_observation(seed.clone(),&start,&connection,[5;32],3).unwrap();
        assert_ne!(ready.evidence,seed.evidence);
        assert_eq!(ready.native_identity,[5;32]);
        assert_ne!(ready.evidence,g.ready_observation(seed.clone(),&start,&codex::ConnectionId::parse("other").unwrap(),[5;32],3).unwrap().evidence);
        assert!(g.ready_observation(seed.clone(),&start,&connection,[6;32],3).is_err());
        assert!(g.ready_observation(seed,&start,&connection,[5;32],20).is_err());
    }
    #[test]
    fn startup_requests_keep_ids_and_methods_host_owned() {
        let mut p = Map::new(); p.insert("refreshToken".into(), Value::Bool(false));
        let line = encode("account/read", Some(2), Some(p)).unwrap();
        let v: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(v["id"].as_u64(), Some(2));
        assert_eq!(v["method"].as_str(), Some("account/read"));
        assert_eq!(v["params"]["refreshToken"].as_bool(), Some(false));
        let line = encode("initialized", None, None).unwrap();
        let v: Value = serde_json::from_slice(&line).unwrap();
        assert!(v.get("id").is_none());
    }
    #[test]
    fn oversized_startup_frame_is_rejected_before_io() {
        let mut p = Map::new();
        p.insert("oversized".into(), Value::String("x".repeat(framing::MAX_FRAME_BYTES)));
        assert_eq!(encode("initialize", Some(1), Some(p)), Err(Error::Limit));
    }
}
