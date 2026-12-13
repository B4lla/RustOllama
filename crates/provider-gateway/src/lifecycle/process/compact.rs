//! Codex-only, exclusive, manually approved native compaction of a parked
//! process. The shared compaction Gate remains unchanged for other adapters.
//! Native-owned auto configuration lives in thread open/resume, not here.
//! No host automatic RPC loop, credentials or subscription rotation.
use super::{
    Error, Process, READ_BYTES,
    reuse::{self, Parked},
};
use crate::codex::wire_v2::{
    self,
    compact::{Progress, Wire},
};
use crate::lifecycle::sessions::{Book, Checkpoint, Segment};
use crate::lifecycle::{Lease, Observation, Pool, State, Surface};
use crate::{AccountSnapshot, Negotiated, codex, compaction as c, framing};
use ai_domain::EvidenceId;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// Host-authenticated independent state after the correlated native terminal.
/// Context occupancy is never fabricated from the wire's total/last tokens.
pub struct FinalReview {
    pub live: c::Live,
    pub completion: c::Completion,
    pub worker: Observation,
    pub checkpoint: Checkpoint,
}
pub trait Host: wire_v2::Host {
    fn wire_thread(&mut self, thread: &codex::NativeThreadRef) -> Result<String, Error>;
    fn acknowledgement_evidence(&mut self, ticket: &c::Ticket) -> Result<EvidenceId, Error>;
    fn completion_review(
        &mut self,
        ticket: &c::Ticket,
        native_turn: &codex::NativeTurnRef,
    ) -> Result<FinalReview, Error>;
}

