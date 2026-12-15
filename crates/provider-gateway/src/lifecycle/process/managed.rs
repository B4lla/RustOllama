//! Principal-side owner of one admitted Codex run. This deliberately
//! exposes typed operations, not the physical process, mutable transport,
//! journal authority, arbitrary JSON-RPC or alternate model/account.
use super::{admission::ReadyProcess, DirectExit, Error as ProcessError, Process, ReadProgress};
use crate::{codex::{self, profile_journal::{AnchorStore, Journal, Error as JournalError},
    wire_v2::{self, journal_host::{Authority, JournalHost}}},
    AccountSnapshot, Negotiated};
use crate::lifecycle::{AccessReview, Digest, Lease, Observation, Pool, State, WorkerId,
    dispatch::{CodexDispatch, NativeLink, Error as DispatchError,
        transport::{Transport, Error as WireError, approval::{Challenge, Decision}}},
    sessions::{Book, Checkpoint, ResumeReview, Segment}};
use ai_domain::{EvidenceId, RunId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error { Process(ProcessError), Journal(JournalError), Dispatch(DispatchError), Wire(WireError), Retirement(super::retirement::Failure), State }
impl From<ProcessError> for Error { fn from(e: ProcessError) -> Self { Self::Process(e) } }
impl From<JournalError> for Error { fn from(e: JournalError) -> Self { Self::Journal(e) } }
impl From<DispatchError> for Error { fn from(e: DispatchError) -> Self { Self::Dispatch(e) } }
impl From<WireError> for Error { fn from(e: WireError) -> Self { Self::Wire(e) } }
impl From<super::retirement::Failure> for Error { fn from(e: super::retirement::Failure) -> Self { Self::Retirement(e) } }

/// Failure keeps ownership of the exact child. It is not a new dispatch
/// permit; the caller must retire/reconcile its existing durable hold.
pub struct Rejected { pub error: Error, process: Process }
impl Rejected {
    pub fn worker(&self) -> WorkerId { self.process.worker() }
    pub fn into_retirement(self) -> super::retirement::RetiringProcess {
        super::retirement::RetiringProcess::new(self.process)
    }
}

/// Metadata-only owner status. A terminated process is not proof of
/// release; a terminal provider turn is not proof of checkpointing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerStatus { Active, Retained, RetirementRequired, ReconciliationRequired, Closed }

fn owner_status(physical: bool, released: bool, active: bool, retained: bool) -> OwnerStatus {
    if !physical {
        return if released { OwnerStatus::Closed } else { OwnerStatus::ReconciliationRequired };
    }
    match (active, retained) {
        (true, false) => OwnerStatus::Active,
        (false, true) => OwnerStatus::Retained,
        _ => OwnerStatus::RetirementRequired,
    }
}

/// Keep long-lived journal borrows out of the temporary dispatch setup.
/// On rejection, return only the retirement capability for the exact
/// physical owner and never quarantine a caller-supplied different lease.
fn reject(mut process: Process, pool: &mut Pool, now: u64, error: Error) -> Rejected {
    let owned = process.worker();
    if pool.worker(owned).is_ok_and(|w| w.last_run == process.start.run) {
        let _ = pool.disconnect(now, owned);
    }
    let _ = process.emergency_stop(owned);
    Rejected { error, process }
}

pub struct ActiveRun<'a, A: Authority, S: AnchorStore> {
    process: Option<Process>,
    transport: Option<Transport>,
    pool: &'a mut Pool,
    book: &'a mut Book,
    host: JournalHost<'a, A, S>,
    account: AccountSnapshot,
    negotiated: Negotiated,
    segment: Segment,
    lease: Lease,
    release_published: bool,
}
impl<'a, A: Authority, S: AnchorStore> ActiveRun<'a, A, S> {
    /// Compose the existing bootstrap result with Book, Pool and the
    /// protected journal. No further effect is authorized by attachment.
    pub fn attach(ready: ReadyProcess, pool: &'a mut Pool, book: &'a mut Book,
        journal: &'a mut Journal, store: &'a mut S, authority: &'a mut A,
        account: AccountSnapshot, negotiated: Negotiated, link: Option<&NativeLink>,
        now: u64, frame_limit: usize,
    ) -> Result<Self, Rejected> {
        let ReadyProcess { process, lease, session, generation, segment } = ready;
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (book, journal, store, authority, account, negotiated, link, frame_limit,
                lease, session, generation, segment);
            Err(reject(process, pool, now, Error::State))
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            if process.broker_check(now, &lease.run, &segment.thread, segment.policy_revision).is_err()
                || pool.views().iter().any(|w| w.surface == crate::lifecycle::Surface::CodexAppServer
                && w.worker != process.worker())
                || process.worker() != lease.worker || process.connection.as_ref() != Some(session.connection())
                || process.closed || process.interrupted_io || session.phase() != codex::Phase::Ready
                || session.thread() != &segment.thread || !process.has_pre_exec_gate() {
                return Err(reject(process, pool, now, Error::State));
            }
            let host = match JournalHost::attach(journal, store, authority, generation,
                segment.clone(), lease.clone(), session.connection().clone(), now) {
                Ok(host) => host,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            let dispatch = match CodexDispatch::open(pool, book, now, lease.clone(), session,
                link, &account, &negotiated, segment.policy_revision) {
                Ok(dispatch) => dispatch,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            let transport = match Transport::new(dispatch, frame_limit) {
                Ok(transport) => transport,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            Ok(Self { process: Some(process), transport: Some(transport), pool, book,
                host, account, negotiated, segment, lease, release_published: false })
        }
    }

    pub fn worker(&self) -> WorkerId { self.lease.worker }
    pub fn lease(&self) -> &Lease { &self.lease }
    pub fn segment(&self) -> &Segment { &self.segment }
    pub fn phase(&self) -> Option<codex::Phase> { self.transport.as_ref().map(Transport::phase) }
    pub fn terminal(&self) -> Option<codex::Outcome> { self.transport.as_ref()?.terminal() }
    pub fn pending(&self) -> bool { self.transport.as_ref().is_some_and(|t| t.pending().is_some()) }
    pub fn approvals_unresolved(&self) -> bool {
        self.transport.as_ref().is_some_and(Transport::approval_unresolved)
    }
    /// Exact native mapping proof; only opaque ID and verified evidence
    /// leave the transport, never its raw provider ID or configuration.
    pub fn native_proof(&mut self, now: u64, decoder: &wire_v2::Decoder)
        -> Result<(codex::NativeThreadRef, EvidenceId), Error> {
        self.process.as_mut().ok_or(Error::State)?.revalidate_pinned_auth(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, now, decoder, &mut self.host)?;
        let proof = self.transport.as_ref().ok_or(Error::State)?.verified_native(self.pool, now,
            &self.account, &self.negotiated, self.segment.policy_revision)?;
        Ok((proof.native().clone(), proof.evidence().clone()))
    }
    /// The ordinary projected path already owns a verified thread/start
    /// response and the exact running worker. Derive the local mapping
    /// directly from these facts instead of requesting a second mapping
    /// from the caller. The initial checkpoint is only a provisional
    /// local binding stamp, never a completed provider checkpoint.
    pub(crate) fn initial_projected_link(&mut self,now:u64,decoder:&wire_v2::Decoder)
        ->Result<Option<NativeLink>,Error>{
        let (protocol,evidence)=self.native_proof(now,decoder)?;
        let Some(native)=self.host.projected_digest(&protocol)? else{return Ok(None);};
        let w=self.pool.worker(self.lease.worker).map_err(|_|Error::State)?;
        if w.thread!=self.segment.thread||w.last_run!=self.lease.run
            ||self.book.native_ref(self.segment.thread.id()).is_some()
            ||self.terminal().is_some(){return Err(Error::State);}
        use sha2::{Digest as _,Sha256};
        let mut h=Sha256::new();
        h.update(b"rust-ai/codex-initial-mapping/v1");
        for field in [native.as_slice(),self.segment.history.as_slice(),w.review.profile_root.as_slice(),
            w.review.native_identity.as_slice(),self.lease.run.as_str().as_bytes(),
            evidence.as_str().as_bytes()]{
            h.update((field.len() as u64).to_le_bytes());h.update(field);
        }
        let mapping=crate::lifecycle::sessions::NativeRef{
            thread:self.segment.thread.id().clone(),native,profile:w.review.profile_root,
            identity:w.review.native_identity,checkpoint:h.finalize().into(),
            history:self.segment.history,evidence};
        Ok(Some(NativeLink{protocol,mapping}))
    }
    #[cfg(any(target_os="linux",windows))]
    pub(crate) fn completion_context(&self)->Result<super::turn_driver::CompletionContext,Error>{
        let fact=self.transport.as_ref().and_then(Transport::terminal_fact).ok_or(Error::State)?.clone();
        let pending=self.book.pending_run(self.segment.thread.id()).ok_or(Error::State)?.clone();
        let mapping=self.book.native_ref(self.segment.thread.id()).ok_or(Error::State)?.clone();
        let worker=self.pool.worker(self.lease.worker).map_err(|_|Error::State)?;
        if fact.lease()!=&self.lease||pending.worker!=self.lease.worker||pending.run!=self.lease.run
            ||pending.segment!=self.segment||worker.thread!=self.segment.thread
            ||worker.uncertain||!matches!(&worker.state,State::Running(l) if l==&self.lease)
            ||mapping.profile!=worker.review.profile_root||mapping.identity!=worker.review.native_identity
            ||mapping.history!=self.segment.history{return Err(Error::State);}
        Ok(super::turn_driver::CompletionContext{fact,pending,mapping,
            previous:Observation{worker:self.lease.worker,release:worker.review.release,
                profile_root:worker.review.profile_root,native_identity:worker.review.native_identity,
                policy_revision:worker.review.policy_revision,sequence:worker.last_sequence,
                evidence:worker.last_evidence.clone().ok_or(Error::State)?}})
    }
    pub fn history_ready(&self) -> bool { self.transport.as_ref().is_some_and(Transport::history_ready) }

    /// User approval waits must be cancellable by the actual broker stop
    /// signal as well as by the application timeout.
    pub(crate) async fn wait_brokered<F: std::future::Future>(&mut self, future: F)
        -> Result<F::Output, Error> {
        let process = self.process.as_mut().ok_or(Error::State)?;
        match &mut process.broker_permit {
            Some(permit) => permit.observe(future).await.map_err(|_| Error::State),
            None => Err(Error::State),
        }
    }

    pub fn approval(&self) -> Option<&Challenge> { self.transport.as_ref()?.approval() }
    pub fn telemetry(&self) -> Option<&crate::telemetry::Ledger> { self.transport.as_ref().map(Transport::telemetry) }
    pub fn quota(&self, now: u64) -> Option<&wire_v2::quota::Snapshot> { self.transport.as_ref()?.codex_quota(now) }
    pub fn history(&self) -> Option<&wire_v2::history::Snapshot> { self.transport.as_ref()?.history() }
    pub fn authentication_fault(&self) -> Option<wire_v2::auth_events::Fault> { self.transport.as_ref()?.authentication_fault() }
    pub fn authentication_fence_reported(&self) -> Option<bool> { self.transport.as_ref()?.authentication_fence_reported() }
    pub fn status(&self) -> OwnerStatus {
        let worker = self.pool.worker(self.lease.worker).ok();
        let process_healthy = self.process.as_ref().is_some_and(|p| !p.closed && !p.interrupted_io
            && p.broker_permit.as_ref().is_none_or(|permit| !permit.stop_requested()));
        let active = process_healthy && self.transport.as_ref().is_some_and(|t| !t.failed())
            && self.host.phase() == wire_v2::journal_host::Phase::Active
            && worker.is_some_and(|w| !w.uncertain
                && matches!(&w.state, State::Running(lease) if lease == &self.lease));
        let retained = process_healthy && self.transport.is_none()
            && self.process.as_ref().is_some_and(Process::is_parked)
            && self.host.phase() == wire_v2::journal_host::Phase::Retained
            && worker.is_some_and(|w| !w.uncertain && w.last_run == self.lease.run
                && matches!(&w.state, State::Idle { .. }));
        owner_status(self.process.is_some(), self.release_published, active, retained)
    }
    pub fn retained(&self) -> bool { self.status() == OwnerStatus::Retained }

    pub async fn open_thread(&mut self, review: wire_v2::threads::Review,
        decoder: &wire_v2::Decoder, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.open_thread_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, review, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    /// Native IDs are opaque and the mapping must have been independently
    /// reviewed by the principal. Require the current pinned thread proof.
    pub fn bind_native(&mut self, now: u64, link: NativeLink,
        decoder: &wire_v2::Decoder) -> Result<(), Error> {
        self.process.as_mut().ok_or(Error::State)?.revalidate_pinned_auth(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, now, decoder, &mut self.host)?;
        let proof = self.transport.as_ref().ok_or(Error::State)?.verified_native(self.pool, now, &self.account,
            &self.negotiated, self.segment.policy_revision)?;
        if proof.native() != &link.protocol { return Err(Error::State); }
        self.host.validate_native_mapping(&link.protocol,link.mapping.native)?;
        self.transport.as_mut().ok_or(Error::State)?.bind_native(self.pool, self.book, now, link, &self.account,
            &self.negotiated, self.segment.policy_revision)?;
        Ok(())
    }

    pub async fn send_text(&mut self, text: &str, decoder: &wire_v2::Decoder,
        timeout_ms: u64, clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.send_text_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, text, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn poll(&mut self, decoder: &mut wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64, evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<ReadProgress, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.poll_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, timeout_ms, clock, decoder, &mut self.host, evidence).await?)
    }

    /// Explicit local-chat capture. Never forwarded to remote receipts.
    pub(crate) fn enable_chat_capture(&mut self) -> Result<(), Error> {
        self.host.enable_chat_capture()?;
        Ok(())
    }
    pub(crate) async fn poll_chat(&mut self, decoder: &mut wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64, mut evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<Vec<wire_v2::chat_stream::Update>, Error> {
        let mut accepted = Vec::new();
        let result = self.poll(decoder, timeout_ms, clock, |e| {
            evidence(e.clone())?;
            accepted.push(e);
            Ok(())
        }).await;
        if let Err(error) = result {
            self.host.discard_chat();
            return Err(error);
        }
        match self.host.commit_chat_batch(&accepted) {
            Ok(updates) => Ok(updates),
            Err(error) => {
                self.host.discard_chat();
                let _ = self.pool.disconnect(self.pool.now, self.lease.worker);
                if let Some(process) = &mut self.process { let _ = process.emergency_stop(self.lease.worker); }
                Err(error.into())
            }
        }
    }
    pub(crate) fn take_chat_messages(&mut self) -> Result<Vec<String>, Error> {
        if self.terminal().is_none() || self.pending() || self.approvals_unresolved() {
            return Err(Error::State);
        }
        Ok(self.host.take_chat_messages()?)
    }

    pub(crate) fn bind_transcript(&mut self,digest:Digest)->Result<(),Error>{
        if self.terminal().is_none()||self.pending()||self.approvals_unresolved(){return Err(Error::State);}
        Ok(self.host.bind_transcript(digest)?)
    }

    pub async fn read_quota(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.read_quota_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn read_history_page(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<Option<codex::Ticket>, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.read_history_page_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn interrupt(&mut self, decoder: &wire_v2::Decoder, timeout_ms: u64,
        clock: impl FnMut() -> u64) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.interrupt_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, decoder, &mut self.host, &self.account, &self.negotiated,
            self.segment.policy_revision, timeout_ms, clock).await?)
    }

    pub async fn answer_approval(&mut self, challenge: &Challenge, decision: Decision,
        policy: &ai_tool_broker::Policy, grant: Option<ai_tool_broker::Approval>,
        decoder: &wire_v2::Decoder, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.answer_approval_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, challenge, decision, &self.account, &self.negotiated,
            self.segment.policy_revision, policy, grant, decoder, &mut self.host, timeout_ms, clock).await?)
    }

