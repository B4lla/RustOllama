//! Principal-side owner of one admitted Codex run. This deliberately
//! exposes typed operations, not the physical process, mutable transport,
//! journal authority, arbitrary JSON-RPC or alternate model/account.
use super::{DirectExit, Error as ProcessError, Process, ReadProgress, admission::ReadyProcess};
use crate::lifecycle::{
    AccessReview, Digest, Lease, Observation, Pool, State, WorkerId,
    dispatch::{
        CodexDispatch, Error as DispatchError, NativeLink,
        transport::{
            Error as WireError, Transport,
            approval::{Challenge, Decision},
        },
    },
    sessions::{Book, Checkpoint, ResumeReview, Segment},
};
use crate::{
    AccountSnapshot, Negotiated,
    codex::{
        self,
        profile_journal::{AnchorStore, Error as JournalError, Journal},
        wire_v2::{
            self,
            journal_host::{Authority, JournalHost},
        },
    },
};
use ai_domain::{EvidenceId, RunId};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Process(ProcessError),
    Journal(JournalError),
    Dispatch(DispatchError),
    Wire(WireError),
    Retirement(super::retirement::Failure),
    State,
}
impl From<ProcessError> for Error {
    fn from(e: ProcessError) -> Self {
        Self::Process(e)
    }
}
impl From<JournalError> for Error {
    fn from(e: JournalError) -> Self {
        Self::Journal(e)
    }
}
impl From<DispatchError> for Error {
    fn from(e: DispatchError) -> Self {
        Self::Dispatch(e)
    }
}
impl From<WireError> for Error {
    fn from(e: WireError) -> Self {
        Self::Wire(e)
    }
}
impl From<super::retirement::Failure> for Error {
    fn from(e: super::retirement::Failure) -> Self {
        Self::Retirement(e)
    }
}

/// Failure keeps ownership of the exact child. It is not a new dispatch
/// permit; the caller must retire/reconcile its existing durable hold.
pub struct Rejected {
    pub error: Error,
    process: Process,
}
impl Rejected {
    pub fn worker(&self) -> WorkerId {
        self.process.worker()
    }
    pub fn into_retirement(self) -> super::retirement::RetiringProcess {
        super::retirement::RetiringProcess::new(self.process)
    }
}

/// Metadata-only owner status. A terminated process is not proof of
/// release; a terminal provider turn is not proof of checkpointing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerStatus {
    Active,
    Retained,
    RetirementRequired,
    ReconciliationRequired,
    Closed,
}

