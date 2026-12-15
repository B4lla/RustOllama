//! Principal-side adapter joining the Codex decoder host, durable profile
//! journal and independent anchor store. One exact active or retained run.
//! No IPC, token custody, real OS containment or broker implementation here.
//! The caller owns serialization and must not expose the inner host as an
//! alternate dispatch path. A failure latches Blocked until explicit recovery.
use super::{Host, Method, NativeThreadRef, NativeTurnRef, approvals, auto_compact,
    events, file_changes, history_text, threads, auth_events::{ActiveReview, Fault}};
use crate::codex::{ConnectionId, profile_journal::{ActiveScope, AnchorStore, Journal, ParkReview,
    SelectionReview, ParkIdentity, publish_anchor, Error as JournalError}};
use crate::lifecycle::{Digest, Lease, dispatch::transport::{Error, approval::Challenge},
    process::{self, reuse::Retention}, sessions::{Book, Segment}};
use ai_domain::EvidenceId;

/// Independent authority and native projection implementation. The review
/// methods must obtain fresh observations from the registry/broker and OS,
/// not echo a provider response or user IPC assertion. No default allow.
pub trait Authority: Host {
    /// Concrete projection adapters bind the native digest used by Book to
    /// the verified protocol reference. Legacy adapters remain responsible
    /// for their own independently reviewed mapping.
    fn projected_native_digest(&mut self,_:&NativeThreadRef)->Result<Option<Digest>,Error>{Ok(None)}
    /// Only a verified mapper may supply the raw thread reference to the
    /// existing protected checkpoint transaction. Never a token or path.
    fn projected_wire_thread(&mut self)->Result<Option<String>,Error>{Ok(None)}
    fn review_park(&mut self, retention: &Retention, generation: u64, now: u64)
        -> Result<ParkReview, Error>;
    fn review_successor(&mut self, retention: &Retention, next: &Lease, generation: u64, now: u64)
        -> Result<(SelectionReview, ParkReview), Error>;
    fn interruption_evidence(&mut self, review: &ActiveReview<'_>, fault: Fault)
        -> Result<EvidenceId, Error>;
}
struct Run {
    lease: Lease,
    segment: Segment,
    connection: ConnectionId,
    generation: u64,
    scope: ActiveScope,
}
impl Run {
    fn matches(&self, review: &ActiveReview<'_>) -> bool {
        &self.lease == review.lease && &self.segment.thread == review.thread
            && &self.connection == review.connection && self.segment.policy_revision == review.policy
    }
    fn matches_retention(&self, retention: &Retention) -> bool {
        self.lease == retention.previous
            && self.segment.thread == retention.segment.thread
            && self.segment.generation == retention.segment.generation
            && self.segment.policy_revision == retention.segment.policy_revision
            && retention.child == ParkIdentity::from_connection(self.lease.worker, &self.connection)
    }
}
enum State {
    Active(Run),
    Retained { retention: Retention, generation: u64, connection: ConnectionId },
    Blocked,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase { Active, Retained, Blocked }

/// Owns the sole mutable access to the journal and anchor store for this
/// worker while it is being used. The inner authority is not exposed.
pub struct JournalHost<'a, A: Authority, S: AnchorStore> {
    journal: &'a mut Journal,
    store: &'a mut S,
    authority: &'a mut A,
    state: State,
    chat: Option<super::chat_stream::Capture>,
    transcript:Option<Digest>,
}
impl<'a, A: Authority, S: AnchorStore> JournalHost<'a, A, S> {
    /// Initial intent must have been durably published via commit_acquire.
    /// This does not grant authorization; every effect revalidates the
    /// independent authority in review_active_authentication.
    pub fn attach(journal: &'a mut Journal, store: &'a mut S, authority: &'a mut A,
        generation: u64, segment: Segment, lease: Lease, connection: ConnectionId, now: u64,
    ) -> Result<Self, JournalError> {
        let anchor = store.current()?;
        let scope = ActiveScope::new(journal, anchor, generation, segment.clone(),
            lease.clone(), connection.clone(), now)?;
        Ok(Self { journal, store, authority, state: State::Active(Run {
            lease, segment, connection, generation, scope,
        }), chat: None,transcript:None })
    }
    /// Only the installed projection authority can resolve the verified
    /// protocol ID. No lookup of credentials or arbitrary provider IDs.
    pub(crate) fn projected_digest(&mut self,thread:&NativeThreadRef)->Result<Option<Digest>,Error>{
        self.active()?;
        self.authority.projected_native_digest(thread)
    }
    pub(crate) fn validate_native_mapping(&mut self,thread:&NativeThreadRef,digest:Digest)->Result<(),Error>{
        if self.authority.projected_native_digest(thread)?.is_some_and(|expected|expected!=digest){
            return Err(Error::Correlation);
        }
        let State::Active(run)=&self.state else{return Err(Error::Unsupported);};
        let anchor=self.store.current().map_err(|_|Error::Unsupported)?;
        self.journal.check_new_native(anchor,&run.segment,run.generation,&run.lease.run,digest)
            .map_err(|_|Error::Correlation)
    }
    pub(crate) fn enable_chat_capture(&mut self) -> Result<(), Error> {
        self.active()?;
        if self.chat.is_some() { return Err(Error::Correlation); }
        self.chat = Some(super::chat_stream::Capture::default());
        Ok(())
    }
    pub(crate) fn commit_chat_batch(&mut self, accepted: &[EvidenceId])
        -> Result<Vec<super::chat_stream::Update>, Error> {
        match &mut self.chat {
            Some(chat) => chat.commit(accepted),
            None => Ok(Vec::new()),
        }
    }
    pub(crate) fn discard_chat(&mut self) { self.chat = None; self.transcript=None; }
    pub(crate) fn bind_transcript(&mut self,digest:Digest)->Result<(),Error>{
        self.active()?;
        if self.chat.is_some()||self.transcript.is_some()||digest==[0;32]{return Err(Error::Correlation);}
        self.transcript=Some(digest);Ok(())
    }
    pub(crate) fn take_chat_messages(&mut self) -> Result<Vec<String>, Error> {
        match self.chat.take() {
            Some(chat) => chat.finish(),
            None => Ok(Vec::new()),
        }
    }
    pub fn phase(&self) -> Phase {
        match &self.state {
            State::Active(_) => Phase::Active,
            State::Retained { .. } => Phase::Retained,
            State::Blocked => Phase::Blocked,
        }
    }
    pub(crate) fn verify_retained(&mut self, retention: &Retention) -> Result<(), Error> {
        let State::Retained { retention: saved, generation, .. } = &self.state
            else { return Err(Error::Correlation); };
        if saved != retention { return Err(Error::Correlation); }
        self.journal.check_retained_admission(self.store, retention, *generation)
            .map(|_| ()).map_err(|_| Error::Unsupported)
    }

