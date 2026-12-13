//! Codex-only supervised retention of the physical child and protocol session.
//! One parked conversation, no multiplexing, no credential reuse across
//! accounts. Every new run requires Book admission and fresh host observation.
//! Parking is in-memory; after restart use ordinary explicit native recovery.
use super::{Error, Process, Transport};
use crate::codex::profile_journal::ParkIdentity;
use crate::codex::wire_v2::{
    self,
    auth_events::{ActiveReview, Fault},
};
use crate::lifecycle::dispatch::{CodexDispatch, NativeLink};
use crate::lifecycle::sessions::{Book, Checkpoint, NativeRef, ResumeReview, Segment};
use crate::lifecycle::{
    AccessReview, Admission, Digest, Lease, Observation, Pool, State, Surface, Uncertain,
};
use crate::{AccountSnapshot, Negotiated, codex};
use ai_domain::EvidenceId;

/// Independent host observation of the exact parked process AFTER the
/// new lease has been admitted. A quiet pipe by itself is not idle proof.
/// Never accept this structure directly from untrusted IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub previous: Lease,
    pub next: Lease,
    pub connection: codex::ConnectionId,
    pub checkpoint: Digest,
    pub history: Digest,
    pub observation: Observation,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub idle_verified: bool,
    pub exclusive_transport_verified: bool,
    pub no_unresolved_effects: bool,
    pub effective_configuration_verified: bool,
}
/// Exact transition supplied by the supervisor, never by provider IPC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Retention {
    pub previous: Lease,
    pub child: ParkIdentity,
    pub segment: Segment,
    pub checkpoint: Digest,
    pub terminal: EvidenceId,
    pub checkpoint_evidence: EvidenceId,
}
impl Retention {
    pub fn matches_review(&self, review: &crate::codex::profile_journal::ParkReview) -> bool {
        review.run == self.previous.run
            && review.child == self.child
            && review.account == self.segment.thread.binding().selection().account
            && review.evidence != self.terminal
            && review.evidence != self.checkpoint_evidence
    }
    pub fn matches_successor(&self, next: &Lease) -> bool {
        next.worker == self.previous.worker && next.run != self.previous.run
    }
}

