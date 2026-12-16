//! Bounded JSONL transport boundary for a host-supervised Codex connection.
//! No process launch, SDK schema, permissions, credentials or background task.
//! The caller owns a trusted, serialized, deadline-bounded I/O endpoint.
pub mod approval;
use super::{CodexDispatch, Digest, Error as DispatchError, NativeLink};
use crate::lifecycle::{Observation, Pool, sessions::Book};
use crate::{AccountSnapshot, Negotiated, codex, framing};
use ai_domain::EvidenceId;
use approval::{Challenge, Decision, Gate, Proposal, RequestId};
use serde_json::{Map, Value};
use std::io::Write;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Dispatch(DispatchError),
    Frame(framing::Error),
    Decode,
    Correlation,
    Unsupported,
    Closed,
    Limit,
    Sink,
    ProviderInterrupted(codex::wire_v2::auth_events::Fault),
}
impl From<DispatchError> for Error {
    fn from(e: DispatchError) -> Self {
        Self::Dispatch(e)
    }
}
impl From<framing::Error> for Error {
    fn from(e: framing::Error) -> Self {
        Self::Frame(e)
    }
}

/// Output of the trusted, version-pinned schema decoder, not a wire schema.
/// The decoder verifies native IDs, payload and evidence redaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decoded {
    Reply(codex::Reply),
    AccountFault(codex::wire_v2::auth_events::Fault),
    TurnFault {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        fault: codex::wire_v2::auth_events::Fault,
    },
    VerifiedThread(codex::wire_v2::threads::Verified),
    History(codex::wire_v2::history::Page),
    ThreadNotice(codex::wire_v2::events::Key),
    ThreadStatus {
        thread: codex::NativeThreadRef,
        status: codex::wire_v2::events::Status,
    },
    StreamItem {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        event: codex::wire_v2::events::Event,
    },
    PublicStream {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        event: codex::wire_v2::events::Event,
        text: Option<codex::wire_v2::events::PublicText>,
    },
    TrackedTerminal {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        outcome: codex::Outcome,
        items: Vec<(codex::wire_v2::events::Key, codex::wire_v2::events::Kind)>,
    },
    Text {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        evidence: EvidenceId,
    },
    Item {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        evidence: EvidenceId,
    },
    Approval(Proposal),
    PinnedApproval(codex::wire_v2::approvals::Checked),
    TurnDiff {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        evidence: EvidenceId,
    },
    ContextCompacted {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
    },
    Resolved {
        thread: codex::NativeThreadRef,
        request: RequestId,
    },
    TokenUsage {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        snapshot: crate::telemetry::TokenSnapshot,
    },
    RateLimits(crate::telemetry::QuotaSnapshot),
    CodexQuota(codex::wire_v2::quota::Snapshot),
    TurnStarted {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
    },
    Terminal {
        thread: codex::NativeThreadRef,
        turn: codex::NativeTurnRef,
        outcome: codex::Outcome,
    },
}

/// Bounded, reviewed replacement snapshots in first-item order. Completed
/// text is authoritative only for that item, not the provider run outcome.
#[derive(Default)]
struct PublicBuffer {
    items: Vec<codex::wire_v2::events::PublicText>,
    bytes: usize,
    omitted_completed: usize,
}
impl PublicBuffer {
    fn apply(
        &mut self,
        event: &codex::wire_v2::events::Event,
        text: Option<codex::wire_v2::events::PublicText>,
    ) -> Result<(), Error> {
        use codex::wire_v2::events::{Event, Kind, Stage};
        let (key, complete) = match event {
            Event::Delta {
                key,
                kind: Kind::AgentMessage,
                ..
            } => (*key, false),
            Event::Lifecycle {
                key,
                kind: Kind::AgentMessage,
                stage: Stage::Completed,
                ..
            } => (*key, true),
            _ => return Err(Error::Correlation),
        };
        let pos = self.items.iter().position(|v| v.key == key);
        if pos.is_some_and(|p| self.items[p].complete()) {
            return Err(Error::Correlation);
        }
        let Some(text) = text else {
            // Withheld content invalidates the previous visible snapshot,
            // including when the final full response cannot be reviewed.
            if let Some(p) = pos {
                self.bytes -= self.items.remove(p).body().len();
            }
            if complete {
                self.omitted_completed =
                    self.omitted_completed.checked_add(1).ok_or(Error::Limit)?;
            }
            return Ok(());
        };
        if text.key != key || text.complete() != complete {
            return Err(Error::Correlation);
        }
        if let Some(p) = pos {
            if self.items[p].id() != text.id() {
                return Err(Error::Correlation);
            }
        } else if self.items.iter().any(|v| v.id() == text.id()) {
            return Err(Error::Correlation);
        }
        let old = pos.map_or(0, |p| self.items[p].body().len());
        let next = self
            .bytes
            .checked_sub(old)
            .and_then(|n| n.checked_add(text.body().len()))
            .ok_or(Error::Limit)?;
        if next > 4 * 1024 * 1024 || (pos.is_none() && self.items.len() >= 128) {
            return Err(Error::Limit);
        }
        match pos {
            Some(p) => self.items[p] = text,
            None => self.items.push(text),
        }
        self.bytes = next;
        Ok(())
    }
}