    /// Report a failed composed handoff before any new provider RPC.
    /// The exact active successor or old retained claim stays fenced;
    /// a failed local publication never suppresses central notification.
    pub(crate) fn reject_successor(&mut self, retention: &Retention, next: &Lease,
        observation: &crate::lifecycle::Observation, now: u64,
    ) -> Result<(), Error> {
        if !retention.matches_successor(next) || observation.worker != next.worker {
            return Err(Error::Correlation);
        }
        match &self.state {
            State::Active(run) if run.lease == *next => {
                let connection = run.connection.clone();
                let review = ActiveReview { lease: next, connection: &connection,
                    thread: &retention.segment.thread, identity: observation.native_identity,
                    profile: observation.profile_root, release: observation.release,
                    policy: observation.policy_revision, now_ms: now };
                self.fence_active_authentication(&review, Fault::HostReviewLost)
            },
            State::Retained { retention: saved, .. } if saved == retention => {
                let State::Retained { generation, connection, .. } =
                    std::mem::replace(&mut self.state, State::Blocked)
                    else { return Err(Error::Unsupported); };
                let review = ActiveReview { lease: &retention.previous, connection: &connection,
                    thread: &retention.segment.thread, identity: observation.native_identity,
                    profile: observation.profile_root, release: observation.release,
                    policy: observation.policy_revision, now_ms: now };
                let local = (|| {
                    let evidence = self.authority.interruption_evidence(&review, Fault::HostReviewLost)?;
                    self.journal.commit_retained_failure(self.store, retention, generation, now, &evidence)
                        .map(|_| ()).map_err(|_| Error::Unsupported)
                })();
                let central = self.authority.fence_active_authentication(&review, Fault::HostReviewLost);
                local.and(central)
            },
            // Publication may have been ambiguous, or the host already
            // reported the fault. Never guess which generation is live.
            _ => Err(Error::Unsupported),
        }
    }