    /// Typed configuration of native-owned automatic compaction at open.
    pub async fn open_thread_auto(&mut self, review: wire_v2::threads::Review,
        write: Option<wire_v2::threads::WriteReview>, auto: wire_v2::auto_compact::Review,
        decoder: &wire_v2::Decoder, timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.open_thread_auto_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, review, write, auto,
            &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn open_write_thread(&mut self, review: wire_v2::threads::Review,
        write: wire_v2::threads::WriteReview, decoder: &wire_v2::Decoder,
        timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.open_write_thread_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, review, write,
            &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub async fn send_text_auto(&mut self, text: &str, decoder: &wire_v2::Decoder,
        timeout_ms: u64, clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.send_text_auto_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, text,
            &self.account, &self.negotiated, self.segment.policy_revision,
            decoder, &mut self.host, timeout_ms, clock).await?)
    }

    pub fn enable_history_text(&mut self, now: u64, review: wire_v2::history_text::Review,
        decoder: &wire_v2::Decoder) -> Result<(), Error> {
        Ok(self.process.as_mut().ok_or(Error::State)?.enable_history_text_pinned(self.pool,
            self.transport.as_mut().ok_or(Error::State)?, now, review,
            &self.account, &self.negotiated, self.segment.policy_revision, decoder, &mut self.host)?)
    }