fn owner_status(physical: bool, released: bool, active: bool, retained: bool) -> OwnerStatus {
    if !physical {
        return if released {
            OwnerStatus::Closed
        } else {
            OwnerStatus::ReconciliationRequired
        };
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
    if pool
        .worker(owned)
        .is_ok_and(|w| w.last_run == process.start.run)
    {
        let _ = pool.disconnect(now, owned);
    }
    let _ = process.emergency_stop(owned);
    Rejected { error, process }
}

/// Opaque snapshot of the exact admitted text destination. This is not a
/// credential, a network grant or proof of the physical HTTP endpoint.
/// It is issued only from a live, revalidated native thread.
#[derive(Clone, PartialEq, Eq)]
pub struct TextRoute {
    segment: Segment,
    lease: Lease,
    connection: codex::ConnectionId,
    native: codex::NativeThreadRef,
    release: Digest,
    profile: Digest,
    account: AccountSnapshot,
    negotiated: Negotiated,
    auto: bool,
}
impl TextRoute {
    pub fn binding(&self) -> &crate::Binding {
        self.segment.thread.binding()
    }
    pub fn lease(&self) -> &Lease {
        &self.lease
    }
    pub fn segment(&self) -> &Segment {
        &self.segment
    }
    pub fn connection(&self) -> &codex::ConnectionId {
        &self.connection
    }
    pub fn native(&self) -> &codex::NativeThreadRef {
        &self.native
    }
    pub fn release(&self) -> Digest {
        self.release
    }
    pub fn profile(&self) -> Digest {
        self.profile
    }
    pub fn account(&self) -> &AccountSnapshot {
        &self.account
    }
    pub fn negotiated(&self) -> &Negotiated {
        &self.negotiated
    }
    pub fn auto_compaction(&self) -> bool {
        self.auto
    }
}

/// A read-only parked checkpoint snapshot, not a maintenance lease.
#[derive(Clone, PartialEq, Eq)]
pub struct RetainedRoute {
    pub retention: super::reuse::Retention,
    pub native: codex::NativeThreadRef,
    pub mapping: crate::lifecycle::sessions::NativeRef,
    pub account: AccountSnapshot,
    pub negotiated: Negotiated,
    pub release: Digest,
}
/// Point-in-time observations from the current authenticated native run.
/// The route is host-side only; project a redacted view before crossing IPC.
pub struct LiveUsage {
    route: TextRoute,
    pub phase: codex::Phase,
    pub tokens: Option<crate::telemetry::TokenSnapshot>,
    pub quota: Option<wire_v2::quota::Snapshot>,
    pub refresh_available: bool,
    pub interrupt_available: bool,
    pub text_available: bool,
    native_turn: Option<codex::NativeTurnRef>,
    receipt: Option<crate::lifecycle::dispatch::TurnReceipt>,
    public_text: Vec<wire_v2::events::PublicText>,
    omitted_public_text: usize,
}
impl LiveUsage {
    pub fn route(&self) -> &TextRoute {
        &self.route
    }
    /// A confirmed active turn only; absent before ACK or after completion.
    pub fn native_turn(&self) -> Option<&codex::NativeTurnRef> {
        self.native_turn.as_ref()
    }
    /// Acknowledged turn, including terminal in the same read. Host-only.
    pub fn receipt(&self) -> Option<&crate::lifecycle::dispatch::TurnReceipt> {
        self.receipt.as_ref()
    }
    pub fn public_text(&self) -> &[wire_v2::events::PublicText] {
        &self.public_text
    }
    pub fn omitted_public_text(&self) -> usize {
        self.omitted_public_text
    }
}

/// Host-only observation before canonical publication. Not a permission
/// to start a turn, nor evidence of physical cleanup or checkpoint creation.
/// No raw provider identifier or credential is exposed.
#[derive(Clone, PartialEq, Eq)]
pub struct OpeningIdentity {
    pub segment: Segment,
    pub lease: Lease,
    pub connection: codex::ConnectionId,
    pub account: AccountSnapshot,
    pub negotiated: Negotiated,
    pub release: Digest,
    pub profile: Digest,
    pub identity: Digest,
}
#[derive(Clone, PartialEq, Eq)]
pub struct UnboundThread {
    pub opening: OpeningIdentity,
    pub native: codex::NativeThreadRef,
    pub evidence: EvidenceId,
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
    pub fn attach(
        ready: ReadyProcess,
        pool: &'a mut Pool,
        book: &'a mut Book,
        journal: &'a mut Journal,
        store: &'a mut S,
        authority: &'a mut A,
        account: AccountSnapshot,
        negotiated: Negotiated,
        link: Option<&NativeLink>,
        now: u64,
        frame_limit: usize,
    ) -> Result<Self, Rejected> {
        let ReadyProcess {
            process,
            lease,
            session,
            generation,
            segment,
        } = ready;
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = (
                book,
                journal,
                store,
                authority,
                account,
                negotiated,
                link,
                frame_limit,
                lease,
                session,
                generation,
                segment,
            );
            Err(reject(process, pool, now, Error::State))
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            if pool.views().iter().any(|w| {
                w.surface == crate::lifecycle::Surface::CodexAppServer
                    && w.worker != process.worker()
            }) || process.worker() != lease.worker
                || process.connection.as_ref() != Some(session.connection())
                || process.closed
                || process.interrupted_io
                || session.phase() != codex::Phase::Ready
                || session.thread() != &segment.thread
                || !process.has_pre_exec_gate()
            {
                return Err(reject(process, pool, now, Error::State));
            }
            let host = match JournalHost::attach(
                journal,
                store,
                authority,
                generation,
                segment.clone(),
                lease.clone(),
                session.connection().clone(),
                now,
            ) {
                Ok(host) => host,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            let dispatch = match CodexDispatch::open(
                pool,
                book,
                now,
                lease.clone(),
                session,
                link,
                &account,
                &negotiated,
                segment.policy_revision,
            ) {
                Ok(dispatch) => dispatch,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            let transport = match Transport::new(dispatch, frame_limit) {
                Ok(transport) => transport,
                Err(error) => return Err(reject(process, pool, now, error.into())),
            };
            Ok(Self {
                process: Some(process),
                transport: Some(transport),
                pool,
                book,
                host,
                account,
                negotiated,
                segment,
                lease,
                release_published: false,
            })
        }
    }

    pub fn worker(&self) -> WorkerId {
        self.lease.worker
    }
    pub fn lease(&self) -> &Lease {
        &self.lease
    }
    pub fn segment(&self) -> &Segment {
        &self.segment
    }
    pub fn phase(&self) -> Option<codex::Phase> {
        self.transport.as_ref().map(Transport::phase)
    }
    pub fn terminal(&self) -> Option<codex::Outcome> {
        self.transport.as_ref()?.terminal()
    }
    pub fn approval(&self) -> Option<&Challenge> {
        self.transport.as_ref()?.approval()
    }
    pub fn telemetry(&self) -> Option<&crate::telemetry::Ledger> {
        self.transport.as_ref().map(Transport::telemetry)
    }
    pub fn quota(&self, now: u64) -> Option<&wire_v2::quota::Snapshot> {
        self.transport.as_ref()?.codex_quota(now)
    }
    pub fn history(&self) -> Option<&wire_v2::history::Snapshot> {
        self.transport.as_ref()?.history()
    }
    pub fn authentication_fault(&self) -> Option<wire_v2::auth_events::Fault> {
        self.transport.as_ref()?.authentication_fault()
    }
    pub fn authentication_fence_reported(&self) -> Option<bool> {
        self.transport.as_ref()?.authentication_fence_reported()
    }
    pub fn status(&self) -> OwnerStatus {
        let worker = self.pool.worker(self.lease.worker).ok();
        let process_healthy = self
            .process
            .as_ref()
            .is_some_and(|p| !p.closed && !p.interrupted_io);
        let active = process_healthy
            && self.transport.as_ref().is_some_and(|t| !t.failed())
            && self.host.phase() == wire_v2::journal_host::Phase::Active
            && worker.is_some_and(|w| {
                !w.uncertain && matches!(&w.state, State::Running(lease) if lease == &self.lease)
            });
        let retained = process_healthy
            && self.transport.is_none()
            && self.process.as_ref().is_some_and(Process::is_parked)
            && self.host.phase() == wire_v2::journal_host::Phase::Retained
            && worker.is_some_and(|w| {
                !w.uncertain
                    && w.last_run == self.lease.run
                    && matches!(&w.state, State::Idle { .. })
            });
        owner_status(
            self.process.is_some(),
            self.release_published,
            active,
            retained,
        )
    }
    pub fn retained(&self) -> bool {
        self.status() == OwnerStatus::Retained
    }
    /// Require the actual retained process and published checkpoint claim.
    pub fn review_retained_route(
        &mut self,
        now: u64,
        decoder: &wire_v2::Decoder,
    ) -> Result<RetainedRoute, Error> {
        if !self.retained() {
            return Err(Error::State);
        }
        self.pool.advance(now).map_err(ProcessError::from)?;
        if !self.retained() {
            return Err(Error::State);
        }
        let process = self.process.as_mut().ok_or(Error::State)?;
        process.check_group()?;
        let parked = process.parked.as_ref().ok_or(Error::State)?;
        if process.closed
            || process.interrupted_io
            || process.connection.as_ref() != Some(parked.session.connection())
            || decoder.release() != process.start.release
            || parked.segment != self.segment
            || parked.previous != self.lease
            || !matches!(process.child.try_wait(), Ok(None))
        {
            return Err(Error::State);
        }
        let retention = parked.retention();
        self.host.verify_retained(&retention)?;
        Ok(RetainedRoute {
            retention,
            native: parked.session.native_thread().ok_or(Error::State)?.clone(),
            mapping: parked.mapping.clone(),
            account: self.account.clone(),
            negotiated: self.negotiated.clone(),
            release: process.start.release,
        })
    }

    /// Revalidate the actual process before opening a fresh thread.
    /// Only the quiet bootstrap or acknowledged-but-unbound phase is
    /// accepted; never return a text route before Book has the mapping.
    fn opening_identity(
        &mut self, now:u64,decoder:&wire_v2::Decoder,phase:codex::Phase,bound:bool,
    )->Result<OpeningIdentity,Error>{
        if self.status()!=OwnerStatus::Active{return Err(Error::State);}
        let process=self.process.as_mut().ok_or(Error::State)?;
        let transport=self.transport.as_mut().ok_or(Error::State)?;
        process.revalidate_pinned_auth(self.pool,transport,now,decoder,&mut self.host)?;
        if transport.phase()!=phase||transport.pending().is_some()||transport.native_bound()!=bound
            ||transport.terminal().is_some()||transport.approval_unresolved(){
            return Err(Error::State);
        }
        let worker=self.pool.worker(self.lease.worker).map_err(ProcessError::from)?;
        Ok(OpeningIdentity{
            segment:self.segment.clone(),lease:self.lease.clone(),
            connection:transport.connection().clone(),account:self.account.clone(),
            negotiated:self.negotiated.clone(),release:process.start.release,
            profile:process.start.profile_root,identity:worker.review.native_identity,
        })
    }
    pub fn review_first_opening(
        &mut self,now:u64,decoder:&wire_v2::Decoder,
    )->Result<OpeningIdentity,Error>{
        if !matches!(self.segment.thread.origin(),crate::ThreadOrigin::New){
            return Err(Error::State);
        }
        self.opening_identity(now,decoder,codex::Phase::Ready,false)
    }
    pub fn review_unbound_first_thread(
        &mut self,now:u64,decoder:&wire_v2::Decoder,
    )->Result<UnboundThread,Error>{
        if !matches!(self.segment.thread.origin(),crate::ThreadOrigin::New){
            return Err(Error::State);
        }
        let opening=self.opening_identity(now,decoder,codex::Phase::ThreadReady,false)?;
        let transport=self.transport.as_ref().ok_or(Error::State)?;
        let proof=transport.verified_native(self.pool,now,&self.account,&self.negotiated,
            self.segment.policy_revision)?;
        if proof.resumed()||!transport.history_ready(){return Err(Error::State);}
        Ok(UnboundThread{opening,native:proof.native().clone(),evidence:proof.evidence().clone()})
    }

    /// A restored mapping is not a native acknowledgement. Only the
    /// bootstrapped exact owner with a prior Book mapping can resume.
    pub fn review_restored_opening(
        &mut self,now:u64,decoder:&wire_v2::Decoder,
    )->Result<OpeningIdentity,Error>{
        self.opening_identity(now,decoder,codex::Phase::Ready,true)
    }
    /// Read-only pending state for bounded history polling. No new effect.
    pub fn native_reply_pending(&self)->bool{
        self.transport.as_ref().is_some_and(|t|t.pending().is_some())
    }
    pub async fn open_thread(
        &mut self,
        review: wire_v2::threads::Review,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .open_thread_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                review,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    /// Native IDs are opaque and the mapping must have been independently
    /// reviewed by the principal. Require the current pinned thread proof.
    pub fn bind_native(
        &mut self,
        now: u64,
        link: NativeLink,
        decoder: &wire_v2::Decoder,
    ) -> Result<(), Error> {
        self.process
            .as_mut()
            .ok_or(Error::State)?
            .revalidate_pinned_auth(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                now,
                decoder,
                &mut self.host,
            )?;
        let proof = self
            .transport
            .as_ref()
            .ok_or(Error::State)?
            .verified_native(
                self.pool,
                now,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
            )?;
        if proof.native() != &link.protocol {
            return Err(Error::State);
        }
        self.transport.as_mut().ok_or(Error::State)?.bind_native(
            self.pool,
            self.book,
            now,
            link,
            &self.account,
            &self.negotiated,
            self.segment.policy_revision,
        )?;
        Ok(())
    }

    /// Resolve the exact native route after fresh independent authentication.
    /// Supports observation during a running turn, not new turn admission.
    fn review_native_route(
        &mut self,
        now: u64,
        decoder: &wire_v2::Decoder,
    ) -> Result<TextRoute, Error> {
        if self.status() != OwnerStatus::Active {
            return Err(Error::State);
        }
        let process = self.process.as_mut().ok_or(Error::State)?;
        let transport = self.transport.as_mut().ok_or(Error::State)?;
        process.revalidate_pinned_auth(self.pool, transport, now, decoder, &mut self.host)?;
        if !transport.native_bound()
            || !matches!(
                transport.phase(),
                codex::Phase::ThreadReady | codex::Phase::Running
            )
        {
            return Err(Error::State);
        }
        let proof = transport.verified_native(
            self.pool,
            now,
            &self.account,
            &self.negotiated,
            self.segment.policy_revision,
        )?;
        Ok(TextRoute {
            segment: self.segment.clone(),
            lease: self.lease.clone(),
            connection: process.connection.clone().ok_or(Error::State)?,
            native: proof.native().clone(),
            release: process.start.release,
            profile: process.start.profile_root,
            account: self.account.clone(),
            negotiated: self.negotiated.clone(),
            auto: proof.auto_compaction().is_some(),
        })
    }

    /// Resolve a live route for external text review. No retained, busy,
    /// completed or historically unverified turn may admit new content.
    pub fn review_text_route(
        &mut self,
        now: u64,
        decoder: &wire_v2::Decoder,
    ) -> Result<TextRoute, Error> {
        let route = self.review_native_route(now, decoder)?;
        let transport = self.transport.as_ref().ok_or(Error::State)?;
        if transport.phase() != codex::Phase::ThreadReady
            || !transport.history_ready()
            || transport.pending().is_some()
            || transport.approval_unresolved()
            || transport.terminal().is_some()
        {
            return Err(Error::State);
        }
        Ok(route)
    }

    /// No new provider request, only observations accepted by the pinned
    /// decoder. A stale/expired quota is omitted; never substitute zero.
    pub fn review_live_usage(
        &mut self,
        now: u64,
        decoder: &wire_v2::Decoder,
    ) -> Result<LiveUsage, Error> {
        let route = self.review_native_route(now, decoder)?;
        let transport = self.transport.as_ref().ok_or(Error::State)?;
        let phase = transport.phase();
        let refresh_available = phase == codex::Phase::ThreadReady
            && transport.pending().is_none()
            && !transport.approval_unresolved()
            && transport.terminal().is_none()
            && route.binding().capabilities().rate_windows == ai_domain::Support::Supported;
        Ok(LiveUsage {
            route,
            phase,
            tokens: transport
                .telemetry()
                .tokens()
                .filter(|t| t.observed_ms <= now)
                .cloned(),
            quota: transport.codex_quota(now).cloned(),
            refresh_available,
            interrupt_available: phase == codex::Phase::Running
                && transport.pending().is_none()
                && !transport.approval_unresolved()
                && transport.terminal().is_none()
                && transport.native_turn().is_some(),
            text_available: phase == codex::Phase::ThreadReady
                && transport.history_ready()
                && transport.pending().is_none()
                && !transport.approval_unresolved()
                && transport.terminal().is_none()
                && transport.turn_receipt().is_none(),
            native_turn: transport.native_turn().cloned(),
            receipt: transport.turn_receipt().cloned(),
            public_text: transport.public_text().to_vec(),
            omitted_public_text: transport.omitted_public_text(),
        })
    }

    /// An explicit quota refresh for the reviewed account only. The caller
    /// polls the existing owner for the result, not a second transport.
    pub async fn refresh_reviewed_quota(
        &mut self,
        route: &TextRoute,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let usage = self.review_live_usage(clock(), decoder)?;
        if usage.route() != route || !usage.refresh_available {
            return Err(Error::State);
        }
        self.read_quota(decoder, timeout_ms, clock).await
    }

    /// Keep a reviewed text payload pinned to the original run, native
    /// connection, account, model, history, policy and auto-compaction mode.
    /// The caller still owns the content authorization; no retry or fallback.
    pub async fn send_reviewed_text(
        &mut self,
        route: &TextRoute,
        text: &str,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        self.send_reviewed_text_until(route, text, u64::MAX, decoder, timeout_ms, clock)
            .await
    }

    /// The content-review deadline follows the request into the physical
    /// transport, including the auto-compaction route. It may only narrow
    /// the pre-existing lease and auto-compaction deadlines.
    pub async fn send_reviewed_text_until(
        &mut self,
        route: &TextRoute,
        text: &str,
        review_expires_ms: u64,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        let now = clock();
        if now >= review_expires_ms || &self.review_text_route(now, decoder)? != route {
            return Err(Error::State);
        }
        let process = self.process.as_mut().ok_or(Error::State)?;
        let transport = self.transport.as_mut().ok_or(Error::State)?;
        if route.auto_compaction() {
            Ok(process
                .send_text_auto_pinned_until(
                    self.pool,
                    transport,
                    text,
                    &self.account,
                    &self.negotiated,
                    self.segment.policy_revision,
                    review_expires_ms,
                    decoder,
                    &mut self.host,
                    timeout_ms,
                    clock,
                )
                .await?)
        } else {
            Ok(process
                .send_text_pinned_until(
                    self.pool,
                    transport,
                    text,
                    &self.account,
                    &self.negotiated,
                    self.segment.policy_revision,
                    review_expires_ms,
                    decoder,
                    &mut self.host,
                    timeout_ms,
                    clock,
                )
                .await?)
        }
    }

    pub async fn send_text(
        &mut self,
        text: &str,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .send_text_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                text,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn poll(
        &mut self,
        decoder: &mut wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
        evidence: impl FnMut(EvidenceId) -> Result<(), WireError>,
    ) -> Result<ReadProgress, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .poll_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                timeout_ms,
                clock,
                decoder,
                &mut self.host,
                evidence,
            )
            .await?)
    }

    pub async fn read_quota(
        &mut self,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .read_quota_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn read_history_page(
        &mut self,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<Option<codex::Ticket>, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .read_history_page_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn interrupt(
        &mut self,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .interrupt_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                decoder,
                &mut self.host,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn answer_approval(
        &mut self,
        challenge: &Challenge,
        decision: Decision,
        policy: &ai_tool_broker::Policy,
        grant: Option<ai_tool_broker::Approval>,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .answer_approval_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                challenge,
                decision,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                policy,
                grant,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    /// Typed configuration of native-owned automatic compaction at open.
    pub async fn open_thread_auto(
        &mut self,
        review: wire_v2::threads::Review,
        write: Option<wire_v2::threads::WriteReview>,
        auto: wire_v2::auto_compact::Review,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .open_thread_auto_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                review,
                write,
                auto,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn open_write_thread(
        &mut self,
        review: wire_v2::threads::Review,
        write: wire_v2::threads::WriteReview,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .open_write_thread_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                review,
                write,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub async fn send_text_auto(
        &mut self,
        text: &str,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        clock: impl FnMut() -> u64,
    ) -> Result<codex::Ticket, Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .send_text_auto_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                text,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
                timeout_ms,
                clock,
            )
            .await?)
    }

    pub fn enable_history_text(
        &mut self,
        now: u64,
        review: wire_v2::history_text::Review,
        decoder: &wire_v2::Decoder,
    ) -> Result<(), Error> {
        Ok(self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .enable_history_text_pinned(
                self.pool,
                self.transport.as_mut().ok_or(Error::State)?,
                now,
                review,
                &self.account,
                &self.negotiated,
                self.segment.policy_revision,
                decoder,
                &mut self.host,
            )?)
    }

    pub fn history_text(
        &self,
        now: u64,
    ) -> Option<(
        &wire_v2::history_text::Review,
        &wire_v2::history_text::Batch,
    )> {
        self.transport.as_ref()?.history_text(now)
    }

    /// Consume the dispatch exactly once and publish its durable retained
    /// checkpoint before exposing the retained state. Failure keeps the
    /// physical owner for retirement; no transport is reconstructed.
    pub fn park(
        &mut self,
        now: u64,
        observation: Observation,
        checkpoint: Checkpoint,
        decoder: &wire_v2::Decoder,
    ) -> Result<&Segment, Error> {
        let process = self.process.as_mut().ok_or(Error::State)?;
        let transport = self.transport.take().ok_or(Error::State)?;
        match process.park_pinned(
            self.pool,
            self.book,
            now,
            transport,
            observation,
            checkpoint,
            decoder,
            &mut self.host,
        ) {
            Ok(segment) => {
                self.segment = segment;
                Ok(&self.segment)
            }
            Err(error) => {
                let _ = self.pool.disconnect(now, self.lease.worker);
                let _ = process.emergency_stop(self.lease.worker);
                Err(error.into())
            }
        }
    }

    /// Explicit successor on the same retained process and same binding.
    /// No old transport, approval or usage state is copied to the new run.
    pub fn resume(
        &mut self,
        now: u64,
        run: RunId,
        access: AccessReview,
        resume: ResumeReview,
        account: AccountSnapshot,
        negotiated: Negotiated,
        frame_limit: usize,
        decoder: &wire_v2::Decoder,
        review: impl FnOnce(
            &super::reuse::Retention,
            &Lease,
        ) -> Result<super::reuse::Review, ProcessError>,
    ) -> Result<(), Error> {
        if !self.retained() || resume.segment != self.segment || account.key != self.account.key {
            return Err(Error::State);
        }
        let transport = self.process.as_mut().ok_or(Error::State)?.resume_retained(
            self.pool,
            self.book,
            now,
            run,
            access,
            resume,
            &account,
            &negotiated,
            frame_limit,
            decoder,
            &mut self.host,
            review,
        )?;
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
    pub async fn compact_manual(
        &mut self,
        gate: &mut crate::compaction::Gate,
        run: RunId,
        access: AccessReview,
        resume: ResumeReview,
        account: AccountSnapshot,
        negotiated: Negotiated,
        decoder: &wire_v2::Decoder,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
        review: impl FnOnce(
            &super::reuse::Retention,
            &Lease,
        ) -> Result<
            (
                super::reuse::Review,
                crate::compaction::Live,
                crate::compaction::Review,
            ),
            ProcessError,
        >,
    ) -> Result<crate::compaction::Event, Error>
    where
        A: super::compact::Host,
    {
        let now = clock();
        if !self.retained() || resume.segment != self.segment || account.key != self.account.key {
            return Err(Error::State);
        }
        self.pool.advance(now).map_err(ProcessError::from)?;
        let process = self.process.as_mut().ok_or(Error::State)?;
        process.check_group()?;
        let parked = process.parked.as_ref().ok_or(Error::State)?;
        let retention = parked.retention();
        if process.closed
            || process.interrupted_io
            || process.connection.as_ref() != Some(parked.session.connection())
            || access.surface != crate::lifecycle::Surface::CodexAppServer
            || access.binding != *retention.segment.thread.binding()
            || access.release != parked.terminal.release
            || access.profile_root != parked.terminal.profile_root
            || access.native_identity != parked.terminal.native_identity
            || access.policy_revision != retention.segment.policy_revision
            || resume.native != parked.mapping
            || resume.evidence == access.evidence
            || resume.evidence == retention.terminal
            || resume.evidence == retention.checkpoint_evidence
        {
            return Err(Error::State);
        }
        self.host.verify_retained(&retention)?;
        let mut pool = self.pool.stage();
        let mut book = self.book.stage();
        let admission = book
            .admit(
                &mut pool,
                now,
                &retention.segment,
                run,
                access.clone(),
                &account,
                &negotiated,
                Some(resume),
                true,
            )
            .map_err(ProcessError::from)?;
        let crate::lifecycle::Admission::Reuse(lease) = admission else {
            return Err(Error::State);
        };
        if !retention.matches_successor(&lease) {
            return Err(Error::State);
        }
        let (reuse, live, approval) = review(&retention, &lease)?;
        let now = clock();
        parked.check(now, &lease, &reuse)?;
        if reuse.observation.evidence == access.evidence
            || live.lease != lease
            || !approval.confirmed
            || approval.plan.action != Some(crate::compaction::Action::Compact)
            || approval.plan.trigger != crate::compaction::Trigger::Manual
            || now >= approval.expires_ms
        {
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
        match process
            .compact_pinned(
                self.pool,
                self.book,
                gate,
                lease.clone(),
                reuse,
                live,
                approval,
                &self.account,
                &self.negotiated,
                decoder,
                &mut self.host,
                timeout_ms,
                &mut clock,
            )
            .await
        {
            Ok((segment, event)) => {
                self.segment = segment;
                Ok(event)
            }
            Err(error) => {
                let now = clock();
                let _ = self
                    .host
                    .reject_successor(&retention, &lease, &observed, now);
                process.discard_parked(self.pool, &lease);
                Err(error.into())
            }
        }
    }

    /// Clean close of an idle retained session; keeps checkpoint/history
    /// and releases the hold only after the independent registry review.
    pub async fn close_retained(
        &mut self,
        clock: impl FnMut() -> u64,
    ) -> Result<super::retirement::CloseReport, Error>
    where
        A: super::retirement::RetainedExitAuthority,
    {
        if !self.retained() {
            return Err(Error::State);
        }
        let report = self
            .host
            .close_retained(self.pool, self.process.as_mut().ok_or(Error::State)?, clock)
            .await?;
        self.release_published = report.publication.is_ok();
        self.process.take();
        self.transport.take();
        Ok(report)
    }

    /// Route an independently confirmed account revocation through the
    /// exact central authority and owned process, even on storage failure.
    pub async fn revoke(
        &mut self,
        review: &super::retirement::RevocationReview,
        clock: impl FnMut() -> u64,
    ) -> Result<super::retirement::RevocationReport, Error>
    where
        A: super::retirement::Host,
    {
        let report = self
            .host
            .revoke_owned(
                self.pool,
                self.process.as_mut().ok_or(Error::State)?,
                review,
                clock,
            )
            .await?;
        self.transport.take();
        if self.pool.worker(self.lease.worker).is_err() {
            self.process.take();
        }
        Ok(report)
    }

    /// Explicit foreground expiry/disconnection sweep. All other workers
    /// require their own physical owners; this is not a background timer.
    pub async fn sweep(
        &mut self,
        clock: impl FnMut() -> u64,
    ) -> Result<Vec<super::retirement::WorkerReport>, Error>
    where
        A: super::retirement::Host,
    {
        let reports = self
            .host
            .sweep_owned(self.pool, self.process.as_mut().ok_or(Error::State)?, clock)
            .await?;
        if reports
            .iter()
            .any(|report| report.worker == self.lease.worker)
        {
            self.transport.take();
            if self.pool.worker(self.lease.worker).is_err() {
                self.process.take();
            }
        }
        Ok(reports)
    }

    /// Signal and reap with independent physical exit evidence. On error
    /// retain the process for a subsequent explicitly reviewed stop.
    /// The durable hold is NOT released and effects remain uncertain.
    pub async fn stop(
        &mut self,
        mut clock: impl FnMut() -> u64,
        review: impl FnOnce(
            &super::ExitScope,
            DirectExit,
            u64,
        ) -> Result<super::ExitReview, ProcessError>,
    ) -> Result<DirectExit, Error> {
        let now = clock();
        self.pool.advance(now).map_err(ProcessError::from)?;
        let worker = self.lease.worker;
        let stop = match &self.pool.worker(worker).map_err(ProcessError::from)?.state {
            State::Stopping(stop) => *stop,
            _ => self.pool.stop(now, worker).map_err(ProcessError::from)?,
        };
        let direct = self
            .process
            .as_mut()
            .ok_or(Error::State)?
            .stop_reviewed(self.pool, stop, clock, review)
            .await?;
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
        assert_eq!(
            owner_status(false, false, false, false),
            OwnerStatus::ReconciliationRequired
        );
        assert_eq!(owner_status(false, true, false, false), OwnerStatus::Closed);
        assert_eq!(owner_status(true, false, true, false), OwnerStatus::Active);
        assert_eq!(
            owner_status(true, false, false, true),
            OwnerStatus::Retained
        );
        assert_eq!(
            owner_status(true, false, false, false),
            OwnerStatus::RetirementRequired
        );
        assert_eq!(
            owner_status(true, false, true, true),
            OwnerStatus::RetirementRequired
        );
    }
}