    /// Clean retained shutdown. Only an independently reviewed physical
    /// exit of the exact parked incarnation may release its journal hold.
    pub(crate) async fn close_retained(&mut self, pool: &mut crate::lifecycle::Pool,
        child: &mut process::Process, mut clock: impl FnMut() -> u64,
    ) -> Result<process::retirement::CloseReport, process::retirement::Failure>
        where A: process::retirement::RetainedExitAuthority
    {
        let (retention, generation) = match &self.state {
            State::Retained { retention, generation, .. } => (retention.clone(), *generation),
            _ => return Err(process::Error::State.into()),
        };
        let worker = retention.previous.worker;
        let now = clock();
        pool.advance(now).map_err(process::Error::from)?;
        if child.worker() != worker || child.parked_identity()? != retention.child
            || !pool.views().iter().any(|w| w.worker == worker
                && w.last_run == retention.previous.run
                && w.thread == retention.segment.thread
                && w.phase == crate::lifecycle::Phase::Idle && !w.requires_reconciliation) {
            return Err(process::Error::Review.into());
        }
        let previous = self.journal.check_retained_admission(self.store, &retention, generation)?;
        // Set the irreversible in-memory latch before the first physical
        // stop. A cancelled close leaves the hold and cannot resume.
        self.state = State::Blocked;
        let stop = pool.stop(now, worker).map_err(process::Error::from)?;
        let mut physical = None;
        let direct = child.stop_reviewed(pool, stop, &mut clock, |scope, direct, now| {
            let receipt = self.authority.review_exit(scope, direct, now)?;
            physical = Some(receipt.evidence.clone());
            Ok(receipt)
        }).await?;
        let publication = (|| {
            let physical = physical.as_ref().ok_or(JournalError::Review)?;
            if pool.views().iter().any(|w| w.worker == worker)
                || pool.retired().any(|r| r.worker == worker)
                || self.journal.require_published(self.store)? != previous {
                return Err(JournalError::Review);
            }
            let now = clock();
            let review = self.authority.review_retained_exit(&retention, generation, direct, physical, now)?;
            let account = &retention.segment.thread.binding().selection().account;
            if &review.account != account || review.generation != generation
                || review.run != retention.previous.run || review.child != retention.child
                || &review.evidence == physical || review.evidence == retention.terminal
                || review.evidence == retention.checkpoint_evidence
                || self.journal.require_published(self.store)? != previous {
                return Err(JournalError::Review);
            }
            self.journal.commit_parked_exit(clock(), self.store, &review)
        })();
        Ok(process::retirement::CloseReport { direct, publication })
    }

    /// Supervise an exact active/retained worker without exposing the inner
    /// journal or authority. A successful central revocation blocks this
    /// host even when local publication or physical cleanup fails.
    pub(crate) async fn revoke_owned(&mut self, pool: &mut crate::lifecycle::Pool,
        process: &mut process::Process, review: &process::retirement::RevocationReview,
        clock: impl FnMut() -> u64,
    ) -> Result<process::retirement::RevocationReport, process::retirement::Failure>
        where A: process::retirement::Host
    {
        let (segment, worker, generation) = match &self.state {
            State::Active(run) => (&run.segment, run.lease.worker, run.generation),
            State::Retained { retention, generation, .. } =>
                (&retention.segment, retention.previous.worker, *generation),
            State::Blocked => return Err(process::Error::State.into()),
        };
        if worker != process.worker() || &review.account != &segment.thread.binding().selection().account
            || generation != review.generation {
            return Err(process::Error::Review.into());
        }
        let report = process::retirement::revoke_and_stop(pool, std::slice::from_mut(process),
            self.journal, self.store, review, self.authority, clock).await?;
        self.state = State::Blocked;
        Ok(report)
    }

    /// The principal calls this at its foreground supervisor tick, not in
    /// an unsupervised detached task. Expiry never restarts a worker.
    pub(crate) async fn sweep_owned(&mut self, pool: &mut crate::lifecycle::Pool,
        process: &mut process::Process, clock: impl FnMut() -> u64,
    ) -> Result<Vec<process::retirement::WorkerReport>, process::retirement::Failure>
        where A: process::retirement::Host
    {
        let worker = process.worker();
        // This owner is scoped to one physical handle. Do not silently
        // drain a different Codex worker without its matching handle.
        if pool.views().iter().any(|w| w.surface == crate::lifecycle::Surface::CodexAppServer
            && w.worker != worker) {
            return Err(process::Error::Review.into());
        }
        let reports = process::retirement::sweep(pool, std::slice::from_mut(process),
            self.journal, self.store, self.authority, clock).await?;
        if reports.iter().any(|report| report.worker == worker) { self.state = State::Blocked; }
        Ok(reports)
    }

