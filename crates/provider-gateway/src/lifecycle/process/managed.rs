//! Principal-side owner of one admitted Codex run. This deliberately
//! exposes typed operations, not the physical process, mutable transport,
//! journal authority, arbitrary JSON-RPC or alternate model/account.
use super::{admission::ReadyProcess, DirectExit, Error as ProcessError, Process, ReadProgress};
use crate::{codex::{self, profile_journal::{AnchorStore, Journal, Error as JournalError},
    wire_v2::{self, journal_host::{Authority, JournalHost}}},
    AccountSnapshot, Negotiated};
use crate::lifecycle::{Lease, Pool, State, WorkerId,
    dispatch::{CodexDispatch, NativeLink, Error as DispatchError,
        transport::{Transport, Error as WireError, approval::{Challenge, Decision}}},
    sessions::{Book, Segment}};
use ai_domain::EvidenceId;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Process(ProcessError), Journal(JournalError), Dispatch(DispatchError), Wire(WireError), State }
impl From<ProcessError> for Error { fn from(e: ProcessError) -> Self { Self::Process(e) } }
impl From<JournalError> for Error { fn from(e: JournalError) -> Self { Self::Journal(e) } }
impl From<DispatchError> for Error { fn from(e: DispatchError) -> Self { Self::Dispatch(e) } }
impl From<WireError> for Error { fn from(e: WireError) -> Self { Self::Wire(e) } }

/// Failure keeps ownership of the exact child. It is not a new dispatch
/// permit; the caller must retire/reconcile its existing durable hold.
pub struct Rejected { pub error: Error, process: Process }
impl Rejected {
    pub fn worker(&self) -> WorkerId { self.process.worker() }
    pub fn into_retirement(self) -> Process { self.process }
}

pub struct ActiveRun<'a, A: Authority, S: AnchorStore> {
    process: Option<Process>,
    transport: Transport,
    pool: &'a mut Pool,
    book: &'a mut Book,
    host: JournalHost<'a, A, S>,
    account: AccountSnapshot,
    negotiated: Negotiated,
    segment: Segment,
    lease: Lease,
}
impl<'a, A: Authority, S: AnchorStore> ActiveRun<'a, A, S> {
    /// Compose the existing bootstrap result with Book, Pool and the
    /// protected journal. No further effect is authorized by attachment.
    pub fn attach(ready: ReadyProcess, pool: &'a mut Pool, book: &'a mut Book,
        journal: &'a mut Journal, store: &'a mut S, authority: &'a mut A,
        account: AccountSnapshot, negotiated: Negotiated, link: Option<&NativeLink>,
        now: u64, frame_limit: usize,
    ) -> Result<Self, Rejected> {
        let ReadyProcess { mut process, lease, session, generation, segment } = ready;
        let result = (|| {
            if process.worker() != lease.worker || process.connection.as_ref() != Some(session.connection())
                || process.closed || process.interrupted_io || session.phase() != codex::Phase::Ready
                || session.thread() != &segment.thread {
                return Err(Error::State);
            }
            #[cfg(any(target_os = "linux", windows))]
            if !process.has_pre_exec_gate() { return Err(Error::State); }
            #[cfg(not(any(target_os = "linux", windows)))]
            return Err(Error::State);
            #[cfg(any(target_os = "linux", windows))]
            {
                let host = JournalHost::attach(journal, store, authority, generation,
                    segment.clone(), lease.clone(), session.connection().clone(), now)?;
                let dispatch = CodexDispatch::open(pool, book, now, lease.clone(), session,
                    link, &account, &negotiated, segment.policy_revision)?;
                let transport = Transport::new(dispatch, frame_limit)?;
                Ok((host, transport))
            }
        })();
        match result {
            Ok((host, transport)) => Ok(Self { process: Some(process), transport, pool, book,
                host, account, negotiated, segment, lease }),
            Err(error) => {
                let _ = pool.disconnect(now, lease.worker);
                let _ = process.emergency_stop(lease.worker);
                Err(Rejected { error, process })
            }
        }
    }