/// A separate maintenance lease must be explicitly admitted via Book.
/// This never grants a second simultaneous lease or dispatch claim.
impl Process {
    pub async fn compact_pinned(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        gate: &mut c::Gate,
        lease: Lease,
        reuse: reuse::Review,
        live: c::Live,
        approval: c::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        decoder: &wire_v2::Decoder,
        host: &mut impl Host,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(Segment, c::Event), Error> {
        let now = clock();
        pool.advance(now)?;
        // A stale request for another worker/run must not consume this one.
        if lease.worker != self.start.worker
            || self.parked.is_none()
            || !matches!(&pool.worker(lease.worker)?.state, State::Running(current) if current == &lease)
        {
            return Err(Error::State);
        }
        let mut active = None;
        let result = self
            .compact_inner(
                pool,
                book,
                gate,
                &lease,
                reuse,
                live,
                approval,
                account,
                negotiated,
                decoder,
                host,
                timeout_ms,
                &mut clock,
                &mut active,
            )
            .await;
        if result.is_err() {
            if let Some(ticket) = &active {
                let _ = gate.interrupt(clock(), pool, ticket);
            }
            self.discard_parked(pool, &lease);
        }
        result
    }

    async fn compact_inner(
        &mut self,
        pool: &mut Pool,
        book: &mut Book,
        gate: &mut c::Gate,
        lease: &Lease,
        reuse: reuse::Review,
        live: c::Live,
        approval: c::Review,
        account: &AccountSnapshot,
        negotiated: &Negotiated,
        decoder: &wire_v2::Decoder,
        host: &mut impl Host,
        timeout_ms: u64,
        clock: &mut impl FnMut() -> u64,
        active: &mut Option<c::Ticket>,
    ) -> Result<(Segment, c::Event), Error> {
        let now = clock();
        self.check_group()?;
        let parked = self.parked.as_ref().ok_or(Error::State)?;
        parked.check(now, lease, &reuse)?;
        let policy = parked.segment.policy_revision;
        pool.revalidate(now, lease, account, negotiated, policy)?;
        if self.closed
            || self.interrupted_io
            || self.connection.as_ref() != Some(parked.session.connection())
            || !matches!(self.child.try_wait(), Ok(None))
            || decoder.release() != self.start.release
            || live.session.release != self.start.release
            || live.session.surface != Surface::CodexAppServer
            || live.session.thread != parked.segment.thread
            || live.session.policy_revision != policy
            || live.session.native_session != parked.mapping.native
            || &live.lease != lease
            || approval.plan.action != Some(c::Action::Compact)
            || approval.plan.trigger != c::Trigger::Manual
            || live.evidence == reuse.observation.evidence
            || approval.evidence == reuse.observation.evidence
        {
            return Err(Error::Review);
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
            || reuse.observation.evidence == w.review.evidence
            || !Pool::check_observation(w, &reuse.observation)
        {
            return Err(Error::Review);
        }
        let pending = book.pending_run(w.thread.id()).ok_or(Error::State)?.clone();
        if pending.worker != lease.worker
            || pending.run != lease.run
            || pending.segment != parked.segment
            || book.native_ref(w.thread.id()) != Some(&parked.mapping)
        {
            return Err(Error::Review);
        }
        host.reacquire_retained_checkpoint(&parked.retention(), lease, now)
            .map_err(|_| Error::Review)?;
        reuse::review_parked_auth(pool, lease, parked, now, decoder, host)?;
        let native = parked.session.native_thread().ok_or(Error::State)?.clone();
        let raw = host.wire_thread(&native)?;
        if host.thread(&raw)? != native {
            return Err(Error::Review);
        }
        let now = clock();
        let deadline = lease
            .deadline_ms
            .min(reuse.expires_ms)
            .min(approval.expires_ms)
            .min(live.valid_until_ms);
        let budget = Self::budget(deadline, now, timeout_ms)?;
        let wall = tokio::time::Instant::now() + budget;
        let ticket = gate
            .dispatch(now, pool, &live, account, negotiated, approval)
            .map_err(|_| Error::Review)?;
        *active = Some(ticket.clone());
        Pool::record(pool.worker_mut(lease.worker)?, reuse.observation.clone());

        // Cancelled futures leave the I/O latch set, and the gate active.
        // The supervisor must physically stop/reconcile; never retry the RPC.
        self.interrupted_io = true;
        let mut parked = self.parked.take().ok_or(Error::State)?;
        let rpc = parked
            .session
            .begin(codex::Operation::CompactContext, account, negotiated, now)
            .map_err(|_| Error::Review)?;
        let mut wire = Wire::new(&raw, rpc.id())?;
        let bytes = wire.request()?;
        let now = clock();
        if now >= deadline {
            return Err(Error::Timeout);
        }
        pool.revalidate(now, lease, account, negotiated, policy)?;
        reuse::review_parked_auth(pool, lease, &parked, now, decoder, host)?;
        let input = self.input.as_mut().ok_or(Error::State)?;
        tokio::time::timeout_at(wall, async {
            input.write_all(&bytes).await?;
            input.flush().await
        })
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Io)?;

        let mut frames =
            framing::Decoder::new(framing::MAX_FRAME_BYTES).map_err(|_| Error::Limit)?;
        while wire.completed_turn().is_none() {
            let now = clock();
            if now >= deadline {
                return Err(Error::Timeout);
            }
            gate.advance(now, pool).map_err(|_| Error::Review)?;
            if !matches!(gate.phase(), c::Phase::Dispatched | c::Phase::Acknowledged) {
                return Err(Error::State);
            }
            pool.revalidate(now, lease, account, negotiated, policy)?;
            reuse::review_parked_auth(pool, lease, &parked, now, decoder, host)?;
            let mut chunk = [0; READ_BYTES];
            let out = self.output.as_mut().ok_or(Error::State)?;
            let n = tokio::time::timeout_at(wall, out.read(&mut chunk))
                .await
                .map_err(|_| Error::Timeout)?
                .map_err(|_| Error::Io)?;
            if n == 0 {
                return Err(Error::Disconnected);
            }
            let now = clock();
            if now >= deadline {
                return Err(Error::Timeout);
            }
            pool.revalidate(now, lease, account, negotiated, policy)?;
            reuse::review_parked_auth(pool, lease, &parked, now, decoder, host)?;
            let mut ack = false;
            let mut cause = None;
            let result = frames.push(&chunk[..n], |line| match wire.accept(line) {
                Ok(Progress::Ack) => {
                    ack = true;
                    Ok(())
                }
                Ok(Progress::Observation) => Ok(()),
                Err(error) => {
                    cause = Some(error);
                    Err(framing::Error::Consumer)
                }
            });
            if result.is_err() {
                return Err(cause.map_or(Error::Review, Error::Wire));
            }
            if ack {
                parked
                    .session
                    .reply(&rpc, codex::Reply::Read)
                    .map_err(|_| Error::Review)?;
                let evidence = host.acknowledgement_evidence(&ticket)?;
                if evidence == reuse.observation.evidence || evidence == live.evidence {
                    return Err(Error::Review);
                }
                gate.acknowledge(
                    clock(),
                    pool,
                    &live,
                    account,
                    negotiated,
                    &ticket,
                    1,
                    evidence,
                )
                .map_err(|_| Error::Review)?;
            }
        }
        if frames.pending_bytes() != 0 {
            return Err(Error::Review);
        }
        let native_turn = host.turn(wire.completed_turn().ok_or(Error::Review)?)?;
        parked
            .session
            .record_compaction_turn(native_turn.clone())
            .map_err(|_| Error::Review)?;
        let final_review = host.completion_review(&ticket, &native_turn)?;
        let now = clock();
        if now >= deadline {
            return Err(Error::Timeout);
        }
        pool.revalidate(now, lease, account, negotiated, policy)?;
        reuse::review_parked_auth(pool, lease, &parked, now, decoder, host)?;
        if final_review.completion.ticket != ticket
            || final_review.completion.terminal != c::Terminal::Completed
            || final_review.checkpoint.pending != pending
            || final_review.checkpoint.terminal_evidence != final_review.worker.evidence
            || !final_review.checkpoint.history_verified
            || final_review
                .checkpoint
                .native
                .as_ref()
                .is_none_or(|n| n.checkpoint == parked.mapping.checkpoint)
        {
            return Err(Error::Review);
        }
        let mapping = final_review
            .checkpoint
            .native
            .clone()
            .ok_or(Error::Review)?;
        let checkpoint_evidence = final_review.checkpoint.evidence.clone();
        let observation = final_review.worker.clone();
        let event = gate
            .complete(
                now,
                pool,
                &final_review.live,
                account,
                negotiated,
                final_review.completion,
                final_review.worker,
            )
            .map_err(|_| Error::Review)?;
        let segment = book.checkpoint(pool, now, final_review.checkpoint)?;
        if book.native_ref(segment.thread.id()) != Some(&mapping) {
            return Err(Error::Review);
        }
        self.parked = Some(Parked {
            previous: lease.clone(),
            session: parked.session,
            segment: segment.clone(),
            mapping,
            terminal: observation,
            checkpoint_evidence,
        });
        self.interrupted_io = false;
        self.persist_retention(book, now, host)?;
        *active = None;
        Ok((segment, event))
    }
}