    pub fn history_text(&self, now: u64) -> Option<(&wire_v2::history_text::Review, &wire_v2::history_text::Batch)> {
        self.transport.as_ref()?.history_text(now)
    }

    /// Consume the dispatch exactly once and publish its durable retained
    /// checkpoint before exposing the retained state. Failure keeps the
    /// physical owner for retirement; no transport is reconstructed.
    pub fn park(&mut self, now: u64, observation: Observation, checkpoint: Checkpoint,
        decoder: &wire_v2::Decoder) -> Result<&Segment, Error> {
        let process = self.process.as_mut().ok_or(Error::State)?;
        let transport = self.transport.take().ok_or(Error::State)?;
        match process.park_pinned(self.pool, self.book, now, transport, observation,
            checkpoint, decoder, &mut self.host) {
            Ok(segment) => { self.segment = segment; Ok(&self.segment) }
            Err(error) => {
                let _ = self.pool.disconnect(now, self.lease.worker);
                let _ = process.emergency_stop(self.lease.worker);
                Err(error.into())
            }
        }
    }

    /// Explicit successor on the same retained process and same binding.
    /// No old transport, approval or usage state is copied to the new run.
    pub fn resume(&mut self, now: u64, run: RunId, access: AccessReview, resume: ResumeReview,
        account: AccountSnapshot, negotiated: Negotiated, frame_limit: usize,
        decoder: &wire_v2::Decoder,
        review: impl FnOnce(&super::reuse::Retention, &Lease) -> Result<super::reuse::Review, ProcessError>,
    ) -> Result<(), Error> {
        // A broker permit belongs to one turn, not a retained session.
        // Close/reopen rather than reusing the previous grant for a successor.
        if self.process.as_ref().is_some_and(|p| p.broker_permit.is_some())
            || !self.retained() || resume.segment != self.segment || account.key != self.account.key {
            return Err(Error::State);
        }
        let transport = self.process.as_mut().ok_or(Error::State)?.resume_retained(
            self.pool, self.book, now, run, access, resume, &account, &negotiated,
            frame_limit, decoder, &mut self.host, review)?;
        self.lease = transport.lease().clone();
        self.account = account;
        self.negotiated = negotiated;
        self.transport = Some(transport);
        Ok(())
    }