    pub fn worker(&self) -> WorkerId { self.lease.worker }
    pub fn lease(&self) -> &Lease { &self.lease }
    pub fn segment(&self) -> &Segment { &self.segment }
    pub fn phase(&self) -> codex::Phase { self.transport.phase() }
    pub fn terminal(&self) -> Option<codex::Outcome> { self.transport.terminal() }
    pub fn approval(&self) -> Option<&Challenge> { self.transport.approval() }
    pub fn telemetry(&self) -> &crate::telemetry::Ledger { self.transport.telemetry() }
    pub fn quota(&self, now: u64) -> Option<&wire_v2::quota::Snapshot> { self.transport.codex_quota(now) }
    pub fn history(&self) -> Option<&wire_v2::history::Snapshot> { self.transport.history() }
    pub fn authentication_fault(&self) -> Option<wire_v2::auth_events::Fault> { self.transport.authentication_fault() }
    pub fn authentication_fence_reported(&self) -> Option<bool> { self.transport.authentication_fence_reported() }

    pub async fn open_thread(&mut self, review: wire_v2::threads::Review,
        decoder: &wire_v2::Decoder, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.open_thread_pinned(self.pool,
            &mut self.transport, review, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    /// Native IDs are opaque and the mapping must have been independently
    /// reviewed by the principal. Require the current pinned thread proof.
    pub fn bind_native(&mut self, now: u64, link: NativeLink,
        decoder: &wire_v2::Decoder) -> Result<(), Error> {
        self.process.as_mut().ok_or(Error::State)?.revalidate_pinned_auth(self.pool,
            &mut self.transport, now, decoder, &mut self.host)?;
        let proof = self.transport.verified_native(self.pool, now, &self.account,
            &self.negotiated, self.segment.policy_revision)?;
        if proof.native() != &link.protocol { return Err(Error::State); }
        self.transport.bind_native(self.pool, self.book, now, link, &self.account,
            &self.negotiated, self.segment.policy_revision)?;
        Ok(())
    }

    pub async fn send_text(&mut self, text: &str, decoder: &wire_v2::Decoder,
        timeout_ms: u64, clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.send_text_pinned(self.pool,
            &mut self.transport, text, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn poll(&mut self, decoder: &mut wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64, evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<ReadProgress, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.poll_pinned(self.pool,
            &mut self.transport, timeout_ms, clock, decoder, &mut self.host, evidence).await?)
    }

    pub async fn read_quota(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.read_quota_pinned(self.pool,
            &mut self.transport, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn read_history_page(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<Option<codex::Ticket>, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.read_history_page_pinned(self.pool,
            &mut self.transport, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn interrupt(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.interrupt_pinned(self.pool,
            &mut self.transport, decoder, &mut self.host, &self.account, &self.negotiated,
            self.segment.policy_revision, timeout_ms, clock).await?)
    }

    pub async fn answer_approval(&mut self, challenge: &Challenge, decision: Decision,
        policy: &ai_tool_broker::Policy, grant: Option<ai_tool_broker::Approval>,
        decoder: &wire_v2::Decoder, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.answer_approval_pinned(self.pool,
            &mut self.transport, challenge, decision, &self.account, &self.negotiated,
            self.segment.policy_revision, policy, grant, decoder, &mut self.host, timeout_ms, clock).await?)
    }

    /// Signal and reap with independent physical exit evidence. On error
    /// retain the process for a subsequent explicitly reviewed stop.
    /// The durable hold is NOT released and effects remain uncertain.
    pub async fn stop(&mut self, mut clock: impl FnMut() -> u64,
        review: impl FnOnce(&super::ExitScope, DirectExit, u64) -> Result<super::ExitReview, ProcessError>,
    ) -> Result<DirectExit, Error> {
        let now = clock();
        self.pool.advance(now).map_err(ProcessError::from)?;
        let worker = self.lease.worker;
        let stop = match &self.pool.worker(worker).map_err(ProcessError::from)?.state {
            State::Stopping(stop) => *stop,
            _ => self.pool.stop(now, worker).map_err(ProcessError::from)?,
        };
        let direct = self.process.as_mut().ok_or(Error::State)?
            .stop_reviewed(self.pool, stop, clock, review).await?;
        self.process.take();
        Ok(direct)
    }
}
impl<A: Authority, S: AnchorStore> Drop for ActiveRun<'_, A, S> {
    fn drop(&mut self) {
        if let Some(process) = &mut self.process {
            // Cancellation/drop is not a clean terminal. Preserve the
            // journal hold; quarantine the exact worker and signal it.
            let now = self.pool.now;
            let _ = self.pool.disconnect(now, self.lease.worker);
            let _ = process.emergency_stop(self.lease.worker);
        }
    }
}