    fn active(&self) -> Result<&Run, Error> {
        match &self.state { State::Active(run) => Ok(run), _ => Err(Error::Unsupported) }
    }
}
impl<A: Authority, S: AnchorStore> Host for JournalHost<'_, A, S> {
    fn review_active_authentication(&mut self, review: &ActiveReview<'_>) -> Result<(), Error> {
        let State::Active(run) = &self.state else { return Err(Error::Unsupported); };
        if !run.matches(review) { return Err(Error::Correlation); }
        let anchor = self.store.current().map_err(|_| Error::Unsupported)?;
        let authority = &mut self.authority;
        run.scope.check(self.journal, anchor, review, |review, _| {
            authority.review_active_authentication(review).map_err(|_| JournalError::Review)
        }).map_err(|_| Error::Unsupported)
    }

    fn fence_active_authentication(&mut self, review: &ActiveReview<'_>, fault: Fault) -> Result<(), Error> {
        if !self.active()?.matches(review) { return Err(Error::Correlation); }
        let State::Active(run) = std::mem::replace(&mut self.state, State::Blocked)
            else { return Err(Error::Unsupported); };
        // Do not skip broker interruption if local publication/evidence fails.
        let local = (|| {
            let previous = self.store.current().map_err(|_| Error::Unsupported)?;
            let evidence = self.authority.interruption_evidence(review, fault)?;
            let next = run.scope.fence(self.journal, previous, review.now_ms, &evidence)
                .map_err(|_| Error::Unsupported)?;
            publish_anchor(self.store, previous, next).map_err(|_| Error::Unsupported)
        })();
        let central = self.authority.fence_active_authentication(review, fault);
        local.and(central)
    }

    fn persist_retained_checkpoint(&mut self, retention: &Retention, book: &Book, now: u64) -> Result<(), Error> {
        if !self.active()?.matches_retention(retention) { return Err(Error::Correlation); }
        let State::Active(run) = std::mem::replace(&mut self.state, State::Blocked)
            else { return Err(Error::Unsupported); };
        let review = self.authority.review_park(retention, run.generation, now)?;
        if review.generation != run.generation { return Err(Error::Correlation); }
        let wire=self.authority.projected_wire_thread()?;
        let transcript=self.transcript.take();
        if transcript.is_some()&&wire.is_none(){return Err(Error::Correlation);}
        self.journal.commit_retention_with_wire(now, self.store, retention, &review, book,wire.as_deref(),transcript)
            .map_err(|_| Error::Unsupported)?;
        self.state = State::Retained { retention: retention.clone(),
            generation: run.generation, connection: run.connection };
        Ok(())
    }

    fn reacquire_retained_checkpoint(&mut self, retention: &Retention, next: &Lease, now: u64) -> Result<(), Error> {
        match &self.state {
            State::Retained { retention: saved, .. } if saved == retention && retention.matches_successor(next) => {},
            _ => return Err(Error::Correlation),
        }
        self.verify_retained(retention)?;
        let State::Retained { generation, connection, .. } = &self.state
            else { return Err(Error::Unsupported); };
        let generation = *generation;
        let connection = connection.clone();
        let (selection, review) = self.authority.review_successor(retention, next, generation, now)?;
        if selection.generation != generation || review.generation != generation {
            return Err(Error::Correlation);
        }
        // Block only once a durable transition is attempted. A review
        // failure beforehand can still fence the old retained claim.
        self.state = State::Blocked;
        let anchor = self.journal.commit_reacquire(now, self.store, retention, next, &selection, &review)
            .map_err(|_| Error::Unsupported)?;
        let segment = retention.segment.clone();
        let scope = ActiveScope::new(self.journal, anchor, generation, segment.clone(),
            next.clone(), connection.clone(), now).map_err(|_| Error::Unsupported)?;
        self.state = State::Active(Run { lease: next.clone(), segment, connection, generation, scope });
        Ok(())
    }