    /// Admit a separate, explicitly approved manual maintenance run on
    /// the exact retained child. Stage metadata until the independent
    /// review is obtained, then install the successor before physical I/O
    /// so cancellation cannot lose its identity or restore the old run.
    pub async fn compact_manual(&mut self, gate: &mut crate::compaction::Gate,
        run: RunId, access: AccessReview, resume: ResumeReview,
        account: AccountSnapshot, negotiated: Negotiated, decoder: &wire_v2::Decoder,
        timeout_ms: u64, mut clock: impl FnMut() -> u64,
        review: impl FnOnce(&super::reuse::Retention, &Lease)
            -> Result<(super::reuse::Review, crate::compaction::Live, crate::compaction::Review), ProcessError>,
    ) -> Result<crate::compaction::Event, Error>
        where A: super::compact::Host
    {
        let now = clock();
        // A broker permit belongs to one turn, not a retained session.
        // Close/reopen rather than reusing the previous grant for a successor.
        if self.process.as_ref().is_some_and(|p| p.broker_permit.is_some())
            || !self.retained() || resume.segment != self.segment || account.key != self.account.key {
            return Err(Error::State);
        }
        self.pool.advance(now).map_err(ProcessError::from)?;
        let process = self.process.as_mut().ok_or(Error::State)?;
        process.check_group()?;
        let parked = process.parked.as_ref().ok_or(Error::State)?;
        let retention = parked.retention();
        if process.closed || process.interrupted_io
            || process.connection.as_ref() != Some(parked.session.connection())
            || access.surface != crate::lifecycle::Surface::CodexAppServer
            || access.binding != *retention.segment.thread.binding()
            || access.release != parked.terminal.release || access.profile_root != parked.terminal.profile_root
            || access.native_identity != parked.terminal.native_identity
            || access.policy_revision != retention.segment.policy_revision
            || resume.native != parked.mapping
            || resume.evidence == access.evidence || resume.evidence == retention.terminal
            || resume.evidence == retention.checkpoint_evidence {
            return Err(Error::State);
        }
        self.host.verify_retained(&retention)?;
        let mut pool = self.pool.stage();
        let mut book = self.book.stage();
        let admission = book.admit(&mut pool, now, &retention.segment, run,
            access.clone(), &account, &negotiated, Some(resume), true).map_err(ProcessError::from)?;
        let crate::lifecycle::Admission::Reuse(lease) = admission else { return Err(Error::State); };
        if !retention.matches_successor(&lease) { return Err(Error::State); }
        let (reuse, live, approval) = review(&retention, &lease)?;
        let now = clock();
        parked.check(now, &lease, &reuse)?;
        if reuse.observation.evidence == access.evidence || live.lease != lease
            || !approval.confirmed || approval.plan.action != Some(crate::compaction::Action::Compact)
            || approval.plan.trigger != crate::compaction::Trigger::Manual
            || now >= approval.expires_ms {
            return Err(Error::State);
        }
        // Never restore these snapshots after a potentially ambiguous
        // journal transition or partial maintenance write.
        *self.pool = pool;
        *self.book = book;
        self.lease = lease.clone();
        self.account = account;
        self.negotiated = negotiated;
        let observed = reuse.observation.clone();
        match process.compact_pinned(self.pool, self.book, gate, lease.clone(), reuse, live,
            approval, &self.account, &self.negotiated, decoder, &mut self.host, timeout_ms, &mut clock).await {
            Ok((segment, event)) => {
                self.segment = segment;
                Ok(event)
            }
            Err(error) => {
                let now = clock();
                let _ = self.host.reject_successor(&retention, &lease, &observed, now);
                process.discard_parked(self.pool, &lease);
                Err(error.into())
            }
        }
    }

