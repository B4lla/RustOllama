//! One listener and one exclusive Codex controller mode for an owning
//! principal. The actual ActiveRun/F01/attachment leases stay with that
//! principal; this is not a process launcher or multi-run dispatcher.
use super::*;
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_runtime as wire,
};
use std::time::Duration;
#[derive(Debug)]
pub enum HostError {
    Runtime(Error),
    Control(ControlError),
}
impl From<Error> for HostError {
    fn from(e: Error) -> Self {
        Self::Runtime(e)
    }
}
impl From<ControlError> for HostError {
    fn from(e: ControlError) -> Self {
        Self::Control(e)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Active,
    Maintenance,
    Attachments,
}
enum Controller<'a> {
    Active(controls::Endpoint),
    Maintenance(maintenance::Endpoint),
    #[cfg(feature = "codex-attachment-service")]
    Attachments(attachments::Endpoint<'a>),
    // Keep lifetime even in the feature-minimal build.
    #[cfg(not(feature = "codex-attachment-service"))]
    Marker(std::marker::PhantomData<&'a ()>),
}
impl Controller<'_> {
    fn high_water(&self) -> u64 {
        match self {
            Self::Active(e) => e.high_water(),
            Self::Maintenance(e) => e.high_water(),
            #[cfg(feature = "codex-attachment-service")]
            Self::Attachments(e) => e.high_water(),
            #[cfg(not(feature = "codex-attachment-service"))]
            Self::Marker(_) => u64::MAX,
        }
    }
    fn pending(&self) -> bool {
        match self {
            Self::Active(e) => e.pending().is_some(),
            Self::Maintenance(e) => e.pending().is_some(),
            #[cfg(feature = "codex-attachment-service")]
            Self::Attachments(e) => e.pending().is_some(),
            #[cfg(not(feature = "codex-attachment-service"))]
            Self::Marker(_) => true,
        }
    }
    fn dispatch(&mut self, uid: u32, r: wire::Request, now: u64) -> wire::Reply {
        match self {
            Self::Active(e) => e.dispatch(uid, r, now),
            Self::Maintenance(e) => e.dispatch(uid, r, now),
            #[cfg(feature = "codex-attachment-service")]
            Self::Attachments(e) => e.dispatch(uid, r, now),
            #[cfg(not(feature = "codex-attachment-service"))]
            Self::Marker(_) => wire::Reply {
                version: wire::VERSION,
                sequence: r.sequence,
                code: wire::Code::Unavailable as i32,
                ..Default::default()
            },
        }
    }
}
fn next_revision(high: u64) -> Result<u64, Error> {
    high.checked_add(1)
        .filter(|n| *n < u64::MAX)
        .ok_or(Error::Binding)
}
pub struct HostedRuntime<'a> {
    listener: Listener,
    history: Option<super::history::Endpoint>,
    controller: Controller<'a>,
    expected: ExpectedBinding,
    reconcile: bool,
    published_terminal: bool,
    closed: bool,
    worker: Option<pg::lifecycle::WorkerId>,
}
impl<'a> HostedRuntime<'a> {
    /// Bind under the existing instance lease, not an arbitrary supplied
    /// directory. A random nonzero initial revision fences a previous
    /// local endpoint lifetime; subsequent transitions never reset it.
    pub fn bind(db: &Instance, expected: ExpectedBinding, now: u64) -> Result<Self, HostError> {
        let mut bytes = [0u8; 8];
        getrandom::fill(&mut bytes).map_err(|_| Error::Binding)?;
        let seed = (u64::from_le_bytes(bytes) >> 1).max(1);
        let controller =
            Controller::Active(controls::Endpoint::new_seeded(expected.clone(), now, seed)?);
        let listener = Listener::bind_provider_runtime(db.instance_directory())?;
        Ok(Self {
            listener,
            history: None,
            controller,
            expected,
            reconcile: false,
            published_terminal: false,
            closed: false,
            worker: None,
        })
    }
    /// Product composition on one retained instance. History is an exact
    /// local conversation grant, not permission to invoke the provider.
    pub async fn bind_with_history(
        db: std::sync::Arc<Instance>, expected: ExpectedBinding, now: u64,
    ) -> Result<Self, HostError> {
        let mut host = Self::bind(&db, expected, now)?;
        host.history = Some(super::history::Endpoint::bind(db, &host.expected).await?);
        Ok(host)
    }
    /// Service the local composer separately from provider IPC and effects.
    /// Useful while reviewing retained maintenance/attachments or displaying
    /// the published terminal. Never borrow another instance or conversation.
    pub async fn serve_history_once(
        &self, db: &Instance, clock: impl FnMut()->u64,
    ) -> Result<bool,HostError>{
        if self.closed || self.reconcile {return Err(Error::Binding.into());}
        let Some(history)=&self.history else{return Ok(false);};
        if !history.same_instance(db){return Err(Error::Scope.into());}
        Ok(history.serve(&self.expected,clock).await?)
    }
    pub fn reconciliation_required(&self) -> bool {
        self.reconcile
    }
    pub fn closed(&self) -> bool {
        self.closed
    }
    pub fn terminal_published(&self) -> bool {
        self.published_terminal
    }
    /// Pin only after an exact canonical/native review. Worker identities
    /// include the runtime epoch; a recycled numeric ID cannot match.
    fn pin_worker(&mut self, worker: pg::lifecycle::WorkerId) -> Result<(), Error> {
        if self.worker.is_some_and(|w| w != worker) {
            return Err(Error::Binding);
        }
        self.worker = Some(worker);
        Ok(())
    }
    fn seal(&mut self) {
        self.reconcile = true;
        drop(self.history.take());
        if let Controller::Active(e) = &mut self.controller {
            let _ = e.invalidate();
        }
    }
    pub fn mode(&self) -> Mode {
        match &self.controller {
            Controller::Active(_) => Mode::Active,
            Controller::Maintenance(_) => Mode::Maintenance,
            #[cfg(feature = "codex-attachment-service")]
            Controller::Attachments(_) => Mode::Attachments,
            #[cfg(not(feature = "codex-attachment-service"))]
            Controller::Marker(_) => Mode::Active,
        }
    }
    /// The typed mutable accessor never exposes another mode. It is for
    /// the trusted owner executing existing typed operations; no IPC code
    /// can change the enum or create a new listener through this API.
    pub fn active(&mut self) -> Option<&mut controls::Endpoint> {
        if self.closed || self.reconcile || self.published_terminal {
            return None;
        }
        if let Controller::Active(e) = &mut self.controller {
            Some(e)
        } else {
            None
        }
    }
    pub fn maintenance(&mut self) -> Option<&mut maintenance::Endpoint> {
        if self.closed || self.reconcile {
            return None;
        }
        if let Controller::Maintenance(e) = &mut self.controller {
            Some(e)
        } else {
            None
        }
    }
    #[cfg(feature = "codex-attachment-service")]
    pub fn attachments(&mut self) -> Option<&mut attachments::Endpoint<'a>> {
        if self.closed || self.reconcile {
            return None;
        }
        if let Controller::Attachments(e) = &mut self.controller {
            Some(e)
        } else {
            None
        }
    }
    pub async fn enter_maintenance<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        maintenance_run: RunId,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        nonce: [u8; 32],
        clock: impl FnMut() -> u64,
    ) -> Result<(), HostError> {
        if self.closed
            || self.reconcile
            || !self.published_terminal
            || self.mode() != Mode::Active
            || self.controller.pending()
        {
            return Err(Error::Busy.into());
        }
        if self.worker != Some(run.worker()) {
            return Err(Error::Binding.into());
        }
        let seed = next_revision(self.controller.high_water())?;
        let next = maintenance::Endpoint::prepare(
            db,
            &self.expected,
            maintenance_run,
            run,
            decoder,
            nonce,
            seed,
            clock,
        )
        .await?;
        self.controller = Controller::Maintenance(next);
        Ok(())
    }
    #[cfg(feature = "codex-attachment-service")]
    pub fn enter_attachments(
        &mut self,
        batch: ai_domain::JobId,
        plan: attachments::SavedAttachments<'a>,
        now: u64,
    ) -> Result<(), HostError> {
        if self.closed
            || self.reconcile
            || self.published_terminal
            || self.mode() != Mode::Active
            || self.controller.pending()
            || plan.expected() != &self.expected
        {
            return Err(Error::Binding.into());
        }
        let seed = next_revision(self.controller.high_water())?;
        self.controller =
            Controller::Attachments(attachments::Endpoint::new(batch, plan, seed, now)?);
        Ok(())
    }
    /// Explicit local transition only, never automatic fallback after an
    /// attachment/compaction failure. An outstanding plan requires explicit
    /// discard. A fresh exact ActiveRun is revalidated before publication.
    pub async fn enter_active<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        expected: ExpectedBinding,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        discard_confirmed: bool,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), HostError> {
        if self.closed
            || self.reconcile
            || self.history.as_ref().is_some_and(|h|!h.same_instance(db))
            || self.controller.pending()
            || expected.session != self.expected.session
            || expected.account != self.expected.account
            || self.published_terminal && expected.run == self.expected.run
        {
            return Err(Error::Binding.into());
        }
        let has_plan = match &self.controller {
            Controller::Maintenance(e) => e.has_plan(),
            #[cfg(feature = "codex-attachment-service")]
            Controller::Attachments(e) => e.has_plan(),
            _ => false,
        };
        if has_plan && !discard_confirmed {
            return Err(Error::Binding.into());
        }
        let seed = next_revision(self.controller.high_water())?;
        let mut next = controls::Endpoint::new_seeded(expected.clone(), clock(), seed)?;
        next.sample(db, run, decoder, &mut clock).await?;
        self.pin_worker(run.worker())?;
        self.controller = Controller::Active(next);
        self.expected = expected;
        self.published_terminal = false;
        Ok(())
    }
    /// One product-facing active tick on the already admitted and bound
    /// native owner. There is no worker creation or hidden task. A terminal
    /// receipt is not polled again. The caller retains cleanup authority.
    pub async fn drive_active<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &mut Decoder,
        confirmation: &mut impl controls::Confirmation,
        mut clock: impl FnMut() -> u64,
    ) -> Result<ActiveTick, HostError> {
        if self.closed || self.reconcile || self.mode() != Mode::Active {
            return Err(Error::Busy.into());
        }
        if self.published_terminal {
            let _ = self.serve_history_once(db, &mut clock).await?;
            return Ok(ActiveTick::TerminalPublished);
        }
        if self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Scope.into());
        }
        let uid = linux::local_uid()?;
        let live = resolve(db, uid, &self.expected, run, decoder, &mut clock, true).await;
        let live = match live {
            Ok(v) => v,
            Err(e) => {
                self.seal();
                return Err(e.into());
            }
        };
        self.pin_worker(run.worker())?;
        let terminal = live.receipt().is_some_and(|r| r.terminal().is_some());
        // poll_pinned has its own internal bounded read. Do not externally
        // cancel it with a select/timeout; interrupted I/O is uncertain.
        let poll = if terminal {
            None
        } else {
            match poll_recorded(db, uid, &self.expected, run, decoder, 20, &mut clock).await {
                Ok(p) => Some(p),
                Err(e) => {
                    self.seal();
                    return Err(e.into());
                }
            }
        };
        // A history append never dispatches anything. Sample the live
        // provider after the bounded composer exchange, not before.
        if let Err(e)=self.serve_history_once(db,&mut clock).await {
            self.seal();return Err(e);
        }
        let sample = match &mut self.controller {
            Controller::Active(e) => e.sample(db, run, decoder, &mut clock).await,
            _ => return Err(Error::Binding.into()),
        };
        if let Err(e) = sample {
            self.seal();
            return Err(e.into());
        }
        let handled = self.serve_one(20, &mut clock).await?;
        let pending = match &self.controller {
            Controller::Active(e) => e.pending().cloned(),
            _ => None,
        };
        if let Some(intent) = pending {
            let mut nonce = [0u8; 32];
            getrandom::fill(&mut nonce).map_err(|_| Error::Binding)?;
            let result = match &mut self.controller {
                Controller::Active(e) => {
                    e.execute(
                        &intent,
                        confirmation,
                        db,
                        run,
                        decoder,
                        2_000,
                        nonce,
                        &mut clock,
                    )
                    .await
                }
                _ => return Err(Error::Binding.into()),
            };
            match result {
                Ok(ticket) => return Ok(ActiveTick::Effect { ticket, poll }),
                Err(Error::ReconciliationRequired) => {
                    self.seal();
                    return Err(Error::ReconciliationRequired.into());
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(ActiveTick::Observed { poll, handled })
    }
    /// The caller reviews the final content separately from display. A
    /// completed provider receipt alone is not a canonical terminal event.
    pub async fn review_terminal<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        expected_sequence: u64,
        store_text: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<TerminalPlan, HostError> {
        if self.closed
            || self.reconcile
            || self.published_terminal
            || self.mode() != Mode::Active
            || self.controller.pending()
        {
            return Err(Error::Busy.into());
        }
        let uid = linux::local_uid()?;
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| Error::Binding)?;
        let plan = prepare_terminal(
            db,
            uid,
            &self.expected,
            run,
            decoder,
            expected_sequence,
            store_text,
            nonce,
            clock,
        )
        .await?;
        self.pin_worker(run.worker())?;
        Ok(plan)
    }
    /// Seal control before the terminal transaction. A lost commit reply
    /// must be reconciled from F01, never retried automatically.
    pub async fn publish_terminal<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        plan: TerminalPlan,
        confirmation: PromptConfirmation,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        clock: impl FnMut() -> u64,
    ) -> Result<ImportedHistory, HostError> {
        if self.closed
            || self.reconcile
            || self.published_terminal
            || self.mode() != Mode::Active
            || self.controller.pending()
            || plan.expected != self.expected
            || self.worker != Some(run.worker())
        {
            return Err(Error::Binding.into());
        }
        let uid = linux::local_uid()?;
        self.seal();
        let result = persist_terminal(db, uid, plan, confirmation, run, decoder, clock).await?;
        self.published_terminal = true;
        self.reconcile = false;
        Ok(result)
    }
    /// Retain the completed child only after the canonical terminal has
    /// committed. Physical checkpoint evidence remains host-supplied.
    pub fn park_completed<A: Authority, S: AnchorStore>(
        &mut self,
        run: &mut ActiveRun<'_, A, S>,
        observation: pg::lifecycle::Observation,
        checkpoint: pg::lifecycle::sessions::Checkpoint,
        decoder: &Decoder,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), HostError> {
        if self.closed
            || self.reconcile
            || !self.published_terminal
            || self.mode() != Mode::Active
            || self.controller.pending()
            || self.worker != Some(run.worker())
            || run.lease().run != self.expected.run
            || run.segment().generation != self.expected.runtime_generation
        {
            return Err(Error::Binding.into());
        }
        let now = clock();
        let live = run.review_live_usage(now, decoder).map_err(Error::from)?;
        if live.receipt().is_none_or(|r| r.terminal().is_none())
            || live.route().profile() != self.expected.profile_root
            || live.route().binding().selection().account.account.as_str()
                != self.expected.account.id
        {
            return Err(Error::Binding.into());
        }
        // Seal cached IPC before moving the physical transport. On error
        // the owner remains in reconciliation, not a second park attempt.
        self.seal();
        run.park(now, observation, checkpoint, decoder)
            .map_err(Error::from)?;
        let retained = run
            .review_retained_route(clock(), decoder)
            .map_err(Error::from)?;
        if retained.retention.previous.run != self.expected.run
            || retained.native != *live.route().native()
            || retained.mapping.profile != self.expected.profile_root
        {
            return Err(Error::ReconciliationRequired.into());
        }
        self.expected.runtime_generation = retained.retention.segment.generation;
        self.reconcile = false;
        Ok(())
    }
    /// Execute the retained maintenance intent and publish its distinct
    /// canonical terminal. No fake chat turn or token receipt is written.
    #[allow(clippy::too_many_arguments)]
    pub async fn complete_maintenance<
        A: Authority + pg::lifecycle::process::compact::Host,
        S: AnchorStore,
    >(
        &mut self,
        db: &Instance,
        intent: &maintenance::Intent,
        confirmation: &mut impl maintenance::Confirmation,
        run: &mut ActiveRun<'_, A, S>,
        gate: &mut pg::compaction::Gate,
        access: pg::lifecycle::AccessReview,
        resume: pg::lifecycle::sessions::ResumeReview,
        decoder: &Decoder,
        expected_sequence: u64,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
        review: impl FnOnce(
            &pg::lifecycle::process::reuse::Retention,
            &pg::lifecycle::Lease,
        ) -> Result<
            (
                pg::lifecycle::process::reuse::Review,
                pg::compaction::Live,
                pg::compaction::Review,
            ),
            pg::lifecycle::process::Error,
        >,
    ) -> Result<CompactResult, HostError> {
        if self.closed
            || self.reconcile
            || !self.published_terminal
            || self.mode() != Mode::Maintenance
            || self.worker != Some(run.worker())
            || intent.session() != &self.expected.session
            || intent.previous_run() != &self.expected.run
        {
            return Err(Error::Binding.into());
        }
        let uid = linux::local_uid()?;
        let at = clock();
        let route = run
            .review_retained_route(at, decoder)
            .map_err(Error::from)?;
        retained_binding(
            db,
            uid,
            &self.expected,
            &route,
            intent.maintenance_run(),
            at,
        )
        .await?;
        let binding = ai_persistence::ProviderMaintenance {
            session: &self.expected.session,
            account: &self.expected.account,
            capability_revision: self.expected.capability_revision,
            native: route.native.as_str(),
            previous: &self.expected.run,
            run: intent.maintenance_run(),
            expected_sequence,
        };
        db.review_provider_maintenance(uid, &binding, at)
            .await
            .map_err(Error::from)?;
        // Seal before native maintenance. Only a fully verified result
        // and canonical transaction can reopen transitions.
        self.reconcile = true;
        let mut result = match &mut self.controller {
            Controller::Maintenance(e) => {
                e.execute(
                    intent,
                    confirmation,
                    db,
                    run,
                    gate,
                    access,
                    resume,
                    decoder,
                    timeout_ms,
                    &mut clock,
                    review,
                )
                .await?
            }
            _ => return Err(Error::Binding.into()),
        };
        let now = clock();
        let retained = run
            .review_retained_route(now, decoder)
            .map_err(Error::from)?;
        if !matches!(
            result.outcome,
            "completed" | "completed_unmeasured" | "no_reduction"
        ) || retained.retention.previous.run != *intent.maintenance_run()
            || retained.native != route.native
            || retained.mapping.checkpoint == route.mapping.checkpoint
            || now >= intent.expires_ms()
        {
            return Err(Error::ReconciliationRequired.into());
        }
        use ai_persistence::{ProviderCompactionOutcome as Outcome, ProviderCompactionReceipt};
        let receipt = ProviderCompactionReceipt {
            outcome: match result.outcome {
                "completed" => Outcome::Completed,
                "completed_unmeasured" => Outcome::CompletedUnmeasured,
                "no_reduction" => Outcome::NoReduction,
                _ => return Err(Error::ReconciliationRequired.into()),
            },
            before: result.before,
            after: result.after,
            checkpoint_before: route.mapping.checkpoint,
            checkpoint_after: retained.mapping.checkpoint,
            runtime_generation: retained.retention.segment.generation,
            observed_ms: result.completed_ms,
        };
        db.complete_provider_maintenance(uid, &binding, &receipt, intent.expires_ms(), &mut clock)
            .await
            .map_err(|_| Error::ReconciliationRequired)?;
        if clock() >= intent.expires_ms() {
            return Err(Error::ReconciliationRequired.into());
        }
        self.expected.run = intent.maintenance_run().clone();
        self.expected.runtime_generation = retained.retention.segment.generation;
        result.requires_terminal_record = false;
        self.reconcile = false;
        Ok(result)
    }
    /// Clean retained release is separate from the canonical run
    /// terminal. Even when the child exits, an unpublished hold requires
    /// reconciliation. No logout or automatic re-launch is implied.
    pub async fn close_retained<
        A: Authority + pg::lifecycle::process::retirement::RetainedExitAuthority,
        S: AnchorStore,
    >(
        &mut self,
        run: &mut ActiveRun<'_, A, S>,
        confirmed: bool,
        clock: impl FnMut() -> u64,
    ) -> Result<pg::lifecycle::process::retirement::CloseReport, HostError> {
        if self.closed
            || !confirmed
            || self.controller.pending()
            || self.worker != Some(run.worker())
            || run.lease().run != self.expected.run
            || run
                .segment()
                .thread
                .binding()
                .selection()
                .account
                .account
                .as_str()
                != self.expected.account.id
            || !run.retained()
        {
            return Err(Error::Binding.into());
        }
        self.seal();
        let report = run.close_retained(clock).await.map_err(Error::from)?;
        self.closed = report.publication.is_ok();
        // Keep all IPC sealed after shutdown, even on a clean release.
        self.reconcile = !self.closed;
        Ok(report)
    }
    /// Stop the exact previously pinned worker after uncertainty or an
    /// explicit operator shutdown. This does not claim journal release,
    /// canonical completion, logout or resolved provider effects. No fresh
    /// account credential is needed for physical cleanup.
    pub async fn stop_owned<A: Authority, S: AnchorStore>(
        &mut self,
        run: &mut ActiveRun<'_, A, S>,
        confirmed: bool,
        clock: impl FnMut() -> u64,
        review: impl FnOnce(
            &pg::lifecycle::process::ExitScope,
            pg::lifecycle::process::DirectExit,
            u64,
        )
            -> Result<pg::lifecycle::process::ExitReview, pg::lifecycle::process::Error>,
    ) -> Result<pg::lifecycle::process::DirectExit, HostError> {
        if self.closed
            || !confirmed
            || self.worker != Some(run.worker())
            || run
                .segment()
                .thread
                .binding()
                .selection()
                .account
                .account
                .as_str()
                != self.expected.account.id
        {
            return Err(Error::Binding.into());
        }
        let worker = run.worker();
        self.seal();
        let direct = run
            .stop(clock, move |scope, direct, at| {
                if scope.stop.worker != worker || direct.worker != worker {
                    return Err(pg::lifecycle::process::Error::Review);
                }
                review(scope, direct, at)
            })
            .await
            .map_err(Error::from)?;
        // The direct process and its handles have been reviewed, but
        // ActiveRun::stop deliberately leaves the durable hold unresolved.
        Ok(direct)
    }
    /// Bounded exchange. The caller must sample/revalidate the selected
    /// mode and drive physical polling between calls; no effect in IPC.
    pub async fn serve_one(
        &mut self,
        wait_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<bool, HostError> {
        if self.closed || self.reconcile || wait_ms == 0 || wait_ms > 20 {
            return Err(Error::Binding.into());
        }
        let peer = match tokio::time::timeout(
            Duration::from_millis(wait_ms),
            self.listener.accept(),
        )
        .await
        {
            Err(_) => return Ok(false),
            Ok(Ok(p)) => p,
            Ok(Err(e)) => return Err(e.into()),
        };
        let controller = &mut self.controller;
        match tokio::time::timeout(
            Duration::from_millis(20),
            linux::provider_runtime_session(peer, |uid, r| controller.dispatch(uid, r, clock())),
        )
        .await
        {
            Ok(Ok(())) => Ok(true),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Ok(false),
        }
    }
}
/// Bounded driver result; terminal storage still needs explicit review.
pub enum ActiveTick {
    Observed {
        poll: Option<RecordedPoll>,
        handled: bool,
    },
    Effect {
        ticket: Ticket,
        poll: Option<RecordedPoll>,
    },
    TerminalPublished,
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn transition_revisions_are_monotonic_and_never_wrap() {
        assert_eq!(next_revision(42).ok(), Some(43));
        assert!(next_revision(u64::MAX - 1).is_err());
        assert!(next_revision(u64::MAX).is_err());
    }
}
