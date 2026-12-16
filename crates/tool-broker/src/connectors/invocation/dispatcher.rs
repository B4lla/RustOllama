//! Trusted-host dispatcher contract. No IPC, OS authentication, durable
//! product integration, network or credentials. Journal and transport adapters
//! must satisfy their contracts before this is wired to product execution.
pub mod f01;
pub mod mcp;
pub mod sqlite;
use super::{Error as GateError, Gate, Outcome, Output, Phase, Review};
use crate::{
    Action, Approval, Decision, Policy, Rule, Scope,
    connectors::{Binding, ConnectorManager},
    toolset::{PromptSnapshot, ToolKey, ToolRegistry},
};
use ai_domain::{EvidenceId, RunId};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const MAX_RULES: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopedRule {
    pub scope: Scope,
    pub key: ToolKey,
    pub action: Action,
    pub decision: Decision,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Gate(GateError),
    Denied,
    Stale,
    Invalid,
    Limit,
    Journal,
    Unresolved,
    Transport,
    Cancelled,
}
impl From<GateError> for Error {
    fn from(value: GateError) -> Self {
        Self::Gate(value)
    }
}

/// A host-owned revisioned policy. Workspace rules apply to descendants;
/// project rules to that project's conversations; conversation rules are
/// exact (including project). Deny > Ask > Allow; absent grant is Deny.
/// This is configuration, not permission to bypass A3 or a remote grant.
#[derive(Clone)]
pub struct Permissions {
    anchor: Scope,
    revision: u64,
    rules: Vec<ScopedRule>,
}
impl Permissions {
    pub fn new(mut anchor: Scope) -> Self {
        anchor.project = None;
        anchor.conversation = None;
        Self {
            anchor,
            revision: 0,
            rules: Vec::new(),
        }
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn anchor(&self) -> &Scope { &self.anchor }
    pub fn rules(&self) -> &[ScopedRule] { &self.rules }
    fn same_root(&self, scope: &Scope) -> bool {
        self.anchor.owner == scope.owner && self.anchor.workspace == scope.workspace
    }
    pub fn replace(&mut self, expected: u64, rules: Vec<ScopedRule>) -> Result<u64, Error> {
        if expected != self.revision {
            return Err(Error::Stale);
        }
        if rules.len() > MAX_RULES {
            return Err(Error::Limit);
        }
        for (i, rule) in rules.iter().enumerate() {
            if !self.same_root(&rule.scope) {
                return Err(Error::Invalid);
            }
            if rules[..i]
                .iter()
                .any(|r| r.scope == rule.scope && r.key == rule.key && r.action == rule.action)
            {
                return Err(Error::Invalid);
            }
        }
        let next = self.revision.checked_add(1).ok_or(Error::Limit)?;
        self.rules = rules;
        self.revision = next;
        Ok(next)
    }
    pub fn decide(&self, scope: &Scope, key: &ToolKey, action: Action) -> Decision {
        if !self.same_root(scope) {
            return Decision::Deny;
        }
        let mut decision = None;
        for r in &self.rules {
            if &r.key != key || r.action != action {
                continue;
            }
            let applies = if r.scope.conversation.is_some() {
                &r.scope == scope
            } else if r.scope.project.is_some() {
                r.scope.project == scope.project
            } else {
                true
            };
            if !applies {
                continue;
            }
            decision =
                Some(decision.map_or(r.decision, |previous| crate::restrict(previous, r.decision)));
        }
        decision.unwrap_or(Decision::Deny)
    }
}

/// Metadata-only write-ahead record. No args, output, credential or endpoint.
/// Journal authority must be shared across all dispatchers for the scope.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub scope: Scope,
    pub run: RunId,
    pub key: ToolKey,
    pub review: Review,
    pub target_sha256: [u8; 32],
    pub permission_revision: u64,
    pub approval_issued_ms: u64,
    pub approval_expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JournalError;
pub trait Journal {
    /// Load the single authoritative policy for the owner/workspace.
    fn load_permissions(&self, scope: &Scope) -> Result<Permissions, JournalError>;
    /// Atomic CAS. No stale or partial replacement.
    fn save_permissions(&mut self, expected: u64, next: &Permissions) -> Result<(), JournalError>;
    /// False for any unresolved intent for this exact scope (across runs).
    fn is_clear(&self, scope: &Scope) -> Result<bool, JournalError>;
    /// Atomically persist intent BEFORE returning success. Reject duplicate
    /// fingerprints and concurrent unresolved calls in the same scope.
    /// On any uncertain I/O, return error. No replay on recovery.
    fn begin(&mut self, intent: &Intent) -> Result<(), JournalError>;
    /// Compare exact intent identity and commit terminal metadata atomically.
    /// Preserve unresolved state if the operation cannot be verified.
    fn complete(&mut self, intent: &Intent, output: &Output) -> Result<(), JournalError>;
    /// Production bridge receives the exact approved bytes transiently, not
    /// merely a digest. Must reserve against the authoritative current scope,
    /// schema, approval and account before returning success.
    fn reserve(&mut self, intent: &Intent, _binding: &Binding, _args: &str,
        _now: u64) -> Result<(), JournalError> { self.begin(intent) }
    /// Live authority and durable reservation during I/O. False/error is sticky
    /// at the dispatcher. The lab journal uses the existing policy checks.
    fn check_active(&self, _intent: &Intent, _now: u64) -> Result<(), JournalError> { Ok(()) }
    /// Preserve unresolved state, including partial/uncertain reservation I/O.
    fn mark_unknown(&mut self, _intent: &Intent, _now: u64) -> Result<(), JournalError> { Ok(()) }
    fn complete_at(&mut self, intent: &Intent, output: &Output, _now: u64)
        -> Result<(), JournalError> { self.complete(intent, output) }
    /// Production implementations also check authority at actual handoff.
    fn check_delivery(&self, _scope: &Scope, _run: &RunId, _fingerprint: [u8;32],
        _now: u64) -> Result<(), JournalError> { Ok(()) }
}

/// Borrowed only for one authorized transport call; construction is private.
pub struct Invocation<'a> {
    scope:&'a Scope,
    binding: &'a Binding,
    key: &'a ToolKey,
    fingerprint: [u8; 32],
    canonical_arguments: &'a str,
    schema_sha256: [u8; 32],
    arguments_sha256: [u8; 32],
    deadline_ms: u64,
    checkpoint: &'a mut dyn FnMut() -> bool,
}
impl<'a> Invocation<'a> {
    pub fn scope(&self)->&'a Scope{self.scope}
    pub fn binding(&self) -> &'a Binding {
        self.binding
    }
    pub fn key(&self) -> &'a ToolKey {
        self.key
    }
    pub fn fingerprint(&self) -> [u8; 32] {
        self.fingerprint
    }
    pub fn canonical_arguments(&self) -> &'a str {
        self.canonical_arguments
    }
    pub fn schema_sha256(&self) -> [u8; 32] {
        self.schema_sha256
    }
    pub fn arguments_sha256(&self) -> [u8; 32] {
        self.arguments_sha256
    }
    pub fn deadline_ms(&self) -> u64 {
        self.deadline_ms
    }
    /// Check immediately before sending and between I/O steps. False is sticky.
    pub fn checkpoint(&mut self) -> bool {
        (self.checkpoint)()
    }
}
/// One-way host cancellation signal. Never reuse for a new call.
#[derive(Clone, Default)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}
/// Restricted projection of host-approved structured fields, never raw text.
/// Not an authorization to send this data to a remote model or worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scalar {
    Bool(bool),
    Integer(i64),
}
pub struct ConsumerResult {
    fields: std::collections::BTreeMap<String, Scalar>,
}
impl ConsumerResult {
    pub fn fields(&self) -> &std::collections::BTreeMap<String, Scalar> {
        &self.fields
    }
}
pub struct Execution {
    pub audit: Output,
    pub result: Option<ConsumerResult>,
}
pub struct Report {
    pub result: Option<ConsumerResult>,
    pub outcome: Outcome,
    pub output: Vec<u8>,
    pub evidence: EvidenceId,
    pub effects_resolved: bool,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TransportError;
pub trait Transport {
    /// Trusted adapter only. Enforce target/audience, credentials, actual
    /// deadline, output cap and physical cancellation before reporting.
    /// Never automatically retry a call. Error means effects are uncertain.
    fn invoke(&mut self, invocation: Invocation<'_>) -> Result<Report, TransportError>;
    /// Best effort abort/quarantine; not evidence of physical cancellation.
    fn quarantine(&mut self, fingerprint: [u8; 32]);
}

/// Linear confirmation created by the authenticated host after showing exact
/// review details. Not a serializable token or a proof of user identity.
pub struct Confirmation {
    review: Review,
    revision: u64,
    approval: Approval,
}

pub struct Dispatcher<J> {
    gate: Gate,
    permissions: Permissions,
    journal: J,
    unresolved: Option<Intent>,
    committed: usize,
    blocked: bool,
}
impl<J: Journal> Dispatcher<J> {
    pub fn new(manager: &ConnectorManager, run: RunId, journal: J) -> Result<Self, Error> {
        let gate = Gate::new(manager, run)?;
        let permissions = journal
            .load_permissions(&gate.scope)
            .map_err(|_| Error::Journal)?;
        if !permissions.same_root(&gate.scope) {
            return Err(Error::Denied);
        }
        Ok(Self {
            gate,
            permissions,
            journal,
            unresolved: None,
            committed: 0,
            blocked: false,
        })
    }
    pub fn phase(&self) -> Phase {
        self.gate.phase()
    }
    pub fn permission_revision(&self) -> u64 {
        self.permissions.revision()
    }
    /// Only records accepted by the durable journal, not tentative gate state.
    pub fn records(&self) -> &[Output] {
        &self.gate.records()[..self.committed]
    }
    pub fn journal(&self) -> &J {
        &self.journal
    }
    fn locally_blocked(&self) -> bool {
        self.blocked || self.unresolved.is_some() || self.gate.phase() == Phase::Unknown
    }
    /// Treat a failed durable lookup as blocked too, including after restart.
    pub fn blocked(&self) -> bool {
        self.locally_blocked() || !matches!(self.journal.is_clear(&self.gate.scope), Ok(true))
    }
    fn current_policy(&self) -> Result<(), Error> {
        let current = self
            .journal
            .load_permissions(&self.gate.scope)
            .map_err(|_| Error::Journal)?;
        if !current.same_root(&self.gate.scope)
            || current.revision != self.permissions.revision
            || current.rules != self.permissions.rules
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    /// Reload only with no pending approval/effect. Never restore a ticket.
    pub fn reload_permissions(&mut self, now: u64) -> Result<u64, Error> {
        self.gate.advance(now)?;
        if self.gate.phase() == Phase::AwaitingApproval {
            self.gate.interrupt(now)?;
        }
        if self.gate.phase() != Phase::Idle || self.blocked() {
            return Err(Error::Unresolved);
        }
        let current = self
            .journal
            .load_permissions(&self.gate.scope)
            .map_err(|_| Error::Journal)?;
        if !current.same_root(&self.gate.scope) || current.revision < self.permissions.revision {
            return Err(Error::Stale);
        }
        self.permissions = current;
        Ok(self.permissions.revision)
    }
    fn ready(&self) -> Result<(), Error> {
        if self.locally_blocked()
            || !self
                .journal
                .is_clear(&self.gate.scope)
                .map_err(|_| Error::Journal)?
        {
            return Err(Error::Unresolved);
        }
        self.current_policy()
    }
    pub fn replace_permissions(
        &mut self,
        expected: u64,
        rules: Vec<ScopedRule>,
        now: u64,
    ) -> Result<u64, Error> {
        self.gate.advance(now)?;
        let mut next = self.permissions.clone();
        let revision = next.replace(expected, rules)?;
        self.journal
            .save_permissions(expected, &next)
            .map_err(|_| Error::Journal)?;
        self.permissions = next;
        // Every change invalidates pending confirmation, even when effective
        // policy appears unchanged. Unknown stays blocked.
        if self.gate.phase() == Phase::AwaitingApproval {
            self.gate.interrupt(now)?;
        }
        Ok(revision)
    }
    pub fn begin_turn(
        &mut self,
        registry: &mut ToolRegistry,
        snapshot: PromptSnapshot,
        now: u64,
    ) -> Result<(), Error> {
        self.ready()?;
        Ok(self.gate.begin_turn(registry, snapshot, now)?)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        binding: &Binding,
        key: &ToolKey,
        args: &str,
        now: u64,
        ttl_ms: u64,
    ) -> Result<Review, Error> {
        self.ready()?;
        let review = self
            .gate
            .prepare(manager, registry, binding, key, args, now, ttl_ms)?;
        if self
            .permissions
            .decide(&review.request.scope, key, review.request.action)
            == Decision::Deny
        {
            self.gate.interrupt(now)?;
            return Err(Error::Denied);
        }
        Ok(review)
    }
    pub fn review_details(&self, review: &Review) -> Result<super::ReviewDetails<'_>, Error> {
        Ok(self.gate.review_details(review)?)
    }
    /// A3 remains conservative: configured Allow still requires an explicit
    /// confirmation for connector calls. No auto-approval of reads here.
    fn ask_policy(review: &Review) -> Policy {
        Policy::new(vec![Rule {
            scope: review.request.scope.clone(),
            action: review.request.action,
            decision: Decision::Ask,
            fingerprint: Some(review.request.fingerprint),
        }])
    }
    pub fn confirm(
        &mut self,
        review: &Review,
        confirmed: bool,
        now: u64,
        expires: u64,
    ) -> Result<Confirmation, Error> {
        self.ready()?;
        self.gate.advance(now)?;
        let details = self.gate.review_details(review)?;
        if !confirmed {
            self.gate.interrupt(now)?;
            return Err(Error::Denied);
        }
        if self.permissions.decide(
            &review.request.scope,
            &details.descriptor.key,
            review.request.action,
        ) == Decision::Deny
            || expires > review.deadline_ms
        {
            return Err(Error::Denied);
        }
        let approval = Self::ask_policy(review)
            .approve(&review.request, now, expires)
            .map_err(|_| Error::Denied)?;
        Ok(Confirmation {
            review: review.clone(),
            revision: self.permissions.revision(),
            approval,
        })
    }
    fn uncertain(&mut self) {
        let now = self.gate.now;
        // Already-observed time cannot move backwards.
        if self.gate.interrupt(now).is_err() {
            self.blocked = true;
        }
        if let Some(intent)=self.unresolved.as_ref() {
            if self.journal.mark_unknown(intent,now).is_err(){self.blocked=true;}
        }
    }
    /// Serialized host call: consume confirmation, write ahead, recheck with
    /// fresh monotonic time, invoke once, recheck and commit terminal metadata.
    /// Journal failure after effect is a hard latch, not a clean failure.
    #[allow(clippy::too_many_arguments)]
    pub fn execute<T: Transport, C: FnMut() -> u64>(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        binding: &Binding,
        confirmation: Confirmation,
        transport: &mut T,
        mut clock: C,
    ) -> Result<Output, Error> {
        self.execute_cancellable(
            manager,
            registry,
            binding,
            confirmation,
            transport,
            &Cancellation::default(),
            &mut clock,
        )
    }
    #[allow(clippy::too_many_arguments)]
    pub fn execute_cancellable<T: Transport, C: FnMut() -> u64>(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        binding: &Binding,
        confirmation: Confirmation,
        transport: &mut T,
        cancellation: &Cancellation,
        mut clock: C,
    ) -> Result<Output, Error> {
        self.execute_with_result(
            manager,
            registry,
            binding,
            confirmation,
            transport,
            cancellation,
            &mut clock,
        )
        .map(|execution| execution.audit)
    }
    /// Return ephemeral projection only after durable terminal recording and
    /// final policy/clock checks. The host still controls consumer egress.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_with_result<T: Transport, C: FnMut() -> u64>(
        &mut self,
        manager: &mut ConnectorManager,
        registry: &mut ToolRegistry,
        binding: &Binding,
        confirmation: Confirmation,
        transport: &mut T,
        cancellation: &Cancellation,
        mut clock: C,
    ) -> Result<Execution, Error> {
        self.ready()?;
        let now = clock();
        self.gate.advance(now)?;
        if cancellation.is_cancelled() {
            self.gate.interrupt(now)?;
            return Err(Error::Cancelled);
        }
        if confirmation.revision != self.permissions.revision() {
            return Err(Error::Stale);
        }
        let review = confirmation.review;
        let details = self.gate.review_details(&review)?;
        let key = details.descriptor.key.clone();
        if self
            .permissions
            .decide(&review.request.scope, &key, review.request.action)
            == Decision::Deny
        {
            self.gate.interrupt(now)?;
            return Err(Error::Denied);
        }
        let intent = Intent {
            scope: review.request.scope.clone(),
            run: self.gate.run.clone(),
            key,
            review: review.clone(),
            target_sha256: details.binding.target_sha256,
            permission_revision: confirmation.revision,
            approval_issued_ms: confirmation.approval.issued_ms,
            approval_expires_ms: confirmation.approval.expires_ms,
        };
        let policy = Self::ask_policy(&review);
        let ticket = self.gate.dispatch(
            manager,
            registry,
            binding,
            &review,
            &policy,
            confirmation.approval,
            now,
        )?;
        self.unresolved = Some(intent.clone());
        if self.journal.reserve(&intent,binding,ticket.canonical_arguments(),now).is_err() {
            self.blocked = true;
            self.uncertain();
            return Err(Error::Journal);
        }
        if let Err(e) = self
            .gate
            .revalidate(manager, registry, binding, &policy, clock())
        {
            self.uncertain();
            return Err(e.into());
        }
        if let Err(e) = self.current_policy() {
            self.uncertain();
            return Err(e);
        }
        // Policy reload itself may take time; recheck after it too.
        if let Err(e) = self
            .gate
            .revalidate(manager, registry, binding, &policy, clock())
        {
            self.uncertain();
            return Err(e.into());
        }
        let deadline = review.deadline_ms.min(intent.approval_expires_ms);
        let checked_at=clock();
        if checked_at<self.gate.now||checked_at>=deadline||self.journal.check_active(&intent,checked_at).is_err(){
            self.uncertain();
            return Err(Error::Journal);
        }
        let id = review.request.fingerprint;
        let mut last = checked_at;
        let mut denied = false;
        let report = {
            let mut checkpoint = || {
                if denied {
                    return false;
                }
                let before = clock();
                if cancellation.is_cancelled()
                    || before < last
                    || before >= deadline
                    || self.current_policy().is_err()
                    || self.journal.check_active(&intent,before).is_err()
                {
                    denied = true;
                    return false;
                }
                let after = clock();
                if cancellation.is_cancelled() || after < before || after >= deadline {
                    denied = true;
                    return false;
                }
                last = after;
                true
            };
            if !checkpoint() {
                Err(TransportError)
            } else {
                transport.invoke(Invocation {
                    scope:&intent.scope,
                    binding,
                    key: &intent.key,
                    fingerprint: id,
                    canonical_arguments: ticket.canonical_arguments(),
                    schema_sha256: review.schema_sha256,
                    arguments_sha256: review.arguments_sha256,
                    deadline_ms: deadline,
                    checkpoint: &mut checkpoint,
                })
            }
        };
        if self.gate.advance(last).is_err(){denied=true;}
        if denied || cancellation.is_cancelled() {
            transport.quarantine(id);
            self.uncertain();
            return Err(if cancellation.is_cancelled() {
                Error::Cancelled
            } else {
                Error::Denied
            });
        }
        let report = match report {
            Ok(report) => report,
            Err(_) => {
                transport.quarantine(id);
                self.uncertain();
                return Err(Error::Transport);
            }
        };
        if let Err(e) = self.current_policy() {
            transport.quarantine(id);
            self.uncertain();
            return Err(e);
        }
        let finished_at = clock();
        if finished_at < last || finished_at>=deadline || cancellation.is_cancelled()
            || self.journal.check_active(&intent,finished_at).is_err() {
            transport.quarantine(id);
            self.uncertain();
            return Err(if cancellation.is_cancelled() {
                Error::Cancelled
            } else {
                Error::Denied
            });
        }
        if let Err(e) = self
            .gate
            .revalidate(manager, registry, binding, &policy, finished_at)
        {
            transport.quarantine(id);
            self.uncertain();
            return Err(e.into());
        }
        if let Err(e) = self.gate.finish(
            ticket,
            report.outcome,
            &report.output,
            report.evidence,
            report.effects_resolved,
            finished_at,
        ) {
            transport.quarantine(id);
            self.uncertain();
            return Err(e.into());
        }
        let audit = match self.commit_terminal(&intent,finished_at) {
            Ok(output) => output,
            Err(error) => {
                transport.quarantine(id);
                return Err(error);
            }
        };
        // The effect is already terminal: suppress delivery rather than
        // rewrite the audit or trigger an automatic retry on late revocation.
        let result = if audit.outcome == Outcome::Completed && report.result.is_some() {
            let before = clock();
            let valid = !cancellation.is_cancelled()
                && before >= finished_at
                && before < deadline
                && self.current_policy().is_ok()
                && self.journal.check_delivery(&intent.scope,&intent.run,id,before).is_ok();
            let after = clock();
            if valid && !cancellation.is_cancelled() && after >= before && after < deadline {
                report.result
            } else {
                transport.quarantine(id);
                None
            }
        } else {
            None
        };
        Ok(Execution { audit, result })
    }
    fn commit_terminal(&mut self, intent: &Intent, now:u64) -> Result<Output, Error> {
        let Some(output) = self.gate.records().last().cloned() else {
            self.blocked = true;
            return Err(Error::Journal);
        };
        if output.fingerprint != intent.review.request.fingerprint
            || self.journal.complete_at(intent, &output,now).is_err()
        {
            let _=self.journal.mark_unknown(intent,now);
            self.blocked = true;
            return Err(Error::Journal);
        }
        self.committed = self.gate.records().len();
        self.unresolved = None;
        self.blocked = false;
        Ok(output)
    }
    /// Explicit host reconciliation, never retry. A journal terminal-write
    /// failure after Gate reached Idle requires external durable recovery.
    pub fn reconcile(
        &mut self,
        evidence: EvidenceId,
        confirmed: bool,
        effects_resolved: bool,
        now: u64,
    ) -> Result<Output, Error> {
        let intent = self.unresolved.clone().ok_or(Error::Unresolved)?;
        self.gate
            .reconcile(&intent.review, evidence, confirmed, effects_resolved, now)?;
        self.commit_terminal(&intent,now)
    }
}