/// No raw prompt, stderr, response or native credential is retained or logged.
/// Only one bounded frame may remain pending across calls.
pub struct Transport {
    dispatch: CodexDispatch,
    decoder: framing::Decoder,
    frame_limit: usize,
    failed: bool,
    auth_fault: Option<codex::wire_v2::auth_events::Fault>,
    auth_fence_reported: Option<bool>,
    approvals: Gate,
    telemetry: crate::telemetry::Ledger,
    codex_quota: Option<codex::wire_v2::quota::Snapshot>,
    thread_plan: Option<codex::wire_v2::threads::Plan>,
    verified_thread: Option<codex::wire_v2::threads::Verified>,
    stream: codex::wire_v2::events::Tracker,
    public: PublicBuffer,
    history: Option<codex::wire_v2::history::Pager>,
    history_review: Option<codex::wire_v2::history_text::Review>,
}
impl Transport {
    pub fn new(dispatch: CodexDispatch, frame_limit: usize) -> Result<Self, Error> {
        let telemetry = crate::telemetry::Ledger::new(
            dispatch.session.thread().clone(),
            dispatch.lease.run.clone(),
        );
        Ok(Self {
            dispatch,
            decoder: framing::Decoder::new(frame_limit)?,
            frame_limit,
            failed: false,
            auth_fault: None,
            auth_fence_reported: None,
            approvals: Gate::default(),
            telemetry,
            codex_quota: None,
            thread_plan: None,
            verified_thread: None,
            stream: Default::default(),
            public: Default::default(),
            history: None,
            history_review: None,
        })
    }
    pub(crate) fn lease(&self) -> &crate::lifecycle::Lease {
        &self.dispatch.lease
    }
    pub(crate) fn connection(&self) -> &codex::ConnectionId {
        self.dispatch.session.connection()
    }
    pub(crate) fn check_active(&self, pool: &mut Pool, now: u64) -> Result<(), Error> {
        self.healthy()?;
        self.dispatch.active(pool, now)?;
        Ok(())
    }
    pub(crate) fn mark_io_failure(&mut self, pool: &mut Pool) {
        self.poison(pool);
    }
    fn interrupt_provider(
        &mut self,
        pool: &mut Pool,
        fault: codex::wire_v2::auth_events::Fault,
    ) -> Error {
        if self.auth_fault.is_none() {
            self.auth_fault = Some(fault);
        }
        self.poison(pool);
        Error::ProviderInterrupted(fault)
    }
    /// Deliver only the first fault for the exact run; a stale transport
    /// cannot ask the principal to fence the successor. A failed callback
    /// is observable, never interpreted as durable reconciliation.
    pub(crate) fn report_auth_fault(
        &mut self,
        pool: &Pool,
        now: u64,
        host: &mut impl codex::wire_v2::Host,
    ) {
        use codex::wire_v2::auth_events::ActiveReview;
        if self.auth_fence_reported.is_some() {
            return;
        }
        let Some(fault) = self.auth_fault else {
            return;
        };
        let Ok(w) = pool.worker(self.dispatch.lease.worker) else {
            return;
        };
        if w.last_run != self.dispatch.lease.run || w.thread != *self.dispatch.session.thread() {
            return;
        }
        let reported = host
            .fence_active_authentication(
                &ActiveReview {
                    lease: &self.dispatch.lease,
                    connection: self.connection(),
                    thread: self.dispatch.session.thread(),
                    identity: w.review.native_identity,
                    profile: w.review.profile_root,
                    release: w.review.release,
                    policy: w.review.policy_revision,
                    now_ms: now,
                },
                fault,
            )
            .is_ok();
        self.auth_fence_reported = Some(reported);
    }
    fn interrupt_pinned(
        &mut self,
        pool: &mut Pool,
        now: u64,
        host: &mut impl codex::wire_v2::Host,
        fault: codex::wire_v2::auth_events::Fault,
    ) -> Error {
        let error = self.interrupt_provider(pool, fault);
        self.report_auth_fault(pool, now, host);
        error
    }
    /// Revalidate the exact active profile against a fresh external authority.
    /// This is mandatory for pinned reads, not a new account/credential broker.
    pub(crate) fn check_pinned_auth(
        &mut self,
        pool: &mut Pool,
        now: u64,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
    ) -> Result<(), Error> {
        use codex::wire_v2::auth_events::{ActiveReview, Fault};
        self.healthy()?;
        if self.dispatch.active(pool, now).is_err() {
            return Err(self.interrupt_pinned(pool, now, host, Fault::LeaseInvalid));
        }
        let verified = {
            let w = pool
                .worker(self.dispatch.lease.worker)
                .map_err(|_| Error::Correlation)?;
            decoder.release() == w.review.release
                && host
                    .review_active_authentication(&ActiveReview {
                        lease: &self.dispatch.lease,
                        connection: self.connection(),
                        thread: self.dispatch.session.thread(),
                        identity: w.review.native_identity,
                        profile: w.review.profile_root,
                        release: w.review.release,
                        policy: w.review.policy_revision,
                        now_ms: now,
                    })
                    .is_ok()
        };
        if !verified {
            return Err(self.interrupt_pinned(pool, now, host, Fault::HostReviewLost));
        }
        if self
            .verified_thread
            .as_ref()
            .is_some_and(|proof| proof.write_review().is_some() && !proof.write_current(now))
        {
            return Err(self.interrupt_pinned(pool, now, host, Fault::HostReviewLost));
        }
        if self
            .verified_thread
            .as_ref()
            .is_some_and(|proof| proof.revalidate_auto(now, host).is_err())
        {
            return Err(self.interrupt_pinned(pool, now, host, Fault::HostReviewLost));
        }
        if self.approvals.expired(now) {
            self.poison(pool);
            return Err(Error::Correlation);
        }
        Ok(())
    }
    pub fn phase(&self) -> codex::Phase {
        self.dispatch.phase()
    }
    pub fn pending(&self) -> Option<&codex::Ticket> {
        self.dispatch.pending()
    }
    pub fn pending_bytes(&self) -> usize {
        self.decoder.pending_bytes()
    }
    pub fn terminal(&self) -> Option<codex::Outcome> {
        self.dispatch.terminal()
    }
    pub fn failed(&self) -> bool {
        self.failed
    }
    pub fn approval(&self) -> Option<&Challenge> {
        if self.failed {
            None
        } else {
            self.approvals.pending()
        }
    }
    /// Redacted first failure; never a registry revocation or quota estimate.
    pub fn authentication_fault(&self) -> Option<codex::wire_v2::auth_events::Fault> {
        self.auth_fault
    }
    /// Some(false) means the principal did not acknowledge a durable fence;
    /// even Some(true) is not evidence that the worker has exited.
    pub fn authentication_fence_reported(&self) -> Option<bool> {
        self.auth_fence_reported
    }
    pub fn approval_unresolved(&self) -> bool {
        self.approvals.unresolved()
    }
    pub fn telemetry(&self) -> &crate::telemetry::Ledger {
        &self.telemetry
    }
    pub fn codex_quota(&self, now: u64) -> Option<&codex::wire_v2::quota::Snapshot> {
        if self.failed {
            return None;
        }
        self.codex_quota.as_ref().filter(|q| q.fresh(now))
    }

