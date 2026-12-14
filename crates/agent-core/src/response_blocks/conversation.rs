//! Run-scoped conversation projection for a trusted host. Historical views
//! are read-only; only a live Harness turn can accept model frames.
use super::consumer::{AnswerError, CopyKind, QuestionView};
use super::{Block, Body, Content, Context, Error, Evidence, Key, Receipt, Store};
use crate::{Harness, Revision, questions};
use ai_domain::{EvidenceId, OwnerId, RunId, RunState};
use ai_tool_broker::Scope;
use std::collections::BTreeMap;

const MAX_TURNS: usize = 32;
const MAX_RUN_BYTES: usize = 8 * 1024 * 1024;

pub struct Conversation {
    pub(super) scope: Scope,
    pub(super) run: RunId,
    turns: BTreeMap<u32, Store>,
    frame: Option<(Context, String, super::stream::Frame)>,
    pub(super) delivery_route: Option<(questions::Key, super::delivery::Route)>,
    pub(super) delivery_receipts: BTreeMap<u32, super::delivery::Receipt>,
}
impl Conversation {
    pub fn new(h: &Harness) -> Result<Self, Error> {
        if h.scope.conversation.is_none() {
            return Err(Error::Scope);
        }
        Ok(Self {
            scope: h.scope.clone(),
            run: h.run.clone(),
            turns: BTreeMap::new(),
            frame: None,
            delivery_route: None,
            delivery_receipts: BTreeMap::new(),
        })
    }
    pub(super) fn host(&self, h: &Harness, user: &OwnerId) -> Result<(), Error> {
        if self.scope != h.scope || self.run != h.run || &self.scope.owner != user {
            return Err(Error::Scope);
        }
        Ok(())
    }
    fn active(&self, h: &Harness, elapsed_ms: u64) -> Result<u32, Error> {
        if h.state() != RunState::Model
            || elapsed_ms < h.elapsed
            || elapsed_ms >= h.limits.deadline_ms
        {
            return Err(Error::Stale);
        }
        h.turn.map(|t| t.id).ok_or(Error::Stale)
    }
    pub(super) fn store(&self, key: &Key, user: &OwnerId) -> Result<&Store, Error> {
        if &self.scope.owner != user
            || key.context.scope != self.scope
            || key.context.run != self.run
        {
            return Err(Error::Scope);
        }
        let s = self.turns.get(&key.context.turn).ok_or(Error::Stale)?;
        s.check_key(key)?;
        Ok(s)
    }
    fn ensure(&mut self, turn: u32, revision: Revision) -> Result<&mut Store, Error> {
        if !self.turns.contains_key(&turn) {
            if self.turns.len() >= MAX_TURNS {
                return Err(Error::Capacity);
            }
            let s = Store::new(Context {
                scope: self.scope.clone(),
                run: self.run.clone(),
                turn,
                workspace_revision: revision,
            })?;
            self.turns.insert(turn, s);
        }
        let s = self.turns.get_mut(&turn).ok_or(Error::Stale)?;
        if s.context.workspace_revision != revision {
            return Err(Error::Stale);
        }
        Ok(s)
    }
    /// IDs and revisions come from the trusted host. Model JSON contains
    /// only the proposed body. Never accepts output for a finished turn.
    #[allow(clippy::too_many_arguments)]
    pub fn ingest(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        elapsed_ms: u64,
        expected_turn: u32,
        block: &str,
        revision: u32,
        event: &str,
        raw: &str,
        catalog: &[Evidence],
    ) -> Result<Receipt, Error> {
        self.host(h, user)?;
        let turn = self.active(h, elapsed_ms)?;
        if turn != expected_turn {
            return Err(Error::Stale);
        }
        if raw.len() > super::MAX_WIRE {
            return Err(Error::Size);
        }
        // Conservative upper bound: serialized body plus literal fallback.
        // Leave the prior state unchanged when the run budget is exhausted.
        let retained: usize = self.turns.values().map(|s| s.bytes).sum();
        if retained
            .saturating_add(raw.len().saturating_mul(4))
            .saturating_add(1024)
            > MAX_RUN_BYTES
        {
            return Err(Error::Capacity);
        }
        let s = self.ensure(turn, h.revision)?;
        let key = Key {
            context: s.context.clone(),
            block: block.into(),
            revision,
        };
        s.ingest(key, event, raw, catalog, elapsed_ms)
    }
    /// One in-flight frame per conversation run. The trusted host binds the
    /// turn before the first byte; late chunks cannot target a newer turn.
    #[allow(clippy::too_many_arguments)]
    pub fn begin_frame(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        now: u64,
        turn: u32,
        block: &str,
        revision: u32,
        event: &str,
        deadline: u64,
    ) -> Result<(), Error> {
        self.host(h, user)?;
        if self.active(h, now)? != turn || deadline > h.limits.deadline_ms {
            return Err(Error::Stale);
        }
        if !super::id(block) || revision == 0 {
            return Err(Error::Schema);
        }
        if self
            .frame
            .as_ref()
            .is_some_and(|(ctx, _, _)| ctx.turn == turn)
        {
            return Err(Error::Conflict);
        }
        let ctx = Context {
            scope: self.scope.clone(),
            run: self.run.clone(),
            turn,
            workspace_revision: h.revision,
        };
        let key = Key {
            context: ctx.clone(),
            block: block.into(),
            revision,
        };
        let frame = super::stream::Frame::new(key, event.into(), now, deadline)?;
        self.frame = Some((ctx, event.into(), frame));
        Ok(())
    }
    fn frame_matches(
        &self,
        h: &Harness,
        user: &OwnerId,
        now: u64,
        turn: u32,
        event: &str,
    ) -> Result<(), Error> {
        self.host(h, user)?;
        if self.active(h, now)? != turn
            || !self.frame.as_ref().is_some_and(|(ctx, current, _)| {
                ctx.turn == turn && current == event && ctx.workspace_revision == h.revision
            })
        {
            return Err(Error::Stale);
        }
        Ok(())
    }
    // Keep host clock, identity and sequence explicit at this boundary.
    #[allow(clippy::too_many_arguments)]
    pub fn push_frame(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        now: u64,
        turn: u32,
        event: &str,
        sequence: u32,
        chunk: &[u8],
    ) -> Result<(), Error> {
        self.frame_matches(h, user, now, turn, event)?;
        self.frame
            .as_mut()
            .ok_or(Error::Stale)?
            .2
            .push(now, sequence, chunk)
    }
    pub fn finish_frame(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        now: u64,
        turn: u32,
        event: &str,
        catalog: &[Evidence],
    ) -> Result<Receipt, Error> {
        self.frame_matches(h, user, now, turn, event)?;
        let (_, _, frame) = self.frame.take().ok_or(Error::Stale)?;
        // Conservative bound even for a frame filled to its maximum size.
        let retained: usize = self.turns.values().map(|s| s.bytes).sum();
        if retained.saturating_add(super::MAX_WIRE * 4 + 1024) > MAX_RUN_BYTES {
            return Err(Error::Capacity);
        }
        let s = self.ensure(turn, h.revision)?;
        frame.finish(now, s, catalog)
    }
    pub fn cancel_frame(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        now: u64,
        turn: u32,
        event: &str,
    ) -> Result<Receipt, Error> {
        self.frame_matches(h, user, now, turn, event)?;
        let (_, _, frame) = self.frame.take().ok_or(Error::Stale)?;
        frame.cancel(self.ensure(turn, h.revision)?)
    }
    /// Projection of an already accepted broker request; no second model ask
    /// or answer path. One question instance may appear only once.
    pub fn attach_question(
        &mut self,
        h: &Harness,
        user: &OwnerId,
        elapsed_ms: u64,
        block: &str,
        event: &str,
    ) -> Result<Receipt, Error> {
        self.host(h, user)?;
        let (r, status, _, _) = h.question().ok_or(Error::Question)?;
        if h.state() != RunState::Model
            || status != questions::Status::Pending
            || elapsed_ms < h.elapsed
            || elapsed_ms < r.created_ms
            || elapsed_ms >= r.expires_ms
            || r.key.revision != h.revision
        {
            return Err(Error::Stale);
        }
        let retained: usize = self.turns.values().map(|s| s.bytes).sum();
        if retained.saturating_add(128 * 1024) > MAX_RUN_BYTES {
            return Err(Error::Capacity);
        }
        let s = self.ensure(r.key.turn, r.key.revision)?;
        let key = Key {
            context: s.context.clone(),
            block: block.into(),
            revision: 1,
        };
        s.attach_question(key, event, h)
    }
    /// Stable turn/block creation order. The returned reference cannot change
    /// the broker or the underlying store. Host authenticates every read.
    pub fn blocks(
        &self,
        user: &OwnerId,
        after_turn: u32,
        limit: usize,
    ) -> Result<Vec<&Block>, Error> {
        if &self.scope.owner != user {
            return Err(Error::Scope);
        }
        if !(1..=MAX_TURNS).contains(&limit) {
            return Err(Error::Bounds);
        }
        Ok(self
            .turns
            .iter()
            .filter(|(t, _)| **t > after_turn)
            .take(limit)
            .flat_map(|(_, s)| s.blocks())
            .collect())
    }
    pub fn copy(&self, key: &Key, user: &OwnerId, kind: CopyKind) -> Result<String, Error> {
        self.store(key, user)?.copy_payload(key, user, kind)
    }
    pub fn question(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &Harness,
        elapsed_ms: u64,
    ) -> Result<QuestionView, Error> {
        self.host(h, user)?;
        if elapsed_ms < h.elapsed {
            return Err(Error::Stale);
        }
        self.store(key, user)?
            .question_view(key, user, h, elapsed_ms)
    }
    #[allow(clippy::too_many_arguments)]
    pub fn answer(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &mut Harness,
        elapsed_ms: u64,
        version: u32,
        event: String,
        edits: Vec<questions::Edit>,
        submit: bool,
    ) -> Result<questions::Receipt, AnswerError> {
        self.host(h, user)?;
        self.store(key, user)?
            .edit_question(key, user, h, elapsed_ms, version, event, edits, submit)
    }
    /// Produce the one-shot trusted answer for context assembly. The host
    /// supplies fresh policy/evidence and checks adapter/task preconditions.
    /// No implicit provider delivery, retry or authorization.
    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        &self,
        key: &Key,
        user: &OwnerId,
        h: &mut Harness,
        elapsed_ms: u64,
        version: u32,
        policy: Revision,
        evidence: EvidenceId,
        confirmed: bool,
    ) -> Result<questions::Response, AnswerError> {
        self.host(h, user)?;
        let s = self.store(key, user)?;
        let b = s
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        let Content::Question { key: q, .. } = &b.content else {
            return Err(Error::Question.into());
        };
        let q = q.as_ref();
        if self
            .delivery_route
            .as_ref()
            .is_some_and(|(bound, _)| bound == q)
        {
            return Err(Error::Conflict.into());
        }
        Ok(h.resume_question(
            elapsed_ms,
            questions::Resume {
                key: q.clone(),
                version,
                current_revision: h.revision,
                current_policy: policy,
                evidence,
                preconditions_confirmed: confirmed,
            },
        )?)
    }
    /// Checklist presentation can change locally, never agent completion.
    pub fn check(
        &mut self,
        key: &Key,
        user: &OwnerId,
        item: &str,
        checked: bool,
    ) -> Result<(), Error> {
        self.store(key, user)?;
        self.turns
            .get_mut(&key.context.turn)
            .ok_or(Error::Stale)?
            .check(key, item, checked)
    }
    pub fn checked(&self, key: &Key, user: &OwnerId) -> Result<Vec<String>, Error> {
        self.store(key, user)?.checked(key)
    }
    pub fn visual(&self, key: &Key, user: &OwnerId) -> Result<&Body, Error> {
        let s = self.store(key, user)?;
        let b = s
            .blocks
            .get(&key.block)
            .filter(|b| b.key == *key)
            .ok_or(Error::Stale)?;
        match &b.content {
            Content::Visual(body) => Ok(body),
            _ => Err(Error::Question),
        }
    }
}
