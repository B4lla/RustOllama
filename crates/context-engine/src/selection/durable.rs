//! Publish a validated selection revision to durable storage before
//! advancing the live session. The host owns the exclusive chat lease,
//! the authenticated store, staged content and reconciliation after I/O.
use super::{
    Event, Hint, Preview, Session, Undo,
    assembly::{ContentSource, Limits, PromptCodec, Rendered},
    checkpoint::{Head, Recovery, Store},
    compaction::{Prepared, SummaryStore},
};
use crate::{Activity, Binding, Budget, Error, Hash, Item, Ledger, idle};
use sha2::{Digest, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Ready,
    ReconciliationRequired,
}

/// No mutable escape hatch for the underlying Session. Read-only access is
/// denied after an ambiguous publication or a competing writer. Reload the
/// trusted durable head under a fresh host lease before continuing.
pub struct DurableSession {
    session: Session,
    head: Head,
    state: State,
}
impl DurableSession {
    /// Initial publication requires all referenced content to be staged
    /// already and the caller to own the chat lease.
    pub fn initialize(
        session: Session,
        content: &mut impl ContentSource,
        limits: Limits,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<Self, Error> {
        idle(activity)?;
        session.validate_active(&session.active_set(), &Default::default())?;
        session.verify_initial_content(content, limits)?;
        let head = session.save_checkpoint(store, None, activity)?;
        Ok(Self {
            session,
            head,
            state: State::Ready,
        })
    }
    pub fn recover(
        store: &mut impl Store,
        expected: &Recovery,
        activity: Activity,
    ) -> Result<Self, Error> {
        let session = Session::load_checkpoint(store, expected, activity)?;
        Ok(Self {
            session,
            head: expected.head,
            state: State::Ready,
        })
    }
    /// Last acknowledged head, not necessarily the latest durable head
    /// when reconciliation is required.
    pub fn acknowledged_head(&self) -> Head {
        self.head
    }
    pub fn state(&self) -> State {
        self.state
    }
    fn ready(&self) -> Result<(), Error> {
        if self.state != State::Ready {
            return Err(Error::Busy);
        }
        Ok(())
    }
    pub fn session(&self) -> Result<&Session, Error> {
        self.ready()?;
        Ok(&self.session)
    }
    pub fn record_rendered(
        &mut self,
        rendered: &Rendered,
        activity: Activity,
    ) -> Result<(), Error> {
        self.ready()?;
        self.session.record_rendered(rendered, activity)
    }

    /// Private bounded metadata copy. It retains the instance for validation
    /// of an existing preview, but is never exposed or dispatched.
    fn candidate(&self, activity: Activity) -> Result<Session, Error> {
        idle(activity)?;
        self.ready()?;
        if self.session.checkpoint(activity)?.head != self.head {
            return Err(Error::Stale);
        }
        let s = &self.session;
        Ok(Session {
            ledger: Ledger {
                scope: s.ledger.scope.clone(),
                binding: s.ledger.binding,
                budget: s.ledger.budget,
                items: s.ledger.items.clone(),
                current: s.ledger.current.clone(),
                receipt: s.ledger.receipt.clone(),
                undo: s.ledger.undo.clone(),
            },
            instance: s.instance,
            workspace_revision: s.workspace_revision,
            policy_revision: s.policy_revision,
            turn: s.turn,
            order: s.order.clone(),
            hints: s.hints.clone(),
            undo: s.undo.as_ref().map(|u| Undo {
                active: u.active.clone(),
                pins: u.pins.clone(),
            }),
            events: s.events.clone(),
        })
    }

    /// No fallible state transition after the CAS succeeds. If the store
    /// returns an error, even a lost acknowledgement, do not assume the
    /// write failed; block until the host reconciles the actual head.
    fn publish(
        &mut self,
        candidate: Session,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<Head, Error> {
        let record = candidate.checkpoint(activity)?;
        if self.head.revision.checked_add(1) != Some(record.head.revision) {
            return Err(Error::Stale);
        }
        if let Err(error) =
            store.compare_and_swap(&candidate.ledger.scope, Some(self.head), &record)
        {
            self.state = State::ReconciliationRequired;
            return Err(error);
        }
        self.head = record.head;
        self.session = candidate;
        Ok(self.head)
    }

    pub fn commit_selection(
        &mut self,
        preview: Preview,
        rendered: &Rendered,
        confirmed: bool,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<(Head, Event), Error> {
        let mut candidate = self.candidate(activity)?;
        let event = candidate.commit_rendered_selection(preview, rendered, confirmed, activity)?;
        let head = self.publish(candidate, store, activity)?;
        Ok((head, event))
    }

    /// Summary generation, independent review and staging have already
    /// occurred. Publish only after measured reduction and approval.
    /// Staged orphans are retained for authorized later cleanup.
    #[allow(clippy::too_many_arguments)]
    pub fn finish_compaction(
        &mut self,
        prepared: Prepared,
        content: &mut impl SummaryStore,
        codec: &mut impl PromptCodec,
        limits: Limits,
        confirmed: bool,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<(Head, Event), Error> {
        let mut candidate = self.candidate(activity)?;
        let event =
            candidate.finish_compaction(prepared, content, codec, limits, confirmed, activity)?;
        let head = self.publish(candidate, store, activity)?;
        Ok((head, event))
    }

    /// Original content must exist in the authorized store before publishing
    /// metadata. Verify its exact bytes and size; never create a dangling
    /// reference merely because a caller supplied a digest.
    #[allow(clippy::too_many_arguments)]
    pub fn append(
        &mut self,
        item: Item,
        hint: Hint,
        turn: u64,
        content: &mut impl ContentSource,
        max_bytes: usize,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<Head, Error> {
        let mut candidate = self.candidate(activity)?;
        let len = usize::try_from(item.bytes).map_err(|_| Error::Capacity)?;
        if len == 0 || len > max_bytes {
            return Err(Error::Capacity);
        }
        let bytes = content.read(&candidate.ledger.scope, &item, len)?;
        let digest: Hash = Sha256::digest(&bytes).into();
        if bytes.len() != len || digest != item.content {
            return Err(Error::Stale);
        }
        candidate.append(item, hint, turn, activity)?;
        self.publish(candidate, store, activity)
    }

    /// A policy/workspace transition that would invalidate protected active
    /// references is not silently persisted; the host must reconcile them.
    pub fn update_revision(
        &mut self,
        workspace: Hash,
        policy: Hash,
        turn: u64,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<Head, Error> {
        let mut candidate = self.candidate(activity)?;
        candidate.update_revision(workspace, policy, turn, activity)?;
        self.publish(candidate, store, activity)
    }
    pub fn rebind(
        &mut self,
        binding: Binding,
        budget: Budget,
        store: &mut impl Store,
        activity: Activity,
    ) -> Result<Head, Error> {
        let mut candidate = self.candidate(activity)?;
        candidate.rebind(binding, budget, activity)?;
        self.publish(candidate, store, activity)
    }
}
