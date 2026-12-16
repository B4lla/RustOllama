//! F10b/F17b exact invocation admission. No network, OAuth, secret, server,
//! sandbox or actual invocation. Trusted host must serialize checks + effect,
//! authenticate observations and durably persist intent before dispatch.
pub mod dispatcher;
use super::{Binding, ConnectorManager, Exposure};
use crate::{
    Action, Approval, Decision, Policy, Request, Scope, schema,
    toolset::{Handle, PromptSnapshot, ToolKey, ToolRegistry},
};
use ai_domain::{EvidenceId, RunId};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeSet,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_GATE: AtomicU64 = AtomicU64::new(1);

const MAX_CALLS: u64 = 128;
const MAX_TTL: u64 = 60_000;
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Scope,
    State,
    Stale,
    Clock,
    Limit,
    Schema,
    Denied,
    Evidence,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Idle,
    AwaitingApproval,
    Dispatched,
    Unknown,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Completed,
    FailedClean,
    CancelledClean,
    Ambiguous,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub id: u64,
    pub turn: u64,
    pub request: Request,
    pub deadline_ms: u64,
    pub schema_sha256: [u8; 32],
    pub arguments_sha256: [u8; 32],
}
/// Borrowed exact review inputs. Render only in an authorized UI; never
/// log arguments or treat schema validity as a semantic safety check.
pub struct ReviewDetails<'a> {
    pub binding: &'a Binding,
    pub descriptor: &'a crate::toolset::ToolDescriptor,
    pub canonical_arguments: &'a str,
}
struct Pending {
    review: Review,
    exposure: Exposure,
    handle: Handle,
    arguments: schema::Arguments,
}
/// Linear ticket, only valid in the original in-memory gate. Not a grant
/// to remote workers or proof the downstream effect occurred.
pub struct Dispatch {
    review: Review,
    arguments: schema::Arguments,
}
impl Dispatch {
    pub fn review(&self) -> &Review {
        &self.review
    }
    /// Pass to the authorized adapter only, never to logs or evidence.
    pub fn canonical_arguments(&self) -> &str {
        self.arguments.canonical()
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub call: u64,
    pub fingerprint: [u8; 32],
    pub outcome: Outcome,
    pub evidence: EvidenceId,
    pub output_sha256: [u8; 32],
    pub output_bytes: usize,
}
struct Active {
    review: Review,
    exposure: Exposure,
    handle: Handle,
    approval_expires_ms: u64,
}
enum State {
    Idle,
    Pending(Box<Pending>),
    Active(Box<Active>),
    Unknown(Review),
}
pub struct Gate {
    scope: Scope,
    epoch: [u8; 32],
    /// Process-local gate incarnation plus run. No durable uniqueness.
    instance: u64,
    run: RunId,
    now: u64,
    next: u64,
    last_turn: u64,
    snapshot: Option<PromptSnapshot>,
    state: State,
    records: Vec<Output>,
    evidence: BTreeSet<String>,
}
fn field(h: &mut Sha256, bytes: &[u8]) {
    h.update((bytes.len() as u64).to_be_bytes());
    h.update(bytes);
}
fn action(a: Action) -> &'static str {
    match a {
        Action::Read => "read",
        Action::Write => "write",
        Action::Execute => "execute",
        Action::Network => "network",
        Action::Credential => "credential",
        Action::Delete => "delete",
        Action::GitMutation => "git",
        Action::Install => "install",
    }
}
impl Gate {
    pub fn new(manager: &ConnectorManager, run: RunId) -> Result<Self, Error> {
        let instance = NEXT_GATE
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_add(1))
            .map_err(|_| Error::Limit)?;
        Ok(Self {
            scope: manager.scope.clone(),
            epoch: manager.epoch,
            instance,
            run,
            now: manager.observed_ms,
            next: 0,
            last_turn: 0,
            snapshot: None,
            state: State::Idle,
            records: Vec::new(),
            evidence: BTreeSet::new(),
        })
    }
    /// Bind one immutable registry snapshot to a strictly increasing model turn.
    /// A failed replacement leaves no callable snapshot; no stale-turn fallback.
    pub fn begin_turn(
        &mut self,
        registry: &mut ToolRegistry,
        snapshot: PromptSnapshot,
        now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        if self.phase() != Phase::Idle {
            return Err(Error::State);
        }
        if snapshot.turn() <= self.last_turn {
            return Err(Error::Stale);
        }
        self.last_turn = snapshot.turn();
        self.snapshot = None;
        registry
            .check_snapshot(&snapshot, now)
            .map_err(|_| Error::Stale)?;
        if registry.scope() != &self.scope {
            return Err(Error::Scope);
        }
        self.snapshot = Some(snapshot);
        Ok(())
    }
    pub fn current_turn(&self) -> u64 {
        self.last_turn
    }
    pub fn review_details(&self, review: &Review) -> Result<ReviewDetails<'_>, Error> {
        let State::Pending(p) = &self.state else {
            return Err(Error::State);
        };
        if &p.review != review {
            return Err(Error::Stale);
        }
        Ok(ReviewDetails {
            binding: &p.exposure.binding,
            descriptor: &p.exposure.descriptor,
            canonical_arguments: p.arguments.canonical(),
        })
    }
    pub fn phase(&self) -> Phase {
        match self.state {
            State::Idle => Phase::Idle,
            State::Pending(_) => Phase::AwaitingApproval,
            State::Active(_) => Phase::Dispatched,
            State::Unknown(_) => Phase::Unknown,
        }
    }
    pub fn records(&self) -> &[Output] {
        &self.records
    }
    pub fn uncertain(&self) -> Option<&Review> {
        if let State::Unknown(r) = &self.state {
            Some(r)
        } else {
            None
        }
    }
    pub fn advance(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        match &self.state {
            State::Pending(p) if now >= p.review.deadline_ms => self.state = State::Idle,
            State::Active(a) if now >= a.review.deadline_ms || now >= a.approval_expires_ms => {
                self.state = State::Unknown(a.review.clone())
            }
            _ => {}
        }
        Ok(())
    }
    fn check(
        &self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        exposure: &Exposure,
        handle: &Handle,
        live: &Binding,
        now: u64,
    ) -> Result<(), Error> {
        if manager.scope != self.scope || manager.epoch != self.epoch {
            return Err(Error::Scope);
        }
        manager
            .preflight(exposure, live, now)
            .map_err(|_| Error::Stale)?;
        registry
            .exact_descriptor(handle, &self.scope, &exposure.descriptor, now)
            .map_err(|_| Error::Stale)?;
        Ok(())
    }
    /// Resolve only a tool that was actually included in the bound turn.
    /// Neither an independently discovered handle nor caller-supplied schema
    /// can widen that turn's authority.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        live: &Binding,
        key: &ToolKey,
        raw_args: &str,
        now: u64,
        ttl_ms: u64,
    ) -> Result<Review, Error> {
        self.advance(now)?;
        if self.phase() != Phase::Idle {
            return Err(Error::State);
        }
        if self.next >= MAX_CALLS || !(1..=MAX_TTL).contains(&ttl_ms) {
            return Err(Error::Limit);
        }
        let snapshot = self.snapshot.as_ref().ok_or(Error::State)?;
        registry
            .check_snapshot(snapshot, now)
            .map_err(|_| Error::Stale)?;
        let turn = snapshot.turn();
        let tool = snapshot
            .tools()
            .iter()
            .find(|t| &t.descriptor.key == key)
            .ok_or(Error::Denied)?
            .clone();
        let exposure = manager.exposure(live, key, now).map_err(|_| Error::Stale)?;
        let handle = tool.handle;
        self.check(manager, registry, &exposure, &handle, live, now)?;
        let schema = schema::Schema::parse(&tool.schema).map_err(|_| Error::Schema)?;
        let arguments = schema.arguments(raw_args).map_err(|_| Error::Schema)?;
        let deadline_ms = now
            .checked_add(ttl_ms)
            .ok_or(Error::Limit)?
            .min(
                manager
                    .account(live, now)
                    .map_err(|_| Error::Stale)?
                    .expires_ms,
            )
            .min(registry.expires_ms());
        let id = self.next.checked_add(1).ok_or(Error::Limit)?;
        let mut h = Sha256::new();
        field(&mut h, b"rustollama-connector-call-v2");
        field(&mut h, &self.epoch);
        field(&mut h, &self.instance.to_be_bytes());
        field(&mut h, &registry.instance().to_be_bytes());
        field(&mut h, self.scope.owner.as_str().as_bytes());
        field(&mut h, self.scope.workspace.as_str().as_bytes());
        field(
            &mut h,
            self.scope
                .project
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(
            &mut h,
            self.scope
                .conversation
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(&mut h, self.run.as_str().as_bytes());
        field(&mut h, &turn.to_be_bytes());
        field(&mut h, &id.to_be_bytes());
        field(&mut h, &exposure.revision.to_be_bytes());
        field(&mut h, &registry.revision().to_be_bytes());
        for v in [
            &exposure.descriptor.key.connector,
            &exposure.descriptor.key.account,
            &exposure.descriptor.key.name,
            &exposure.descriptor.key.version,
        ] {
            field(&mut h, v.as_bytes());
        }
        field(&mut h, &live.manifest_sha256);
        field(&mut h, &live.target_sha256);
        field(
            &mut h,
            match live.environment {
                super::Environment::Development => b"development".as_slice(),
                super::Environment::Test => b"test".as_slice(),
                super::Environment::Production => b"production".as_slice(),
            },
        );
        field(&mut h, &live.policy_revision.to_be_bytes());
        field(&mut h, action(exposure.descriptor.action).as_bytes());
        field(&mut h, &schema.sha256());
        field(&mut h, &arguments.sha256());
        field(&mut h, &deadline_ms.to_be_bytes());
        let review = Review {
            id,
            turn,
            request: Request {
                scope: self.scope.clone(),
                action: exposure.descriptor.action,
                fingerprint: h.finalize().into(),
            },
            deadline_ms,
            schema_sha256: schema.sha256(),
            arguments_sha256: arguments.sha256(),
        };
        self.next = id;
        self.state = State::Pending(Box::new(Pending {
            review: review.clone(),
            exposure,
            handle,
            arguments,
        }));
        Ok(review)
    }
    /// A3 is Ask for all connector calls. Even a broad Allow rule is
    /// insufficient: the current broker must issue an exact Ask approval.
    /// Pending intent and approval are consumed on every dispatch attempt.
    #[allow(clippy::too_many_arguments)]
    pub fn dispatch(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        live: &Binding,
        review: &Review,
        policy: &Policy,
        approval: Approval,
        now: u64,
    ) -> Result<Dispatch, Error> {
        self.advance(now)?;
        if self.phase() != Phase::AwaitingApproval {
            return Err(Error::State);
        }
        let State::Pending(p) = std::mem::replace(&mut self.state, State::Idle) else {
            return Err(Error::State);
        };
        if &p.review != review {
            return Err(Error::Stale);
        }
        self.check(manager, registry, &p.exposure, &p.handle, live, now)?;
        if policy.decide(&p.review.request) != Decision::Ask {
            return Err(Error::Denied);
        }
        let approval_expires_ms = approval.expires_ms;
        let allowed = policy
            .authorize(&p.review.request, Some(approval), now)
            .map_err(|_| Error::Denied)?;
        if !allowed.matches(&p.review.request, now) {
            return Err(Error::Denied);
        }
        self.state = State::Active(Box::new(Active {
            review: p.review.clone(),
            exposure: p.exposure,
            handle: p.handle,
            approval_expires_ms,
        }));
        Ok(Dispatch {
            review: p.review,
            arguments: p.arguments,
        })
    }
    /// Recheck live gates before any subsequent host-controlled send. A
    /// revoked/expired effect cannot be presumed absent; retain uncertainty.
    pub fn revalidate(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        live: &Binding,
        policy: &Policy,
        now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let State::Active(a) = &self.state else {
            return Err(Error::State);
        };
        if now >= a.approval_expires_ms
            || self
                .check(manager, registry, &a.exposure, &a.handle, live, now)
                .is_err()
            || policy.decide(&a.review.request) != Decision::Ask
        {
            self.state = State::Unknown(a.review.clone());
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Cancellation/disconnect after dispatch never asserts no effect.
    pub fn interrupt(&mut self, now: u64) -> Result<(), Error> {
        self.advance(now)?;
        self.state = match &self.state {
            State::Active(a) => State::Unknown(a.review.clone()),
            State::Unknown(r) => State::Unknown(r.clone()),
            _ => State::Idle,
        };
        Ok(())
    }
    /// Trusted adapter must establish terminal outcome and physical cleanup.
    /// Only retain bounded metadata, never raw output or provider secrets.
    #[allow(clippy::too_many_arguments)]
    pub fn finish(
        &mut self,
        ticket: Dispatch,
        outcome: Outcome,
        bytes: &[u8],
        evidence: EvidenceId,
        effects_resolved: bool,
        now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let State::Active(a) = &self.state else {
            return Err(Error::State);
        };
        if a.review != ticket.review {
            return Err(Error::Stale);
        }
        if !effects_resolved
            || outcome == Outcome::Ambiguous
            || bytes.len() > MAX_OUTPUT_BYTES
            || self.evidence.contains(evidence.as_str())
        {
            self.state = State::Unknown(a.review.clone());
            return Err(Error::Evidence);
        }
        self.evidence.insert(evidence.as_str().to_owned());
        self.records.push(Output {
            call: a.review.id,
            fingerprint: a.review.request.fingerprint,
            outcome,
            evidence,
            output_sha256: Sha256::digest(bytes).into(),
            output_bytes: bytes.len(),
        });
        self.state = State::Idle;
        Ok(())
    }
    /// Reconciliation is a distinct host action. Never claim the original
    /// invocation succeeded and never automatically replay. New calls
    /// require fresh explicit approval even after reconciliation.
    pub fn reconcile(
        &mut self,
        review: &Review,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        now: u64,
    ) -> Result<(), Error> {
        self.advance(now)?;
        let State::Unknown(r) = &self.state else {
            return Err(Error::State);
        };
        if r != review {
            return Err(Error::Stale);
        }
        if !confirmed || !effects_resolved || self.evidence.contains(evidence.as_str()) {
            return Err(Error::Evidence);
        }
        self.evidence.insert(evidence.as_str().to_owned());
        self.records.push(Output {
            call: r.id,
            fingerprint: r.request.fingerprint,
            outcome: Outcome::Ambiguous,
            evidence,
            output_sha256: [0; 32],
            output_bytes: 0,
        });
        self.state = State::Idle;
        Ok(())
    }
}