    /// Per-lease observations; legacy notifications are never counted.
    pub fn auto_compaction(&self) -> Option<&codex::wire_v2::auto_compact::Profile> {
        if self.failed {
            return None;
        }
        self.verified_thread.as_ref()?.auto_compaction()
    }
    pub fn compaction_observations(&self) -> Option<codex::wire_v2::auto_compact::Observations> {
        if self.failed || self.verified_thread.is_none() {
            return None;
        }
        Some(self.stream.compaction_observations())
    }

    fn healthy(&self) -> Result<(), Error> {
        if self.failed {
            Err(Error::Closed)
        } else {
            Ok(())
        }
    }
    fn poison(&mut self, pool: &mut Pool) {
        self.failed = true;
        self.telemetry.invalidate_quota();
        self.codex_quota = None;
        self.thread_plan = None;
        self.verified_thread = None;
        self.history = None;
        self.history_review = None;
        self.public = PublicBuffer::default();
        self.dispatch.quarantine(pool);
    }
    /// Encode the envelope ourselves: the caller cannot override id/method.
    /// Params remain opaque; the host must validate them against the exact
    /// release schema, policy, account and native thread/turn before dispatch.
    fn write_frame(
        writer: &mut impl Write,
        limit: usize,
        method: &str,
        id: Option<u64>,
        params: Option<Map<String, Value>>,
    ) -> Result<(), ()> {
        let mut object = Map::new();
        object.insert("method".to_owned(), Value::String(method.to_owned()));
        if let Some(id) = id {
            object.insert("id".to_owned(), Value::from(id));
        }
        if let Some(params) = params {
            object.insert("params".to_owned(), Value::Object(params));
        }
        // serde's writer stops at the limit instead of allocating an
        // unbounded encoded frame from a large params object.
        let mut bytes = Limited::new(limit);
        serde_json::to_writer(&mut bytes, &object).map_err(|_| ())?;
        bytes.write_all(b"\n").map_err(|_| ())?;
        writer.write_all(&bytes.data).map_err(|_| ())?;
        writer.flush().map_err(|_| ())
    }

    /// The caller must supply a deadline-bounded writer. No async or
    /// blocking subprocess supervision is implemented here. A partial write,
    /// flush failure, or encoding failure poisons the lease, without replay.
    pub fn send(
        &mut self,
        pool: &mut Pool,
        now: u64,
        operation: codex::Operation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        params: Option<Map<String, Value>>,
        writer: &mut impl Write,
    ) -> Result<codex::Ticket, Error> {
        self.send_inner(
            pool, now, operation, account, negotiated, policy, params, writer, false,
        )
    }
    fn send_inner(
        &mut self,
        pool: &mut Pool,
        now: u64,
        operation: codex::Operation,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        params: Option<Map<String, Value>>,
        writer: &mut impl Write,
        auto_reviewed: bool,
    ) -> Result<codex::Ticket, Error> {
        self.healthy()?;
        if self.approvals.unresolved() || operation == codex::Operation::CompactContext {
            return Err(Error::Unsupported);
        }
        if matches!(
            operation,
            codex::Operation::StartThread | codex::Operation::ResumeThread
        ) {
            if let Some(plan) = &self.thread_plan {
                if operation != plan.operation()
                    || !plan.current(now)
                    || params.as_ref() != Some(&plan.params()?)
                {
                    return Err(Error::Correlation);
                }
            }
        }
        if operation == codex::Operation::StartTurn
            && self.auto_compaction().is_some()
            && !auto_reviewed
        {
            return Err(Error::Unsupported);
        }
        if operation == codex::Operation::RateLimits {
            let proof = self.verified_native(pool, now, account, negotiated, policy)?;
            let expected = codex::wire_v2::requests::rate_limits(proof.wire_id())?;
            if params.as_ref() != Some(&expected) {
                return Err(Error::Unsupported);
            }
            self.telemetry.invalidate_quota();
            self.codex_quota = None;
        }
        let limit = self.frame_limit;
        let result = self.dispatch.send(
            pool,
            now,
            operation,
            account,
            negotiated,
            policy,
            |ticket| {
                Self::write_frame(
                    writer,
                    limit,
                    ticket.operation().method(),
                    Some(ticket.id()),
                    params,
                )
            },
        );
        if matches!(&result, Err(DispatchError::Transport)) {
            self.failed = true;
        }
        result.map_err(Into::into)
    }

    /// Only typed text under the current reviewed native configuration can
    /// enter the auto-owned path. Generic send cannot bypass this check.
    pub(crate) fn send_auto_text(
        &mut self,
        pool: &mut Pool,
        now: u64,
        text: &str,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        writer: &mut impl Write,
    ) -> Result<codex::Ticket, Error> {
        self.check_pinned_auth(pool, now, decoder, host)?;
        let proof = self.verified_native(pool, now, account, negotiated, policy)?;
        if proof.auto_compaction().is_none() || !self.history_ready() {
            return Err(Error::Unsupported);
        }
        let params = codex::wire_v2::requests::start_text(proof.wire_id(), text)?;
        self.send_inner(
            pool,
            now,
            codex::Operation::StartTurn,
            account,
            negotiated,
            policy,
            Some(params),
            writer,
            true,
        )
    }

    pub fn initialized(
        &mut self,
        pool: &mut Pool,
        now: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        writer: &mut impl Write,
    ) -> Result<(), Error> {
        self.healthy()?;
        let limit = self.frame_limit;
        let result = self
            .dispatch
            .initialized(pool, now, account, negotiated, policy, |_| {
                Self::write_frame(writer, limit, "initialized", None, None)
            });
        if matches!(&result, Err(DispatchError::Transport)) {
            self.failed = true;
        }
        result.map_err(Into::into)
    }