pub(super) struct Parked {
    pub(super) previous: Lease,
    pub(super) session: codex::Session,
    pub(super) segment: Segment,
    pub(super) mapping: NativeRef,
    pub(super) terminal: Observation,
    pub(super) checkpoint_evidence: EvidenceId,
}
impl Parked {
    pub(super) fn retention(&self) -> Retention {
        Retention {
            previous: self.previous.clone(),
            child: ParkIdentity::from_connection(self.previous.worker, self.session.connection()),
            segment: self.segment.clone(),
            checkpoint: self.mapping.checkpoint,
            terminal: self.terminal.evidence.clone(),
            checkpoint_evidence: self.checkpoint_evidence.clone(),
        }
    }
    pub(super) fn check(&self, now: u64, lease: &Lease, review: &Review) -> Result<(), Error> {
        if review.previous != self.previous
            || &review.next != lease
            || lease.worker != self.previous.worker
            || lease.run == self.previous.run
            || &review.connection != self.session.connection()
            || review.checkpoint != self.mapping.checkpoint
            || review.history != self.segment.history
            || self.mapping.history != self.segment.history
            || review.observation.worker != lease.worker
            || review.observation.release != self.terminal.release
            || review.observation.profile_root != self.terminal.profile_root
            || review.observation.native_identity != self.terminal.native_identity
            || review.observation.policy_revision != self.terminal.policy_revision
            || review.observation.sequence <= self.terminal.sequence
            || review.observation.evidence == self.terminal.evidence
            || review.observation.evidence == self.checkpoint_evidence
            || review.observation.evidence == self.mapping.evidence
            || review.observed_ms > now
            || now >= review.expires_ms
            || review.expires_ms > lease.deadline_ms
            || !review.idle_verified
            || !review.exclusive_transport_verified
            || !review.no_unresolved_effects
            || !review.effective_configuration_verified
        {
            return Err(Error::Review);
        }
        Ok(())
    }
}
/// Quarantine only the exact old idle worker or exact new admitted lease.
/// Never touch another worker or a successor run after a stale call.
pub(super) fn quarantine_exact(pool: &mut Pool, lease: &Lease) {
    if let Ok(w) = pool.worker_mut(lease.worker) {
        if (matches!(&w.state, State::Running(current) if current == lease)
            || matches!(&w.state, State::Idle { .. }) && w.last_run == lease.run)
            && w.review.surface == Surface::CodexAppServer
        {
            Pool::quarantine(w, Uncertain::Ambiguous);
        }
    }
}
/// Revalidate the parked native connection against the new exact admitted
/// run, not the old checkpoint or old permission.
pub(super) fn review_parked_auth(
    pool: &Pool,
    lease: &Lease,
    parked: &Parked,
    now: u64,
    decoder: &wire_v2::Decoder,
    host: &mut impl wire_v2::Host,
) -> Result<(), Error> {
    let w = pool.worker(lease.worker)?;
    if w.last_run != lease.run
        || w.thread != parked.segment.thread
        || !matches!(&w.state, State::Running(current) if current == lease)
    {
        return Err(Error::State);
    }
    let review = ActiveReview {
        lease,
        connection: parked.session.connection(),
        thread: parked.session.thread(),
        identity: w.review.native_identity,
        profile: w.review.profile_root,
        release: w.review.release,
        policy: w.review.policy_revision,
        now_ms: now,
    };
    let fault = if now >= lease.deadline_ms {
        Some(Fault::LeaseInvalid)
    } else if decoder.release() != w.review.release
        || host.review_active_authentication(&review).is_err()
    {
        Some(Fault::HostReviewLost)
    } else {
        None
    };
    if let Some(fault) = fault {
        let _ = host.fence_active_authentication(&review, fault);
        return Err(Error::Review);
    }
    Ok(())
}

impl Process {
    pub(super) fn discard_parked(&mut self, pool: &mut Pool, lease: &Lease) {
        quarantine_exact(pool, lease);
        self.closed = true;
        self.parked.take();
        self.input.take();
        self.output.take();
        self.signal_failure();
    }

    pub(super) fn persist_retention(
        &mut self,
        book: &Book,
        now: u64,
        host: &mut impl wire_v2::Host,
    ) -> Result<(), Error> {
        let retention = self.parked.as_ref().ok_or(Error::State)?.retention();
        if self.parked_identity()? != retention.child {
            return Err(Error::Review);
        }
        host.persist_retained_checkpoint(&retention, book, now)
            .map_err(|_| Error::Review)
    }

    pub fn is_parked(&self) -> bool {
        self.parked.is_some() && !self.closed
    }

    /// In-process identity for the durable journal transition. Not proof
    /// of idle state or containment; the host must verify both separately.
    pub fn parked_identity(
        &mut self,
    ) -> Result<crate::codex::profile_journal::ParkIdentity, Error> {
        self.check_group()?;
        let parked = self.parked.as_ref().ok_or(Error::State)?;
        if self.closed
            || self.interrupted_io
            || self.connection.as_ref() != Some(parked.session.connection())
            || !matches!(self.child.try_wait(), Ok(None))
        {
            return Err(Error::Disconnected);
        }
        Ok(
            crate::codex::profile_journal::ParkIdentity::from_connection(
                parked.previous.worker,
                parked.session.connection(),
            ),
        )
    }