    fn thread(&mut self, raw: &str) -> Result<NativeThreadRef, Error> {
        self.active()?; self.authority.thread(raw)
    }
    fn turn(&mut self, raw: &str) -> Result<NativeTurnRef, Error> {
        self.active()?; self.authority.turn(raw)
    }
    fn delta(&mut self, method: Method, thread: &NativeThreadRef, turn: &NativeTurnRef,
        item: &str, text: &str) -> Result<EvidenceId, Error> {
        self.active()?;
        let evidence = self.authority.delta(method, thread, turn, item, text)?;
        if method == Method::TextDelta {
            if let Some(chat) = &mut self.chat {
                chat.stage(evidence.clone(), events::Key::new(item)?, super::chat_stream::Kind::Delta, text)?;
            }
        }
        Ok(evidence)
    }
    fn telemetry_evidence(&mut self, method: Method) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.telemetry_evidence(method)
    }
    fn quota_identity_verified(&mut self, identity: Digest, wire_account: Option<&str>) -> bool {
        self.active().is_ok() && self.authority.quota_identity_verified(identity, wire_account)
    }
    fn quota_read_evidence(&mut self) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.quota_read_evidence()
    }
    fn observe_auto_compaction(&mut self, review: &auto_compact::Review, expected: auto_compact::Expected,
        native: &NativeThreadRef, wire_id: &str, now: u64) -> Result<auto_compact::Effective, Error> {
        self.active()?; self.authority.observe_auto_compaction(review, expected, native, wire_id, now)
    }
    fn review_history_message(&mut self, review: &history_text::Review, view: history_text::MessageView<'_>)
        -> Result<Option<String>, Error> {
        self.active()?; self.authority.review_history_message(review, view)
    }
    fn review_approval(&mut self, view: approvals::View<'_>) -> Result<approvals::EffectReview, Error> {
        self.active()?; self.authority.review_approval(view)
    }
    fn revalidate_approval(&mut self, challenge: &Challenge, now: u64) -> Result<(), Error> {
        self.active()?; self.authority.revalidate_approval(challenge, now)
    }
    fn turn_diff(&mut self, thread: &NativeThreadRef, turn: &NativeTurnRef, diff: &str) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.turn_diff(thread, turn, diff)
    }
    fn verify_thread(&mut self, review: &threads::Review, view: threads::View<'_>) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.verify_thread(review, view)
    }
    fn verify_write_profile(&mut self, review: &threads::WriteReview, view: threads::WriteView<'_>) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.verify_write_profile(review, view)
    }
    fn file_change(&mut self, thread: &NativeThreadRef, turn: &NativeTurnRef,
        view: file_changes::View<'_>) -> Result<EvidenceId, Error> {
        self.active()?; self.authority.file_change(thread, turn, view)
    }
    fn wire_turn(&mut self, turn: &NativeTurnRef) -> Result<String, Error> {
        self.active()?; self.authority.wire_turn(turn)
    }
    fn item(&mut self, thread: &NativeThreadRef, turn: &NativeTurnRef, view: events::ItemView<'_>)
        -> Result<EvidenceId, Error> {
        self.active()?;
        let public = if view.kind == events::Kind::AgentMessage && view.stage == events::Stage::Completed {
            view.public_text.map(|text| (view.key, text))
        } else { None };
        let evidence = self.authority.item(thread, turn, view)?;
        if let (Some(chat), Some((key, text))) = (&mut self.chat, public) {
            chat.stage(evidence.clone(), key, super::chat_stream::Kind::Completed, text)?;
        }
        Ok(evidence)
    }
}
impl<A: Authority + process::compact::Host, S: AnchorStore> process::compact::Host for JournalHost<'_, A, S> {
    fn wire_thread(&mut self, thread: &NativeThreadRef) -> Result<String, process::Error> {
        self.active().map_err(process::Error::from)?; self.authority.wire_thread(thread)
    }
    fn acknowledgement_evidence(&mut self, ticket: &crate::compaction::Ticket) -> Result<EvidenceId, process::Error> {
        self.active().map_err(process::Error::from)?; self.authority.acknowledgement_evidence(ticket)
    }
    fn completion_review(&mut self, ticket: &crate::compaction::Ticket, native_turn: &NativeTurnRef)
        -> Result<process::compact::FinalReview, process::Error> {
        self.active().map_err(process::Error::from)?; self.authority.completion_review(ticket, native_turn)
    }
}