    pub fn bind_native(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        link: NativeLink,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(), Error> {
        self.healthy()?;
        self.dispatch
            .bind_native(pool, book, now, link, account, negotiated, policy)?;
        Ok(())
    }

    /// Consume ordered bytes from exactly this authenticated connection.
    /// The decoder and evidence sink are synchronous and trusted.
    /// Unknown notifications and server requests are deliberately fail-closed
    /// until their schemas/approval broker are implemented. A partial batch
    /// may already have delivered evidence; it must never be resubmitted.
    pub fn receive(
        &mut self,
        pool: &mut Pool,
        now: u64,
        connection: &codex::ConnectionId,
        chunk: &[u8],
        mut decode: impl FnMut(codex::Incoming, &str) -> Result<Decoded, Error>,
        mut evidence: impl FnMut(EvidenceId) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        self.healthy()?;
        self.dispatch.active(pool, now)?;
        if connection != self.dispatch.session.connection() {
            // A stale connection cannot poison a new worker's lease.
            return Err(Error::Correlation);
        }
        if self.approvals.expired(now) {
            self.poison(pool);
            return Err(Error::Correlation);
        }
        let dispatch = &mut self.dispatch;
        let approvals = &mut self.approvals;
        let telemetry = &mut self.telemetry;
        let codex_quota = &mut self.codex_quota;
        let thread_plan = &mut self.thread_plan;
        let verified_thread = &mut self.verified_thread;
        let stream = &mut self.stream;
        let public = &mut self.public;
        let history = &mut self.history;
        let mut cause = None;
        let result = self.decoder.push(chunk, |line| {
            let frame = (|| -> Result<(), Error> {
                let envelope = codex::classify_line(line.as_bytes()).map_err(|_| Error::Decode)?;
                match envelope {
                    codex::Incoming::ServerRequest(method)
                        if !matches!(
                            method,
                            codex::Method::CommandApproval | codex::Method::FileApproval
                        ) =>
                    {
                        return Err(Error::Unsupported);
                    }
                    codex::Incoming::Notification(codex::Method::Unknown) => {
                        return Err(Error::Unsupported);
                    }
                    codex::Incoming::Success(id) | codex::Incoming::ErrorReply(id)
                        if dispatch.pending().map(codex::Ticket::id) != Some(id) =>
                    {
                        return Err(Error::Correlation);
                    }
                    _ => {}
                }
                let decoded = decode(envelope, line)?;
                match (envelope, decoded) {
                    (
                        codex::Incoming::Notification(codex::Method::AccountUpdated),
                        Decoded::AccountFault(fault),
                    ) => {
                        return Err(Error::ProviderInterrupted(fault));
                    }
                    (
                        codex::Incoming::Notification(
                            codex::Method::ProviderError | codex::Method::TurnCompleted,
                        ),
                        Decoded::TurnFault {
                            thread,
                            turn,
                            fault,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        return Err(Error::ProviderInterrupted(fault));
                    }
                    (codex::Incoming::Success(_), Decoded::History(page)) => {
                        let operation = dispatch
                            .pending()
                            .map(codex::Ticket::operation)
                            .ok_or(Error::Correlation)?;
                        history
                            .as_mut()
                            .ok_or(Error::Correlation)?
                            .accept(operation, page)?;
                        dispatch.reply(pool, now, connection, envelope, codex::Reply::Read)?;
                    }
                    (codex::Incoming::Success(_), Decoded::VerifiedThread(proof)) => {
                        let plan = thread_plan.as_ref().ok_or(Error::Correlation)?;
                        if !proof.matches(plan, now)
                            || dispatch.pending().map(codex::Ticket::operation)
                                != Some(plan.operation())
                        {
                            return Err(Error::Correlation);
                        }
                        stream
                            .confirm_thread(codex::wire_v2::events::Key::new(proof.wire_id())?)?;
                        dispatch.reply(
                            pool,
                            now,
                            connection,
                            envelope,
                            codex::Reply::Thread(proof.native().clone()),
                        )?;
                        *verified_thread = Some(proof);
                        *thread_plan = None;
                    }
                    (codex::Incoming::Success(_), Decoded::CodexQuota(snapshot))
                        if dispatch
                            .pending()
                            .is_some_and(|t| t.operation() == codex::Operation::RateLimits) =>
                    {
                        let w = pool
                            .worker(dispatch.lease.worker)
                            .map_err(|_| Error::Correlation)?;
                        telemetry
                            .accept_quota(
                                now,
                                w.review.native_identity,
                                snapshot.projection().clone(),
                            )
                            .map_err(|_| Error::Correlation)?;
                        dispatch.reply(pool, now, connection, envelope, codex::Reply::Read)?;
                        *codex_quota = Some(snapshot);
                    }
                    (codex::Incoming::Success(_), Decoded::RateLimits(snapshot))
                        if dispatch
                            .pending()
                            .is_some_and(|t| t.operation() == codex::Operation::RateLimits) =>
                    {
                        let w = pool
                            .worker(dispatch.lease.worker)
                            .map_err(|_| Error::Correlation)?;
                        telemetry
                            .accept_quota(now, w.review.native_identity, snapshot)
                            .map_err(|_| Error::Correlation)?;
                        *codex_quota = None;
                        dispatch.reply(pool, now, connection, envelope, codex::Reply::Read)?;
                    }
                    (
                        codex::Incoming::Success(_) | codex::Incoming::ErrorReply(_),
                        Decoded::Reply(reply),
                    ) => {
                        if dispatch
                            .pending()
                            .is_some_and(|t| t.operation() == codex::Operation::RateLimits)
                        {
                            if !matches!(&reply, codex::Reply::Error(_)) {
                                return Err(Error::Decode);
                            }
                            telemetry.invalidate_quota();
                            *codex_quota = None;
                        }
                        if dispatch.pending().is_some_and(|t| {
                            matches!(
                                t.operation(),
                                codex::Operation::HistoryTurns | codex::Operation::HistoryItems
                            )
                        }) {
                            return Err(Error::Correlation);
                        }
                        if thread_plan.is_some()
                            && dispatch.pending().is_some_and(|t| {
                                matches!(
                                    t.operation(),
                                    codex::Operation::StartThread | codex::Operation::ResumeThread
                                )
                            })
                        {
                            // A generic reply cannot bypass the pinned configuration review.
                            return Err(Error::Correlation);
                        }
                        if let codex::Reply::Turn(ref turn) = reply {
                            stream.confirm_turn(turn)?;
                        }
                        dispatch.reply(pool, now, connection, envelope, reply)?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::ThreadStarted),
                        Decoded::ThreadNotice(key),
                    ) => {
                        if thread_plan.is_some()
                            && dispatch
                                .pending()
                                .is_some_and(|t| t.operation() == codex::Operation::StartThread)
                        {
                            stream.notice_thread(key)?;
                        } else if let Some(proof) = verified_thread.as_ref() {
                            if key != codex::wire_v2::events::Key::new(proof.wire_id())? {
                                return Err(Error::Correlation);
                            }
                            stream.notice_thread(key)?;
                        } else {
                            return Err(Error::Correlation);
                        }
                    }
                    (
                        codex::Incoming::Notification(codex::Method::ThreadStatus),
                        Decoded::ThreadStatus { thread, status },
                    ) => {
                        if dispatch.session.native_thread() != Some(&thread) {
                            return Err(Error::Correlation);
                        }
                        if matches!(
                            status,
                            codex::wire_v2::events::Status::SystemError
                                | codex::wire_v2::events::Status::NotLoaded
                        ) {
                            return Err(Error::Correlation);
                        }
                        // Status is informational only, never terminal or authorization.
                    }
                    (
                        codex::Incoming::Notification(
                            codex::Method::TextDelta | codex::Method::ItemCompleted,
                        ),
                        Decoded::PublicStream {
                            thread,
                            turn,
                            event,
                            text,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        if let Some(reference) = stream.accept(event.clone())? {
                            evidence(reference).map_err(|_| Error::Sink)?;
                        }
                        public.apply(&event, text)?;
                    }
                    (
                        codex::Incoming::Notification(
                            codex::Method::ItemStarted
                            | codex::Method::ItemCompleted
                            | codex::Method::TextDelta
                            | codex::Method::CommandOutput
                            | codex::Method::FileOutput
                            | codex::Method::PlanDelta
                            | codex::Method::ReasoningDelta
                            | codex::Method::ReasoningSummaryDelta
                            | codex::Method::ReasoningPart,
                        ),
                        Decoded::StreamItem {
                            thread,
                            turn,
                            event,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        if let Some(reference) = stream.accept(event)? {
                            evidence(reference).map_err(|_| Error::Sink)?;
                        }
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TextDelta),
                        Decoded::Text {
                            thread,
                            turn,
                            evidence: reference,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        evidence(reference).map_err(|_| Error::Sink)?;
                    }
                    (
                        codex::Incoming::Notification(
                            codex::Method::ItemStarted
                            | codex::Method::ItemCompleted
                            | codex::Method::CommandOutput
                            | codex::Method::FileOutput,
                        ),
                        Decoded::Item {
                            thread,
                            turn,
                            evidence: reference,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        evidence(reference).map_err(|_| Error::Sink)?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::ContextCompacted),
                        Decoded::ContextCompacted { thread, turn },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        stream.note_compaction()?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TurnDiff),
                        Decoded::TurnDiff {
                            thread,
                            turn,
                            evidence: reference,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        evidence(reference).map_err(|_| Error::Sink)?;
                    }
                    (codex::Incoming::ServerRequest(method), Decoded::PinnedApproval(checked)) => {
                        let writable = verified_thread
                            .as_ref()
                            .is_some_and(|proof| proof.write_current(now));
                        let checked = checked.restrict_to_profile(writable);
                        let proposal = checked.proposal();
                        dispatch
                            .session
                            .check_turn(connection, &proposal.thread, &proposal.turn)
                            .map_err(|_| Error::Correlation)?;
                        if dispatch.session.binding().capabilities().permissions
                            != ai_domain::Support::Supported
                        {
                            return Err(Error::Unsupported);
                        }
                        let id = RequestId::from_frame(line)?;
                        let w = pool
                            .worker(dispatch.lease.worker)
                            .map_err(|_| Error::Correlation)?;
                        approvals.register_pinned(
                            now,
                            &dispatch.lease,
                            connection,
                            dispatch.session.thread(),
                            w.review.policy_revision,
                            method,
                            id,
                            checked,
                        )?;
                    }
                    (codex::Incoming::ServerRequest(method), Decoded::Approval(proposal)) => {
                        dispatch
                            .session
                            .check_turn(connection, &proposal.thread, &proposal.turn)
                            .map_err(|_| Error::Correlation)?;
                        if dispatch.session.binding().capabilities().permissions
                            != ai_domain::Support::Supported
                        {
                            return Err(Error::Unsupported);
                        }
                        let id = RequestId::from_frame(line)?;
                        let w = pool
                            .worker(dispatch.lease.worker)
                            .map_err(|_| Error::Correlation)?;
                        approvals.register(
                            now,
                            &dispatch.lease,
                            connection,
                            dispatch.session.thread(),
                            w.review.policy_revision,
                            method,
                            id,
                            proposal,
                        )?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::RequestResolved),
                        Decoded::Resolved { thread, request },
                    ) => {
                        if dispatch.session.native_thread() != Some(&thread) {
                            return Err(Error::Correlation);
                        }
                        approvals.resolve(&request)?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TokenUsage),
                        Decoded::TokenUsage {
                            thread,
                            turn,
                            snapshot,
                        },
                    ) => {
                        dispatch
                            .session
                            .check_turn(connection, &thread, &turn)
                            .map_err(|_| Error::Correlation)?;
                        telemetry
                            .accept_tokens(now, snapshot)
                            .map_err(|_| Error::Correlation)?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::RateLimitsUpdated),
                        Decoded::RateLimits(snapshot),
                    ) => {
                        let w = pool
                            .worker(dispatch.lease.worker)
                            .map_err(|_| Error::Correlation)?;
                        telemetry
                            .accept_quota(now, w.review.native_identity, snapshot)
                            .map_err(|_| Error::Correlation)?;
                        *codex_quota = None;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TurnStarted),
                        Decoded::TurnStarted { thread, turn },
                    ) => {
                        if dispatch
                            .pending()
                            .is_some_and(|t| t.operation() == codex::Operation::StartTurn)
                            && dispatch.session.native_thread() == Some(&thread)
                        {
                            stream.notice_turn(turn)?;
                        } else {
                            dispatch
                                .session
                                .check_turn(connection, &thread, &turn)
                                .map_err(|_| Error::Correlation)?;
                            stream.notice_turn(turn)?;
                        }
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TurnCompleted),
                        Decoded::TrackedTerminal {
                            thread,
                            turn,
                            outcome,
                            items,
                        },
                    ) => {
                        if approvals.unresolved() {
                            return Err(Error::Correlation);
                        }
                        stream.finish(&items)?;
                        dispatch.finish_turn(pool, now, connection, &thread, &turn, outcome)?;
                    }
                    (
                        codex::Incoming::Notification(codex::Method::TurnCompleted),
                        Decoded::Terminal {
                            thread,
                            turn,
                            outcome,
                        },
                    ) => {
                        if approvals.unresolved() {
                            return Err(Error::Correlation);
                        }
                        stream.finish(&[])?;
                        dispatch.finish_turn(pool, now, connection, &thread, &turn, outcome)?;
                    }
                    _ => return Err(Error::Correlation),
                }
                Ok(())
            })();
            if let Err(error) = frame {
                cause = Some(error);
                return Err(framing::Error::Consumer);
            }
            Ok(())
        });
        match result {
            Ok(count) => Ok(count),
            Err(error) => {
                if let Some(Error::ProviderInterrupted(fault)) = cause {
                    return Err(self.interrupt_provider(pool, fault));
                }
                self.poison(pool);
                Err(cause.unwrap_or(Error::Frame(error)))
            }
        }
    }

    /// Bind a typed thread operation to this exact lease and live worker.
    /// The plan is latched before I/O, so a failed attempt is not replayable.
    pub(crate) fn prepare_thread(
        &mut self,
        pool: &mut Pool,
        now: u64,
        review: codex::wire_v2::threads::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(codex::Operation, Map<String, Value>), Error> {
        self.prepare_thread_mode(pool, now, review, None, account, negotiated, policy)
    }
    pub(crate) fn prepare_thread_mode(
        &mut self,
        pool: &mut Pool,
        now: u64,
        review: codex::wire_v2::threads::Review,
        write: Option<codex::wire_v2::threads::WriteReview>,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(codex::Operation, Map<String, Value>), Error> {
        self.prepare_thread_options(pool, now, review, write, None, account, negotiated, policy)
    }
    pub(crate) fn prepare_thread_options(
        &mut self,
        pool: &mut Pool,
        now: u64,
        review: codex::wire_v2::threads::Review,
        write: Option<codex::wire_v2::threads::WriteReview>,
        auto: Option<codex::wire_v2::auto_compact::Review>,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(codex::Operation, Map<String, Value>), Error> {
        self.healthy()?;
        self.dispatch
            .check(pool, now, account, negotiated, policy)?;
        if self.thread_plan.is_some()
            || self.verified_thread.is_some()
            || self.pending().is_some()
            || self.phase() != codex::Phase::Ready
            || self.approvals.unresolved()
        {
            return Err(Error::Correlation);
        }
        let worker = pool
            .worker(self.dispatch.lease.worker)
            .map_err(|_| Error::Correlation)?;
        let mut plan = codex::wire_v2::threads::Plan::new(
            review,
            &self.dispatch.lease,
            self.connection(),
            self.dispatch.session.thread(),
            self.dispatch.session.native_thread(),
            worker.review.release,
            worker.review.native_identity,
            policy,
            now,
        )?;
        if let Some(write) = write {
            plan = plan.with_write(write, now)?;
        }
        if let Some(auto) = auto {
            plan = plan.with_auto(auto, now)?;
        }
        let operation = plan.operation();
        let params = plan.params()?;
        self.thread_plan = Some(plan);
        Ok((operation, params))
    }

    /// Check the exact native thread configuration before a new effect.
    /// A transport reconstructed for a new run does not inherit this proof.
    pub(crate) fn verified_native<'a>(
        &'a self,
        pool: &mut Pool,
        now: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<&'a codex::wire_v2::threads::Verified, Error> {
        self.healthy()?;
        self.dispatch
            .check(pool, now, account, negotiated, policy)?;
        let proof = self.verified_thread.as_ref().ok_or(Error::Unsupported)?;
        if !proof.current(
            &self.dispatch.lease,
            self.connection(),
            self.dispatch.session.thread(),
            self.dispatch.session.native_thread(),
            policy,
            now,
        ) {
            return Err(Error::Correlation);
        }
        Ok(proof)
    }
    /// Read-only digest of the current native revision for a local import review.
    pub fn history_import_revision(&self) -> Option<Digest> {
        if self.failed || self.phase() != codex::Phase::ThreadReady || self.terminal().is_some() {
            return None;
        }
        let proof = self.verified_thread.as_ref()?;
        if !proof.resumed() {
            return None;
        }
        use sha2::{Digest as _, Sha256};
        Some(Sha256::digest(proof.items_revision()?.as_bytes()).into())
    }
    /// Explicit import selection before starting the existing pager. No
    /// automatic history copy when a conversation is opened.
    pub(crate) fn enable_history_text(
        &mut self,
        pool: &mut Pool,
        now: u64,
        review: codex::wire_v2::history_text::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<(), Error> {
        if self.history.is_some()
            || self.history_review.is_some()
            || self.pending().is_some()
            || self.phase() != codex::Phase::ThreadReady
            || self.terminal().is_some()
        {
            return Err(Error::Correlation);
        }
        let proof = self.verified_native(pool, now, account, negotiated, policy)?;
        if !proof.resumed() {
            return Err(Error::Unsupported);
        }
        review.check(
            &self.dispatch.lease,
            self.connection(),
            self.dispatch.session.thread(),
            proof,
            now,
        )?;
        self.history_review = Some(review);
        Ok(())
    }
    /// One explicitly requested page at a time; the cursor is owned by the
    /// pager, never an arbitrary IPC string. The first page is read only after
    /// verified resume, and a final read checks the revision again.
    pub(crate) fn prepare_history(
        &mut self,
        pool: &mut Pool,
        now: u64,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
    ) -> Result<Option<(codex::Operation, Map<String, Value>)>, Error> {
        if self.pending().is_some()
            || self.phase() != codex::Phase::ThreadReady
            || self.terminal().is_some()
            || self.approvals.unresolved()
        {
            return Err(Error::Correlation);
        }
        let proof = self.verified_native(pool, now, account, negotiated, policy)?;
        if !proof.resumed() {
            return Err(Error::Unsupported);
        }
        if let Some(review) = &self.history_review {
            review.check(
                &self.dispatch.lease,
                self.connection(),
                self.dispatch.session.thread(),
                proof,
                now,
            )?;
        }
        if self.history.is_none() {
            let mut pager = codex::wire_v2::history::Pager::new(
                proof.wire_id(),
                proof.items_revision().ok_or(Error::Unsupported)?,
            )?;
            if self.history_review.is_some() {
                pager = pager.with_text();
            }
            self.history = Some(pager);
        }
        self.history.as_mut().ok_or(Error::Correlation)?.next()
    }
    pub(crate) fn history_request_deadline(&self) -> u64 {
        self.dispatch.lease.deadline_ms.min(
            self.history_review
                .as_ref()
                .map_or(u64::MAX, |review| review.expires_ms),
        )
    }
    pub fn history(&self) -> Option<&codex::wire_v2::history::Snapshot> {
        self.history.as_ref()?.snapshot()
    }
    /// Only a complete rechecked revision is visible. The host must still
    /// verify the exact local owner/session and commit atomically.
    pub fn history_text(
        &self,
        now: u64,
    ) -> Option<(
        &codex::wire_v2::history_text::Review,
        &codex::wire_v2::history_text::Batch,
    )> {
        if self.failed || self.phase() != codex::Phase::ThreadReady || self.terminal().is_some() {
            return None;
        }
        let review = self.history_review.as_ref()?;
        if now >= review.expires_ms || now >= self.dispatch.lease.deadline_ms {
            return None;
        }
        let snapshot = self.history()?;
        if snapshot.revision() != review.revision {
            return None;
        }
        Some((review, snapshot.text()?))
    }
    pub(crate) fn history_ready(&self) -> bool {
        self.verified_thread
            .as_ref()
            .is_some_and(|p| !p.resumed() || self.history().is_some())
    }
    pub(crate) fn native_bound(&self) -> bool {
        self.dispatch.native_bound()
    }
    pub(crate) fn turn_receipt(&self) -> Option<&super::TurnReceipt> {
        self.dispatch.receipt()
    }
    pub(crate) fn public_text(&self) -> &[codex::wire_v2::events::PublicText] {
        &self.public.items
    }
    pub(crate) fn omitted_public_text(&self) -> usize {
        self.public.omitted_completed
    }
    pub(crate) fn native_turn(&self) -> Option<&codex::NativeTurnRef> {
        self.dispatch.session.native_turn()
    }

    /// Pinned projection for a deliberately narrow set of v2 messages.
    /// No fallback to a permissive decoder for unimplemented messages.
    /// Host must have verified the running release against the source pin.
    pub fn receive_pinned(
        &mut self,
        pool: &mut Pool,
        now: u64,
        connection: &codex::ConnectionId,
        chunk: &[u8],
        decoder: &mut codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        evidence: impl FnMut(EvidenceId) -> Result<(), Error>,
    ) -> Result<usize, Error> {
        if connection != self.connection() {
            return Err(Error::Correlation);
        }
        self.check_pinned_auth(pool, now, decoder, host)?;
        let operation = self.pending().map(codex::Ticket::operation);
        let history_review = self.history_review.clone();
        let plan = self.thread_plan.clone();
        let thread = self.dispatch.session.thread().clone();
        let run = self.dispatch.lease.run.clone();
        let worker = pool
            .worker(self.dispatch.lease.worker)
            .map_err(|_| Error::Correlation)?;
        if decoder.release() != worker.review.release {
            return Err(Error::Unsupported);
        }
        let identity = worker.review.native_identity;
        let result = self.receive(
            pool,
            now,
            connection,
            chunk,
            |incoming, line| {
                if let Some(plan) = &plan {
                    if matches!(incoming, codex::Incoming::Success(_))
                        && operation == Some(plan.operation())
                    {
                        return codex::wire_v2::threads::decode(plan, line, now, host)
                            .map(Decoded::VerifiedThread);
                    }
                }
                if matches!(incoming, codex::Incoming::Success(_)) {
                    if let Some(
                        op @ (codex::Operation::HistoryTurns | codex::Operation::HistoryItems),
                    ) = operation
                    {
                        return match &history_review {
                            Some(review) => {
                                codex::wire_v2::history::decode_text(op, line, review, now, host)
                            }
                            None => codex::wire_v2::history::decode(op, line),
                        }
                        .map(Decoded::History);
                    }
                }
                decoder.decode(
                    incoming, line, operation, &thread, &run, identity, now, host,
                )
            },
            evidence,
        );
        if result.is_err() {
            self.report_auth_fault(pool, now, host);
        }
        result
    }

    /// One exact response; the broker approval is consumed even on error.
    /// No session-wide permissions or policy amendments are encoded.
    pub fn answer_approval(
        &mut self,
        pool: &mut Pool,
        now: u64,
        challenge: &Challenge,
        decision: Decision,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy_revision: Digest,
        policy: &ai_tool_broker::Policy,
        grant: Option<ai_tool_broker::Approval>,
        writer: &mut impl Write,
    ) -> Result<(), Error> {
        self.healthy()?;
        self.dispatch
            .check(pool, now, account, negotiated, policy_revision)?;
        let bytes = self.approvals.answer(
            now,
            challenge,
            policy_revision,
            decision,
            policy,
            grant,
            self.frame_limit,
        )?;
        if writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .is_err()
        {
            self.poison(pool);
            return Err(Error::Closed);
        }
        Ok(())
    }

    /// Pinned path; legacy answer cannot accept a checked native proposal.
    pub(crate) fn answer_approval_pinned(
        &mut self,
        pool: &mut Pool,
        now: u64,
        challenge: &Challenge,
        decision: Decision,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy_revision: Digest,
        policy: &ai_tool_broker::Policy,
        grant: Option<ai_tool_broker::Approval>,
        decoder: &codex::wire_v2::Decoder,
        host: &mut impl codex::wire_v2::Host,
        writer: &mut impl Write,
    ) -> Result<(), Error> {
        self.check_pinned_auth(pool, now, decoder, host)?;
        self.dispatch
            .check(pool, now, account, negotiated, policy_revision)?;
        if challenge.pinned().is_none() || self.approvals.pending() != Some(challenge) {
            return Err(Error::Correlation);
        }
        if decision == Decision::AcceptOnce {
            host.revalidate_approval(challenge, now)?;
        }
        if decision == Decision::AcceptOnce
            && challenge
                .pinned()
                .is_some_and(|c| c.method() == codex::Method::FileApproval)
            && !self
                .verified_thread
                .as_ref()
                .is_some_and(|proof| proof.write_current(now))
        {
            return Err(Error::Unsupported);
        }
        let bytes = self.approvals.answer_reviewed(
            now,
            challenge,
            policy_revision,
            decision,
            policy,
            grant,
            self.frame_limit,
            true,
        )?;
        if writer
            .write_all(&bytes)
            .and_then(|_| writer.flush())
            .is_err()
        {
            self.poison(pool);
            return Err(Error::Closed);
        }
        Ok(())
    }

    /// EOF or reader failure is loss of the live connection, never success,
    /// even when the last frame had a newline or the turn had a terminal.
    /// The supervisor must reconcile the physical worker and its effects.
    pub fn disconnected(&mut self, pool: &mut Pool, now: u64) -> Result<(), Error> {
        self.healthy()?;
        self.dispatch.active(pool, now)?;
        let result = self.decoder.finish();
        self.poison(pool);
        match result {
            Ok(()) => Err(Error::Closed),
            Err(error) => Err(Error::Frame(error)),
        }
    }

    /// Return the reusable protocol session only with no buffered bytes and
    /// independently verified terminal/idle evidence. No implicit checkpoint.
    /// A pinned transport must have completed its exact turn, proof and
    /// any resumed history hydration before it may be parked. Checkpoint
    /// commit is separate and still required by Book.
    pub(crate) fn parkable(
        &self,
        now: u64,
        checkpoint: &crate::lifecycle::sessions::Checkpoint,
        observation: &Observation,
    ) -> Result<(), Error> {
        self.healthy()?;
        let proof = self.verified_thread.as_ref().ok_or(Error::Unsupported)?;
        if self.thread_plan.is_some()
            || !self.history_ready()
            || self.approvals.unresolved()
            || self.decoder.pending_bytes() != 0
            || self.pending().is_some()
            || self.phase() != codex::Phase::ThreadReady
            || self.terminal().is_none()
            || checkpoint.pending != self.dispatch.pending
            || checkpoint.terminal_evidence != observation.evidence
            || observation.worker != self.dispatch.lease.worker
            || !proof.current(
                &self.dispatch.lease,
                self.connection(),
                self.dispatch.session.thread(),
                self.dispatch.session.native_thread(),
                checkpoint.pending.segment.policy_revision,
                now,
            )
        {
            return Err(Error::Correlation);
        }
        Ok(())
    }

    pub fn finish(
        mut self,
        pool: &mut Pool,
        now: u64,
        observation: Observation,
    ) -> Result<codex::Session, Error> {
        self.healthy()?;
        self.dispatch.active(pool, now)?;
        if self.approvals.unresolved() {
            self.poison(pool);
            return Err(Error::Correlation);
        }
        if self.decoder.pending_bytes() != 0 {
            self.poison(pool);
            return Err(Error::Frame(framing::Error::Truncated));
        }
        self.dispatch
            .finish(pool, now, observation)
            .map_err(Into::into)
    }
}

/// A bounded encoder buffer. Never send a partial oversized JSON object.
struct Limited {
    data: Vec<u8>,
    limit: usize,
}
impl Limited {
    fn new(limit: usize) -> Self {
        Self {
            data: Vec::new(),
            limit,
        }
    }
}
impl Write for Limited {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if self
            .data
            .len()
            .checked_add(bytes.len())
            .is_none_or(|n| n > self.limit)
        {
            return Err(std::io::Error::other("frame limit"));
        }
        self.data.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod public_buffer_tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_domain::MessageId;
    use codex::wire_v2::events::{Event, Key, Kind, PublicText, Stage};
    fn text(key: Key, complete: bool, body: &str) -> PublicText {
        PublicText {
            key,
            id: MessageId::parse("m").unwrap(),
            complete,
            body: body.into(),
        }
    }
    #[test]
    fn replacement_and_withholding_never_append_or_keep_unreviewed_preview() {
        let key = Key::new("item").unwrap();
        let delta = Event::Delta {
            key,
            kind: Kind::AgentMessage,
            evidence: None,
        };
        let final_event = Event::Lifecycle {
            key,
            kind: Kind::AgentMessage,
            stage: Stage::Completed,
            evidence: None,
        };
        let mut b = PublicBuffer::default();
        b.apply(&delta, Some(text(key, false, "Ho"))).unwrap();
        b.apply(&delta, Some(text(key, false, "Hola"))).unwrap();
        assert_eq!(b.items.len(), 1);
        assert_eq!(b.items[0].body(), "Hola");
        assert_eq!(b.bytes, 4);
        b.apply(&final_event, None).unwrap();
        assert!(b.items.is_empty());
        assert_eq!(b.bytes, 0);
        assert_eq!(b.omitted_completed, 1);
    }
    #[test]
    fn completed_text_is_immutable_and_only_agent_events_are_accepted() {
        let key = Key::new("item").unwrap();
        let mut b = PublicBuffer::default();
        let end = Event::Lifecycle {
            key,
            kind: Kind::AgentMessage,
            stage: Stage::Completed,
            evidence: None,
        };
        let private = Event::Delta {
            key,
            kind: Kind::Reasoning,
            evidence: None,
        };
        assert_eq!(b.apply(&private, None), Err(Error::Correlation));
        assert_eq!(
            b.apply(&end, Some(text(key, false, "x"))),
            Err(Error::Correlation)
        );
        b.apply(&end, Some(text(key, true, "final"))).unwrap();
        assert_eq!(b.apply(&end, None), Err(Error::Correlation));
        assert_eq!(b.items[0].body(), "final");
    }
}