    /// Clean close of an idle retained session; keeps checkpoint/history
    /// and releases the hold only after the independent registry review.
    pub async fn close_retained(&mut self, clock: impl FnMut() -> u64)
        -> Result<super::retirement::CloseReport, Error>
        where A: super::retirement::RetainedExitAuthority
    {
        if !self.retained() { return Err(Error::State); }
        let report = self.host.close_retained(self.pool,
            self.process.as_mut().ok_or(Error::State)?, clock).await?;
        self.release_published = report.publication.is_ok();
        self.process.take();
        self.transport.take();
        Ok(report)
    }

    /// Route an independently confirmed account revocation through the
    /// exact central authority and owned process, even on storage failure.
    pub async fn revoke(&mut self, review: &super::retirement::RevocationReview,
        clock: impl FnMut() -> u64,
    ) -> Result<super::retirement::RevocationReport, Error>
        where A: super::retirement::Host
    {
        let report = self.host.revoke_owned(self.pool, self.process.as_mut().ok_or(Error::State)?,
            review, clock).await?;
        self.transport.take();
        if self.pool.worker(self.lease.worker).is_err() { self.process.take(); }
        Ok(report)
    }

    /// Explicit foreground expiry/disconnection sweep. All other workers
    /// require their own physical owners; this is not a background timer.
    pub async fn sweep(&mut self, clock: impl FnMut() -> u64)
        -> Result<Vec<super::retirement::WorkerReport>, Error>
        where A: super::retirement::Host
    {
        let reports = self.host.sweep_owned(self.pool, self.process.as_mut().ok_or(Error::State)?,
            clock).await?;
        if reports.iter().any(|report| report.worker == self.lease.worker) {
            self.transport.take();
            if self.pool.worker(self.lease.worker).is_err() { self.process.take(); }
        }
        Ok(reports)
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
        self.transport.take();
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_status_never_confuses_physical_exit_with_durable_release() {
        assert_eq!(owner_status(false, false, false, false), OwnerStatus::ReconciliationRequired);
        assert_eq!(owner_status(false, true, false, false), OwnerStatus::Closed);
        assert_eq!(owner_status(true, false, true, false), OwnerStatus::Active);
        assert_eq!(owner_status(true, false, false, true), OwnerStatus::Retained);
        assert_eq!(owner_status(true, false, false, false), OwnerStatus::RetirementRequired);
        assert_eq!(owner_status(true, false, true, true), OwnerStatus::RetirementRequired);
    }
}