    /// The caller supplies independent terminal/idle and checkpoint evidence.
    /// No session is retained until BOTH Pool::finish and Book::checkpoint
    /// succeed. If checkpoint fails after the worker became idle, fence it.
    /// Consume the transport: approvals, history pages, quota, stream tracker,
    /// frame buffer and proof are never carried to the next lease.
    pub fn park_pinned(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        mut transport: Transport,
        observation: Observation,
        checkpoint: Checkpoint,
        decoder: &wire_v2::Decoder,
        host: &mut impl wire_v2::Host,
    ) -> Result<Segment, Error> {
        let previous = transport.lease().clone();
        if previous.worker != self.start.worker
            || self.parked.is_some()
            || self.connection.as_ref() != Some(transport.connection())
            || pool.worker(previous.worker)?.last_run != previous.run
        {
            return Err(Error::State);
        }
        let result = (|| {
            self.revalidate_pinned_auth(pool, &mut transport, now, decoder, host)?;
            transport.parkable(now, &checkpoint, &observation)?;
            let mapping = checkpoint.native.clone().ok_or(Error::Review)?;
            let checkpoint_evidence = checkpoint.evidence.clone();
            let session = transport.finish(pool, now, observation.clone())?;
            let segment = book.checkpoint(pool, now, checkpoint)?;
            if session.native_thread().is_none()
                || session.thread() != &segment.thread
                || book.native_ref(segment.thread.id()) != Some(&mapping)
            {
                return Err(Error::Review);
            }
            self.parked = Some(Parked {
                previous: previous.clone(),
                session,
                segment: segment.clone(),
                mapping,
                terminal: observation,
                checkpoint_evidence,
            });
            self.persist_retention(book, now, host)?;
            Ok(segment)
        })();
        if result.is_err() {
            self.discard_parked(pool, &previous);
        }
        result
    }

    /// Composed retained admission: stage Book and Pool, require the exact
    /// live journal claim and a fresh observation, then run the existing
    /// durable reacquire callback before returning a transport. No RPC is
    /// written by this method. A failed transition publishes quarantine,
    /// not an apparently idle worker whose child has been terminated.
    pub fn resume_retained<
        A: wire_v2::journal_host::Authority,
        S: crate::codex::profile_journal::AnchorStore,
    >(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        now: u64,
        run: ai_domain::RunId,
        access: AccessReview,
        resume: ResumeReview,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        frame_limit: usize,
        decoder: &wire_v2::Decoder,
        host: &mut wire_v2::journal_host::JournalHost<'_, A, S>,
        review: impl FnOnce(&Retention, &Lease) -> Result<Review, Error>,
    ) -> Result<Transport, Error> {
        pool.advance(now)?;
        #[cfg(any(target_os = "linux", windows))]
        if !self.has_pre_exec_gate() {
            return Err(Error::Review);
        }
        self.check_group()?;
        let parked = self.parked.as_ref().ok_or(Error::State)?;
        let retention = parked.retention();
        if self.closed
            || self.interrupted_io
            || self.connection.as_ref() != Some(parked.session.connection())
            || access.surface != Surface::CodexAppServer
            || access.binding != *retention.segment.thread.binding()
            || access.release != parked.terminal.release
            || access.profile_root != parked.terminal.profile_root
            || access.native_identity != parked.terminal.native_identity
            || access.policy_revision != retention.segment.policy_revision
            || resume.segment != retention.segment
            || resume.native != parked.mapping
            || resume.evidence == access.evidence
            || resume.evidence == retention.terminal
            || resume.evidence == retention.checkpoint_evidence
        {
            return Err(Error::Review);
        }
        host.verify_retained(&retention)?;
        let mut candidate_pool = pool.stage();
        let mut candidate_book = book.stage();
        let admission = candidate_book.admit(
            &mut candidate_pool,
            now,
            &retention.segment,
            run,
            access.clone(),
            account,
            negotiated,
            Some(resume),
            true,
        )?;
        let Admission::Reuse(lease) = admission else {
            return Err(Error::State);
        };
        if !retention.matches_successor(&lease) {
            return Err(Error::Review);
        }
        let observation = review(&retention, &lease)?;
        parked.check(now, &lease, &observation)?;
        if observation.observation.evidence == access.evidence {
            return Err(Error::Review);
        }
        let observed = observation.observation.clone();
        let result = self.reuse_pinned(
            &mut candidate_pool,
            &candidate_book,
            now,
            lease.clone(),
            observation,
            account,
            negotiated,
            retention.segment.policy_revision,
            frame_limit,
            decoder,
            host,
        );
        if result.is_err() {
            self.discard_parked(&mut candidate_pool, &lease);
            let _ = host.reject_successor(&retention, &lease, &observed, now);
        }
        *pool = candidate_pool;
        *book = candidate_book;
        result
    }

    /// Reuse is deliberately not automatic: Book::admit must already have
    /// returned Reuse for the checkpointed same conversation. The caller
    /// must verify idle/configuration/effects again and provide a fresh
    /// observation. No old approval, quota or verified thread proof is reused.
    /// The returned transport starts at Ready and must execute the pinned
    /// resume + fresh history pager before send_text_pinned can run.
    pub fn reuse_pinned(
        &mut self,
        pool: &mut Pool,
        book: &Book,
        now: u64,
        lease: Lease,
        review: Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        policy: Digest,
        frame_limit: usize,
        decoder: &wire_v2::Decoder,
        host: &mut impl wire_v2::Host,
    ) -> Result<Transport, Error> {
        pool.advance(now)?;
        if lease.worker != self.start.worker
            || self.parked.is_none()
            || !matches!(&pool.worker(lease.worker)?.state, State::Running(current) if current == &lease)
        {
            return Err(Error::State);
        }
        let result = (|| {
            // Validate before claiming a dispatcher or taking the session.
            crate::framing::Decoder::new(frame_limit).map_err(|_| Error::Limit)?;
            pool.revalidate(now, &lease, account, negotiated, policy)?;
            self.check_group()?;
            let parked = self.parked.as_ref().ok_or(Error::State)?;
            parked.check(now, &lease, &review)?;
            if self.closed
                || self.interrupted_io
                || self.connection.as_ref() != Some(parked.session.connection())
                || !matches!(self.child.try_wait(), Ok(None))
            {
                return Err(Error::Disconnected);
            }
            let w = pool.worker(lease.worker)?;
            if w.review.surface != Surface::CodexAppServer
                || w.review.release != self.start.release
                || w.review.profile_root != self.start.profile_root
                || w.thread != parked.segment.thread
                || w.last_evidence.as_ref() != Some(&parked.terminal.evidence)
                || w.dispatch_claimed
                || w.maintenance.is_some()
                || w.uncertain
                || review.observation.evidence == w.review.evidence
                || !Pool::check_observation(w, &review.observation)
            {
                return Err(Error::Review);
            }
            let pending = book.pending_run(w.thread.id()).ok_or(Error::State)?;
            if pending.worker != lease.worker
                || pending.run != lease.run
                || pending.segment != parked.segment
                || book.native_ref(w.thread.id()) != Some(&parked.mapping)
            {
                return Err(Error::Review);
            }
            host.reacquire_retained_checkpoint(&parked.retention(), &lease, now)
                .map_err(|_| Error::Review)?;
            review_parked_auth(pool, &lease, parked, now, decoder, host)?;
            let mut parked = self.parked.take().ok_or(Error::State)?;
            let protocol = parked.session.native_thread().ok_or(Error::State)?.clone();
            parked.session.prepare_resume().map_err(|_| Error::State)?;
            let link = NativeLink {
                protocol,
                mapping: parked.mapping,
            };
            let dispatch = CodexDispatch::open(
                pool,
                book,
                now,
                lease.clone(),
                parked.session,
                Some(&link),
                account,
                negotiated,
                policy,
            )
            .map_err(|_| Error::Review)?;
            let transport = Transport::new(dispatch, frame_limit)?;
            // The new positive observation advances the worker's sequence;
            // subsequent terminal observations must be strictly newer.
            let w = pool.worker_mut(lease.worker)?;
            Pool::record(w, review.observation);
            Ok(transport)
        })();
        if result.is_err() {
            self.discard_parked(pool, &lease);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;
    use crate::lifecycle::WorkerId;
    use crate::{
        AccountId, AccountKey, AccountState, Billing, Binding, Capabilities, Mode, ModelId,
        NegotiationId, ProviderId, Scope, Selection, ThreadBinding, ThreadId, ThreadOrigin,
    };
    use ai_domain::{ConversationId, OwnerId, RunId, Support, Version, WorkspaceId};
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn fixture() -> (Parked, Lease, Review, AccountSnapshot, Negotiated) {
        let owner = OwnerId::parse("owner").unwrap();
        let scope = Scope {
            owner: owner.clone(),
            workspace: WorkspaceId::parse("workspace").unwrap(),
            project: None,
            conversation: ConversationId::parse("chat").unwrap(),
        };
        let key = AccountKey {
            owner,
            provider: ProviderId::parse("codex").unwrap(),
            account: AccountId::parse("account").unwrap(),
        };
        let model = ModelId::parse("model").unwrap();
        let account = AccountSnapshot {
            key: key.clone(),
            scope: scope.clone(),
            state: AccountState::Active,
            billing: Billing::Subscription,
            valid_until_ms: 1000,
        };
        let negotiated = Negotiated {
            account: key.clone(),
            model: model.clone(),
            revision: NegotiationId::parse("rev").unwrap(),
            contract: Version::V1,
            valid_until_ms: 1000,
            capabilities: Capabilities {
                agent: Support::Supported,
                resume: Support::Supported,
                ..Capabilities::default()
            },
            efforts: vec![],
        };
        let b = Binding::admit(
            Selection {
                scope,
                account: key,
                model,
                mode: Mode::NativeAgent,
                effort: None,
            },
            &account,
            &negotiated,
            0,
        )
        .unwrap();
        let binding =
            ThreadBinding::new(ThreadId::parse("thread").unwrap(), b, ThreadOrigin::New).unwrap();
        let connection = codex::ConnectionId::parse("connection").unwrap();
        let thread = codex::NativeThreadRef::parse("native-thread").unwrap();
        let turn = codex::NativeTurnRef::parse("turn-old").unwrap();
        let mut session = codex::Session::new(connection.clone(), binding.clone(), None).unwrap();
        for (op, reply) in [
            (codex::Operation::Initialize, codex::Reply::Initialized),
            (
                codex::Operation::StartThread,
                codex::Reply::Thread(thread.clone()),
            ),
            (
                codex::Operation::StartTurn,
                codex::Reply::Turn(turn.clone()),
            ),
        ] {
            let ticket = session.begin(op, &account, &negotiated, 1).unwrap();
            session.reply(&ticket, reply).unwrap();
            if op == codex::Operation::Initialize {
                session.initialized_sent(&connection).unwrap();
            }
        }
        session
            .finish_turn(&connection, &thread, &turn, codex::Outcome::Completed)
            .unwrap();
        let worker = WorkerId {
            epoch: [1; 32],
            id: 1,
        };
        let previous = Lease {
            worker,
            run: RunId::parse("previous").unwrap(),
            deadline_ms: 20,
        };
        let lease = Lease {
            worker,
            run: RunId::parse("next").unwrap(),
            deadline_ms: 60,
        };
        let terminal = Observation {
            worker,
            release: [2; 32],
            profile_root: [3; 32],
            native_identity: [4; 32],
            policy_revision: [5; 32],
            sequence: 2,
            evidence: ev("terminal"),
        };
        let segment = Segment {
            thread: binding.clone(),
            workspace_revision: [6; 32],
            policy_revision: [5; 32],
            history: [7; 32],
            generation: 1,
        };
        let mapping = NativeRef {
            thread: binding.id().clone(),
            native: [8; 32],
            profile: [3; 32],
            identity: [4; 32],
            checkpoint: [9; 32],
            history: [7; 32],
            evidence: ev("mapping"),
        };
        let review = Review {
            previous: previous.clone(),
            next: lease.clone(),
            connection,
            checkpoint: mapping.checkpoint,
            history: segment.history,
            observation: Observation {
                sequence: 3,
                evidence: ev("reuse"),
                ..terminal.clone()
            },
            observed_ms: 21,
            expires_ms: 40,
            idle_verified: true,
            exclusive_transport_verified: true,
            no_unresolved_effects: true,
            effective_configuration_verified: true,
        };
        (
            Parked {
                previous,
                session,
                segment,
                mapping,
                terminal,
                checkpoint_evidence: ev("checkpoint"),
            },
            lease,
            review,
            account,
            negotiated,
        )
    }
    #[test]
    fn retention_is_bound_to_child_account_and_successor() {
        let (p, next, _, account, _) = fixture();
        let transition = p.retention();
        let mut review = crate::codex::profile_journal::ParkReview {
            account: account.key,
            generation: 1,
            run: p.previous.run.clone(),
            child: transition.child,
            evidence: ev("park-review"),
            observed_ms: 21,
            expires_ms: 40,
            idle_verified: true,
            exclusive_child_verified: true,
            effects_resolved: true,
            checkpoint_verified: true,
            registry_verified: true,
        };
        assert!(transition.matches_review(&review));
        assert!(transition.matches_successor(&next));
        assert!(!transition.matches_successor(&p.previous));
        review.child.worker_id += 1;
        assert!(!transition.matches_review(&review));
        review.child = transition.child;
        review.evidence = transition.terminal.clone();
        assert!(!transition.matches_review(&review));
    }
    #[test]
    fn exact_checkpoint_and_fresh_observation_required() {
        let (p, l, r, _, _) = fixture();
        assert!(p.check(22, &l, &r).is_ok());
        let mut changed = r.clone();
        changed.checkpoint = [1; 32];
        assert!(p.check(22, &l, &changed).is_err());
        let mut changed = r.clone();
        changed.observation.evidence = p.checkpoint_evidence.clone();
        assert!(p.check(22, &l, &changed).is_err());
        let mut changed = r.clone();
        changed.observation.sequence = 2;
        assert!(p.check(22, &l, &changed).is_err());
        assert!(p.check(40, &l, &r).is_err());
    }
    #[test]
    fn no_cross_worker_account_or_ambiguous_effect_reuse() {
        let (p, l, r, _, _) = fixture();
        let mut other = l.clone();
        other.worker.id += 1;
        assert!(p.check(22, &other, &r).is_err());
        let mut changed = r.clone();
        changed.observation.native_identity = [8; 32];
        assert!(p.check(22, &l, &changed).is_err());
        let mut changed = r.clone();
        changed.no_unresolved_effects = false;
        assert!(p.check(22, &l, &changed).is_err());
        let mut changed = r;
        changed.exclusive_transport_verified = false;
        assert!(p.check(22, &l, &changed).is_err());
    }
    #[test]
    fn reused_protocol_preserves_rpc_ids_and_rejects_repeated_turn_id() {
        let (mut p, _, _, account, negotiated) = fixture();
        p.session.prepare_resume().unwrap();
        assert_eq!(p.session.phase(), codex::Phase::Ready);
        assert!(
            p.session
                .begin(codex::Operation::StartTurn, &account, &negotiated, 22)
                .is_err()
        );
        let ticket = p
            .session
            .begin(codex::Operation::ResumeThread, &account, &negotiated, 22)
            .unwrap();
        assert_eq!(ticket.id(), 4);
        let native = p.session.native_thread().unwrap().clone();
        p.session
            .reply(&ticket, codex::Reply::Thread(native))
            .unwrap();
        let ticket = p
            .session
            .begin(codex::Operation::StartTurn, &account, &negotiated, 22)
            .unwrap();
        assert_eq!(ticket.id(), 5);
        assert!(
            p.session
                .reply(
                    &ticket,
                    codex::Reply::Turn(codex::NativeTurnRef::parse("turn-old").unwrap())
                )
                .is_err()
        );
    }
    #[test]
    fn cannot_prepare_resume_twice_or_while_disconnected() {
        let (mut p, _, _, _, _) = fixture();
        p.session.prepare_resume().unwrap();
        assert!(p.session.prepare_resume().is_err());
        p.session.disconnect();
        assert!(p.session.prepare_resume().is_err());
    }
}
