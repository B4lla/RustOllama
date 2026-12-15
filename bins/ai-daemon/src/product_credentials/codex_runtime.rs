//! Product composition of the native Codex runtime imported from PR #32.
//! Physical identity, cgroup and release authority remain explicit inputs.
//! No second F01 lease, synthetic provider thread or automatic account fallback.
use super::*;
use super::codex_physical::PhysicalBoundary;
use crate::{canonical_auth, codex_admission as admission, codex_provider as provider,
    codex_selection as selection, native_registration::Registry, provider_auth_launcher::Terminal};
use ai_provider_gateway as pg;
use pg::{codex::{self, profile_journal::SelectionReview, wire_v2},
    credential_vault::linux_store::LinuxCodexAnchor,
    lifecycle::{Pool, sessions::{Book, Segment},
        process::{self, managed::{ActiveRun, Rejected}, retirement::RetiringProcess}}};
use std::time::Duration;
use provider::runtime_host::{ActiveTick, HostedRuntime, HostError};

fn clock() -> u64 {
    // All effect gates reject this out-of-range/expired time on clock loss.
    SystemClock.now_ms().unwrap_or(u64::MAX)
}

pub struct ProductReserved {
    restored: bool,
    inner: admission::Reserved,
    account: pg::AccountKey,
    instance: Arc<Instance>,
}
pub struct ProductStarting {
    physical: PhysicalBoundary,
    restored: bool,
    inner: admission::Starting,
    account: pg::AccountKey,
    instance: Arc<Instance>,
}
pub struct ProductReady {
    physical: PhysicalBoundary,
    restored: bool,
    inner: admission::Ready,
    account: pg::AccountKey,
    instance: Arc<Instance>,
}
pub enum AttachFailure {
    Denied(ProductReady),
    Rejected { owner: Rejected, physical: PhysicalBoundary },
}
pub struct ProductActive<'a, A: wire_v2::journal_host::Authority> {
    run: ActiveRun<'a, A, LinuxCodexAnchor>,
    physical: PhysicalBoundary,
    opening: Option<admission::FirstThread>,
    restored: bool,
    restored_opening: Option<admission::RestoredThread>,
    runtime_bound: bool,
    expected: provider::ExpectedBinding,
    instance: Arc<Instance>,
}
pub struct ProductRuntime<'a> {
    hosted: HostedRuntime<'a>,
    inventory: CredentialInventory,
    instance: Arc<Instance>,
    worker: pg::lifecycle::WorkerId,
}

/// Selection may be visible even when the subsequent reservation fails.
/// The caller must inspect canonical state before any further admission.
#[derive(Debug)]
pub enum FirstAdmissionFailure {
    Selection(selection::Error),
    AdmissionAfterSelection(admission::Error),
}
impl ProductCredentials {
    /// Select only a freshly reviewed registration on the concrete journal.
    /// No worker is started; only the logical Book becomes visible.
    #[allow(clippy::too_many_arguments)]
    pub async fn select_codex_new_anchored(
        &mut self, journal: &mut ProductCodexJournal, session: &ai_domain::SessionId,
        epoch: &ProviderAccountKey, pool: &mut Pool, book: &mut Book,
        target: Segment, review: &SelectionReview, negotiated: &pg::Negotiated,
        capability: &selection::CapabilityReview, evidence: ai_domain::EvidenceId,
        terminal: &mut Terminal,
    ) -> Result<(), selection::Error> {
        use selection::Error as E;
        self.check_codex_anchored(journal).await.map_err(|_| E::Review)?;
        self.maintain_once().await.map_err(|_| E::Review)?;
        let prompt = format!("Select Codex account {:?}, epoch {}, session {:?}, model {:?}. No provider request.",
            epoch.id, epoch.epoch, session.as_str(), target.thread.binding().selection().model.as_str());
        let remaining = review.expires_ms.checked_sub(clock()).filter(|v| *v > 0).ok_or(E::Review)?;
        if !terminal.challenge(&prompt, Duration::from_millis(remaining.min(20_000)))
            .await.map_err(|_| E::Review)? { return Err(E::Review); }
        let result = async {
            let (db, broker) = self.ready_parts().map_err(|_| E::Review)?;
            let uid = linux::local_uid().map_err(|_| E::Review)?;
            let registry = Registry::open(db.as_ref()).await.map_err(|_| E::Review)?;
            registry.review_existing(&journal.journal, &mut journal.anchor, review, epoch, clock())
                .await.map_err(|_| E::Review)?;
            selection::select_new(db, uid, session, epoch, broker, &journal.journal,
                &mut journal.anchor, pool, book, target, review, negotiated, capability, evidence, clock).await?;
            book.visible(&review.scope, true)?;
            Ok(())
        }.await;
        let checked = self.check_codex_anchored(journal).await.map_err(|_| E::Review);
        let maintained = self.maintain_once().await.map_err(|_| E::Review);
        if checked.is_err()||maintained.is_err(){let _=self.suspend().await;}
        result.and(checked).and(maintained)
    }

    /// Switch the exact historical account binding to a fresh logical
    /// session. The source must have no live worker, the target must be
    /// unused, and the protected journal publishes before Book changes.
    /// No prompt, history, credential or native thread is transferred.
    #[allow(clippy::too_many_arguments)]
    pub async fn switch_codex_anchored(
        &mut self,journal:&mut ProductCodexJournal,pool:&mut Pool,book:&mut Book,
        source_session:&ai_domain::SessionId,source_epoch:&ProviderAccountKey,
        source_native:&codex::NativeThreadRef,target_session:&ai_domain::SessionId,
        target_epoch:&ProviderAccountKey,
        review:&codex::profile_journal::ManualSwitchReview,
        negotiated:&pg::Negotiated,capability:&selection::CapabilityReview,
        terminal:&mut Terminal,
    )->Result<codex::checkpoint::Anchor,selection::Error>{
        use selection::Error as E;
        self.check_codex_anchored(journal).await.map_err(|_|E::Review)?;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let remaining=review.handoff.expires_ms.min(review.target.expires_ms)
            .checked_sub(clock()).filter(|v|*v>0).ok_or(E::Review)?;
        let prompt=format!("Switch Codex account {} epoch {} / session {} to {} epoch {} / new session {}. Keep the historical conversation on the original account; no context transfer or provider request.",
            source_epoch.id.escape_default(),source_epoch.epoch,source_session.as_str().escape_default(),
            target_epoch.id.escape_default(),target_epoch.epoch,target_session.as_str().escape_default());
        if !terminal.challenge(&prompt,Duration::from_millis(remaining.min(20_000))).await.map_err(|_|E::Review)?{
            return Err(E::Review);
        }
        self.check_codex_anchored(journal).await.map_err(|_|E::Review)?;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let result=async{
            let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
            let uid=linux::local_uid().map_err(|_|E::Review)?;
            let registry=Registry::open(db.as_ref()).await.map_err(|_|E::Review)?;
            registry.review_existing(&journal.journal,&mut journal.anchor,&review.target,target_epoch,clock())
                .await.map_err(|_|E::Review)?;
            selection::switch(db,uid,source_session,source_epoch,source_native,target_session,
                target_epoch,broker,&mut journal.journal,&mut journal.anchor,pool,book,
                review,negotiated,capability,clock).await
        }.await;
        let checked=self.check_codex_anchored(journal).await.map_err(|_|E::Review);
        let maintained=self.maintain_once().await.map_err(|_|E::Review);
        match(result,checked,maintained){
            (Ok(anchor),Ok(()),Ok(()))=>Ok(anchor),
            (Err(e),_,_)|(_,Err(e),_)|(_,_,Err(e))=>{
                let _=self.suspend().await;
                Err(e)
            }
        }
    }

    /// Compose first selection and admission using the same reviewed
    /// request. Selection and first-run admission remain distinct operator
    /// decisions. A failed admission must not repeat the selection or run.
    #[allow(clippy::too_many_arguments)]
    pub async fn select_and_reserve_first_codex(
        &mut self,journal:&mut ProductCodexJournal,pool:&mut Pool,book:&mut Book,
        authority:&mut impl process::admission::Authority,request:admission::FirstRun,
        correlation:&ai_domain::CorrelationId,evidence:ai_domain::EvidenceId,
        terminal:&mut Terminal,
    )->Result<ProductReserved,FirstAdmissionFailure>{
        let capability=selection::CapabilityReview{
            revision:request.capability_revision,
            digest:crate::canonical_provider::negotiation_digest(&request.negotiation),
            negotiation:request.negotiation.revision.clone(),
        };
        self.select_codex_new_anchored(journal,&request.session,&request.account,pool,book,
            request.segment.clone(),&request.selection,&request.negotiation,&capability,evidence,terminal)
            .await.map_err(FirstAdmissionFailure::Selection)?;
        self.reserve_first_codex_anchored(journal,pool,book,authority,request,correlation,terminal)
            .await.map_err(FirstAdmissionFailure::AdmissionAfterSelection)
    }

    /// The canonical first run and durable worker reservation share the
    /// exact F01 owner and native journal. No automatic replay.
    #[allow(clippy::too_many_arguments)]
    pub async fn reserve_first_codex_anchored(
        &mut self, journal: &mut ProductCodexJournal, pool: &mut Pool, book: &mut Book,
        authority: &mut impl process::admission::Authority, request: admission::FirstRun,
        correlation: &ai_domain::CorrelationId, terminal: &mut Terminal,
    ) -> Result<ProductReserved, admission::Error> {
        use admission::Error as E;
        self.check_codex_anchored(journal).await.map_err(|_| E::Review)?;
        self.maintain_once().await.map_err(|_| E::Review)?;
        let now = SystemClock.now_ms().map_err(E::Broker)?;
        let remaining = request.selection.expires_ms.min(request.access.expires_at_ms)
            .checked_sub(now).filter(|v| *v > 0).ok_or(E::Review)?;
        let prompt = format!("Create and reserve first Codex run {:?}, session {:?}, account {:?}, epoch {}, model {:?}.",
            request.selection.run.as_str(), request.session.as_str(), request.account.id,
            request.account.epoch, request.negotiation.model.as_str());
        if !terminal.challenge(&prompt, Duration::from_millis(remaining.min(20_000)))
            .await.map_err(|_| E::Review)? { return Err(E::Review); }
        let result = async {
            let (db, broker) = self.ready_parts().map_err(|_| E::Review)?;
            let uid = linux::local_uid().map_err(|_| E::Review)?;
            let registry = Registry::open(db.as_ref()).await.map_err(|_| E::Review)?;
            registry.review_existing(&journal.journal, &mut journal.anchor, &request.selection,
                &request.account, clock()).await.map_err(|_| E::Review)?;
            let account = request.selection.snapshot.key.clone();
            let inner = admission::create_and_reserve(db, uid, broker, pool, book, &mut journal.journal,
                &mut journal.anchor, authority, request, correlation, clock).await?;
            Ok(ProductReserved { restored: false, inner, account, instance: Arc::clone(db) })
        }.await;
        // A failed post-check leaves a durable reservation, not a live child.
        let checked = self.check_codex_anchored(journal).await.map_err(|_| E::Review);
        let maintained = self.maintain_once().await.map_err(|_| E::Review);
        if result.is_err()||checked.is_err()||maintained.is_err(){let _=self.suspend().await;}
        match (result, checked, maintained) {
            (Ok(owner), Ok(()), Ok(())) => Ok(owner),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        }
    }

    /// Recover only an already-recorded first model run whose native
    /// reservation never became a held worker. F01's unbound-run check,
    /// the protected journal and physical slot all still have to agree.
    /// No new run, implicit retry or reset of an uncertain journal hold.
    #[allow(clippy::too_many_arguments)]
    pub async fn reserve_existing_first_codex_anchored(
        &mut self,journal:&mut ProductCodexJournal,pool:&mut Pool,book:&mut Book,
        authority:&mut impl process::admission::Authority,request:admission::FirstRun,
        terminal:&mut Terminal,
    )->Result<ProductReserved,admission::Error>{
        use admission::Error as E;
        self.check_codex_anchored(journal).await.map_err(|_|E::Review)?;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let remaining=request.selection.expires_ms.min(request.access.expires_at_ms)
            .checked_sub(clock()).filter(|v|*v>0).ok_or(E::Review)?;
        let prompt=format!("Reserve the existing unbound first Codex run {} / account {} epoch {} / session {}. No new canonical run or prompt. An unresolved hold cannot be retried.",
            request.selection.run.as_str().escape_default(),request.account.id.escape_default(),
            request.account.epoch,request.session.as_str().escape_default());
        if !terminal.challenge(&prompt,Duration::from_millis(remaining.min(20_000))).await.map_err(|_|E::Review)?{
            return Err(E::Review);
        }
        self.check_codex_anchored(journal).await.map_err(|_|E::Review)?;
        self.maintain_once().await.map_err(|_|E::Review)?;
        let result=async{
            let (db,broker)=self.ready_parts().map_err(|_|E::Review)?;
            let uid=linux::local_uid().map_err(|_|E::Review)?;
            let registry=Registry::open(db.as_ref()).await.map_err(|_|E::Review)?;
            registry.review_existing(&journal.journal,&mut journal.anchor,&request.selection,
                &request.account,clock()).await.map_err(|_|E::Review)?;
            let account=request.selection.snapshot.key.clone();
            let inner=admission::reserve(db,uid,broker,pool,book,&mut journal.journal,
                &mut journal.anchor,authority,request,clock).await?;
            Ok(ProductReserved{restored:false,inner,account,instance:Arc::clone(db)})
        }.await;
        let checked=self.check_codex_anchored(journal).await.map_err(|_|E::Review);
        let maintained=self.maintain_once().await.map_err(|_|E::Review);
        match(result,checked,maintained){
            (Ok(owner),Ok(()),Ok(()))=>Ok(owner),
            (Err(e),_,_)|(_,Err(e),_)|(_,_,Err(e))=>{
                let _=self.suspend().await;
                Err(e)
            }
        }
    }

    /// Cold restart uses the original journal/OS witness and an exact
    /// checkpoint, never a new conversation or implicit prompt.
    #[allow(clippy::too_many_arguments)]
    pub async fn restore_codex_after_restart(
        &mut self, journal: &mut ProductCodexJournal, pool: &mut Pool, book: &mut Book,
        authority: &mut impl process::admission::Authority, cold: admission::ColdResume,
        correlation: &ai_domain::CorrelationId, terminal: &mut Terminal,
    ) -> Result<ProductReserved, admission::Error> {
        use admission::Error as E;
        self.check_codex_anchored(journal).await.map_err(|_| E::Review)?;
        self.maintain_once().await.map_err(|_| E::Review)?;
        let result = async {
            let (db, broker) = self.ready_parts().map_err(|_| E::Review)?;
            let uid = linux::local_uid().map_err(|_| E::Review)?;
            let registry = Registry::open(db.as_ref()).await.map_err(|_| E::Review)?;
            registry.review_existing(&journal.journal, &mut journal.anchor,
                &cold.request.selection, &cold.request.account, clock()).await.map_err(|_| E::Review)?;
            let account = cold.request.selection.snapshot.key.clone();
            let inner = admission::restore_and_reserve(db, uid, broker, pool, book,
                &mut journal.journal, &mut journal.anchor, authority, cold, correlation, terminal, clock).await?;
            Ok(ProductReserved { restored: true, inner, account, instance: Arc::clone(db) })
        }.await;
        let checked = self.check_codex_anchored(journal).await.map_err(|_| E::Review);
        let maintained = self.maintain_once().await.map_err(|_| E::Review);
        if result.is_err() || checked.is_err() || maintained.is_err() {
            let _ = self.suspend().await;
        }
        match (result, checked, maintained) {
            (Ok(owner), Ok(()), Ok(())) => Ok(owner),
            (Err(e), _, _) | (_, Err(e), _) | (_, _, Err(e)) => Err(e),
        }
    }

    async fn native_gate(&mut self, instance: &Arc<Instance>, key: &pg::AccountKey)
        -> Result<(), provider::Error> {
        if !Arc::ptr_eq(&self.instance, instance) { return Err(provider::Error::Binding); }
        self.maintain_once().await.map_err(|_| provider::Error::Binding)?;
        let (_, broker) = self.ready_parts().map_err(|_| provider::Error::Binding)?;
        let now = SystemClock.now_ms().map_err(|_| provider::Error::Binding)?;
        canonical_auth::check_native_broker(broker, key, now).await.map_err(|_| provider::Error::Binding)
    }

    async fn check_process_owner(&mut self, instance: &Arc<Instance>, journal: &mut ProductCodexJournal, account: &pg::AccountKey)
        -> Result<(), admission::Error> {
        if !Arc::ptr_eq(&self.instance, instance) { return Err(admission::Error::Review); }
        self.check_codex_anchored(journal).await.map_err(|_| admission::Error::Review)?;
        self.native_gate(instance, account).await.map_err(|_| admission::Error::Review)?;
        Ok(())
    }
}
impl ProductReserved {
    pub fn expected(&self) -> &provider::ExpectedBinding { self.inner.expected() }
    pub fn prepare(&self, exe: &Path, binary: Hash, profile: &Path, cwd: &Path)
        -> Result<process::Prepared, admission::Error> {
        self.inner.prepare(exe, binary, profile, cwd)
    }
    /// The real pre-exec cgroup gate and independent reviewed launch are
    /// mandatory. Return the physical owner immediately on success.
    #[allow(clippy::too_many_arguments)]
    pub async fn launch(self, owner: &mut ProductCredentials, journal: &mut ProductCodexJournal,
        pool: &mut Pool, physical: PhysicalBoundary, prepared: process::Prepared, review: process::LaunchReview,
        authority: &mut impl process::admission::Authority, group: process::cgroup::Group,
    ) -> Result<ProductStarting, admission::Error> {
        owner.check_process_owner(&self.instance, journal, &self.account).await?;
        if physical.check_launch(prepared.executable(), prepared.binary(), prepared.profile(),
            prepared.cwd(), &group).is_err() {
            let _ = owner.suspend().await;
            return Err(admission::Error::Review);
        }
        let inner = self.inner.launch(pool, prepared, review, &journal.journal,
            &mut journal.anchor, authority, group, clock)?;
        Ok(ProductStarting { physical, restored: self.restored, inner, account: self.account, instance: self.instance })
    }
}
/// Inputs to the foreground startup sequence are independently reviewed
/// native facts, not deserialized IPC permissions or account labels.
pub struct StartupPlan<'r> {
    pub physical: PhysicalBoundary,
    pub prepared: process::Prepared,
    pub launch: process::LaunchReview,
    pub group: process::cgroup::Group,
    pub bootstrap: process::bootstrap::Review,
    pub connection: codex::ConnectionId,
    pub observation: pg::lifecycle::Observation,
    pub bootstrap_timeout_ms: u64,
    pub frame_limit: usize,
    pub thread: StartupThread<'r>,
}
pub enum StartupThread<'r> {
    New {
        review: Box<dyn FnOnce(&process::managed::OpeningIdentity)
            -> Result<wire_v2::threads::Review, admission::Error> + 'r>,
        map: Box<dyn FnOnce(&process::managed::UnboundThread)
            -> Result<pg::lifecycle::dispatch::NativeLink, admission::Error> + 'r>,
    },
    Restored {
        review: Box<dyn FnOnce(&process::managed::OpeningIdentity)
            -> Result<wire_v2::threads::Review, admission::Error> + 'r>,
        verify_history: Box<dyn FnOnce(&wire_v2::history::Snapshot, &Segment)
            -> Result<bool, admission::Error> + 'r>,
    },
}
/// A startup failure after a physical owner is returned retains that exact
/// owner for cleanup. A failed launch still has the lower layer's durable
/// reservation/uncertainty fence, not an automatic retry token.
pub enum StartupFailure<'a, A: wire_v2::journal_host::Authority> {
    WrongMode(ProductReserved),
    Launch(admission::Error),
    Bootstrap { owner: ProductStarting, error: admission::Error },
    NotReady(ProductStarting),
    Attach(AttachFailure),
    Opening { owner: ProductActive<'a, A>, error: admission::Error },
    Bind { owner: ProductActive<'a, A>, error: HostError },
}
impl ProductReserved {
    /// Compose the existing reviewed physical launch, bootstrap, native
    /// thread opening/history verification and IPC publication. There is
    /// no alternative low-trust authority, fallback or implicit retry.
    #[allow(clippy::too_many_arguments)]
    pub async fn start_reviewed<'a, A: wire_v2::journal_host::Authority>(
        self, owner: &mut ProductCredentials, journal: &'a mut ProductCodexJournal,
        pool: &'a mut Pool, book: &'a mut Book,
        admission_authority: &mut impl process::admission::Authority,
        startup_host: &mut impl wire_v2::startup::Host,
        startup_decoder: &mut wire_v2::startup::Decoder,
        active_authority: &'a mut A, decoder: &mut wire_v2::Decoder,
        terminal: &mut Terminal, plan: StartupPlan<'_>,
    ) -> Result<(ProductActive<'a, A>, ProductRuntime<'static>), StartupFailure<'a, A>> {
        if self.restored != matches!(&plan.thread, StartupThread::Restored { .. }) {
            return Err(StartupFailure::WrongMode(self));
        }
        let StartupPlan { physical, prepared, launch, group, bootstrap, connection, observation,
            bootstrap_timeout_ms, frame_limit, thread } = plan;
        let mut starting = match self.launch(owner, journal, pool, physical, prepared, launch,
            admission_authority, group).await {
            Ok(starting) => starting,
            Err(error) => {
                let _ = owner.suspend().await;
                return Err(StartupFailure::Launch(error));
            }
        };
        if let Err(error) = starting.bootstrap(owner, journal, pool, admission_authority,
            bootstrap, connection, startup_decoder, startup_host, observation,
            bootstrap_timeout_ms).await {
            let _ = owner.suspend().await;
            return Err(StartupFailure::Bootstrap { owner: starting, error });
        }
        let ready = match starting.take_ready() {
            Ok(ready) => ready,
            Err(starting) => {
                let _ = owner.suspend().await;
                return Err(StartupFailure::NotReady(starting));
            }
        };
        let mut active = match ready.attach(owner, journal, pool, book, active_authority, frame_limit).await {
            Ok(active) => active,
            Err(error) => {
                let _ = owner.suspend().await;
                return Err(StartupFailure::Attach(error));
            }
        };
        // The lease, native connection and observed account are produced
        // by actual bootstrap. Build the independent thread review from
        // that exact live opening instead of guessing those values in a
        // pre-launch plan. The lower layer revalidates it before any RPC.
        let opened = async {
            active.gate(owner).await.map_err(|_| admission::Error::Review)?;
            match thread {
                StartupThread::New { review, map } => {
                    let opening = active.run.review_first_opening(clock(), decoder)?;
                    let reviewed = review(&opening)?;
                    active.open_and_publish_first(owner, reviewed, decoder, terminal, map).await
                }
                StartupThread::Restored { review, verify_history } => {
                    let opening = active.run.review_restored_opening(clock(), decoder)?;
                    let reviewed = review(&opening)?;
                    active.resume_restored_thread(owner, reviewed, decoder, terminal, verify_history).await.map(|_| ())
                }
            }
        }.await;
        if let Err(error) = opened {
            let _ = owner.suspend().await;
            return Err(StartupFailure::Opening { owner: active, error });
        }
        match active.bind_published_runtime(owner, decoder).await {
            Ok(runtime) => Ok((active, runtime)),
            Err(error) => {
                let _ = owner.suspend().await;
                Err(StartupFailure::Bind { owner: active, error })
            }
        }
    }
}

impl ProductStarting {
    #[allow(clippy::too_many_arguments)]
    pub async fn bootstrap(&mut self, owner: &mut ProductCredentials, journal: &mut ProductCodexJournal,
        pool: &mut Pool, authority: &mut impl process::admission::Authority,
        review: process::bootstrap::Review, connection: codex::ConnectionId,
        decoder: &mut wire_v2::startup::Decoder, host: &mut impl wire_v2::startup::Host,
        observation: pg::lifecycle::Observation, timeout_ms: u64,
    ) -> Result<(), admission::Error> {
        owner.check_process_owner(&self.instance, journal, &self.account).await?;
        if self.physical.check().is_err() { let _ = owner.suspend().await; return Err(admission::Error::Review); }
        let result = {
            let mut checked_host = super::codex_physical::CheckedStartup { boundary: &self.physical, inner: host };
            self.inner.bootstrap(pool, &journal.journal, &mut journal.anchor,
                authority, review, connection, decoder, &mut checked_host, observation, timeout_ms, clock).await
        };
        let checked = owner.check_process_owner(&self.instance, journal, &self.account).await
            .and_then(|_| self.physical.check().map_err(|_| admission::Error::Review));
        if result.is_err() || checked.is_err() { let _ = owner.suspend().await; }
        result.and(checked)
    }
    /// Move the physical guard only when Ready has actually been reached.
    pub fn take_ready(self) -> Result<ProductReady, Self> {
        let mut this = self;
        let Some(inner) = this.inner.take_ready() else { return Err(this); };
        Ok(ProductReady { physical: this.physical, restored: this.restored, inner,
            account: this.account, instance: this.instance })
    }
    pub fn into_retirement(self) -> Option<(RetiringProcess, PhysicalBoundary)> {
        self.inner.into_retirement().map(|p| (p, self.physical))
    }
}
impl ProductReady {
    pub fn into_retirement(self) -> (RetiringProcess, PhysicalBoundary) { (self.inner.into_retirement(), self.physical) }
    pub async fn attach<'a, A: wire_v2::journal_host::Authority>(
        self, owner: &mut ProductCredentials, journal: &'a mut ProductCodexJournal,
        pool: &'a mut Pool, book: &'a mut Book, authority: &'a mut A, frame_limit: usize,
    ) -> Result<ProductActive<'a, A>, AttachFailure> {
        if self.physical.check().is_err() || owner.check_process_owner(&self.instance, journal, &self.account).await.is_err() {
            return Err(AttachFailure::Denied(self));
        }
        let Ok(now) = SystemClock.now_ms() else { return Err(AttachFailure::Denied(self)); };
        let (run, expected) = match self.inner.attach(pool, book, &mut journal.journal,
            &mut journal.anchor, authority, now, frame_limit) {
            Ok(v) => v,
            Err(owner) => return Err(AttachFailure::Rejected { owner, physical: self.physical }),
        };
        Ok(ProductActive { run, physical: self.physical, opening: None, restored: self.restored,
            restored_opening: None, runtime_bound: false, expected, instance: self.instance })
    }
}
impl<'a, A: wire_v2::journal_host::Authority> ProductActive<'a, A> {
    pub fn expected(&self) -> &provider::ExpectedBinding { &self.expected }
    async fn gate(&self, owner: &mut ProductCredentials) -> Result<(), provider::Error> {
        if self.physical.check().is_err() {
            let _ = owner.suspend().await;
            return Err(provider::Error::Binding);
        }
        let key = &self.run.segment().thread.binding().selection().account;
        owner.native_gate(&self.instance, key).await
    }
    /// One-use reviewed opening and canonical binding. A failed or
    /// cancelled native write remains uncertain, never a new thread attempt.
    pub async fn open_and_publish_first(&mut self, owner: &mut ProductCredentials,
        review: wire_v2::threads::Review, decoder: &mut wire_v2::Decoder,
        terminal: &mut Terminal,
        map: impl FnOnce(&process::managed::UnboundThread)
            -> Result<pg::lifecycle::dispatch::NativeLink, admission::Error>,
    ) -> Result<(), admission::Error> {
        self.gate(owner).await.map_err(|_| admission::Error::Review)?;
        if self.restored || self.runtime_bound { return Err(admission::Error::Review); }
        if self.opening.is_none() {
            self.opening = Some(admission::FirstThread::new(self.expected.clone(), &self.run)?);
        }
        let opening = self.opening.as_mut().ok_or(admission::Error::Review)?;
        let result = async {
            let (db, broker) = owner.ready_parts().map_err(|_| admission::Error::Review)?;
            let uid = linux::local_uid().map_err(|_| admission::Error::Review)?;
            opening.open_and_publish(db, uid, broker, &mut self.run, decoder, review, terminal, map, clock).await
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| admission::Error::Review);
        if opening.stage() == admission::ThreadStage::Uncertain || maintained.is_err() {
            let _ = owner.suspend().await;
        }
        result.and(maintained)
    }
    /// Resume the exact previously saved thread. All native history pages
    /// must pass independent verification before a runtime can be bound.
    pub async fn resume_restored_thread(&mut self, owner: &mut ProductCredentials,
        review: wire_v2::threads::Review, decoder: &mut wire_v2::Decoder,
        terminal: &mut Terminal,
        verify_history: impl FnOnce(&wire_v2::history::Snapshot, &Segment)
            -> Result<bool, admission::Error>,
    ) -> Result<Vec<ai_domain::EvidenceId>, admission::Error> {
        self.gate(owner).await.map_err(|_| admission::Error::Review)?;
        if !self.restored || self.runtime_bound { return Err(admission::Error::Review); }
        if self.restored_opening.is_none() {
            self.restored_opening = Some(admission::RestoredThread::new(self.expected.clone(), &self.run)?);
        }
        let opening = self.restored_opening.as_mut().ok_or(admission::Error::Review)?;
        let result = async {
            let (db, broker) = owner.ready_parts().map_err(|_| admission::Error::Review)?;
            let uid = linux::local_uid().map_err(|_| admission::Error::Review)?;
            opening.resume_and_verify(db, uid, broker, &mut self.run, decoder, review,
                terminal, verify_history, clock).await
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| admission::Error::Review);
        if opening.stage() == admission::ThreadStage::Uncertain || maintained.is_err() {
            let _ = owner.suspend().await;
        }
        match (result, maintained) {
            (Ok(evidence), Ok(())) => Ok(evidence),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }
    /// Publish sockets only after the native mapping is durably bound.
    /// No repeat of the native opening on a failed listener bind.
    pub async fn bind_published_runtime(&mut self, owner: &mut ProductCredentials,
        decoder: &wire_v2::Decoder,
    ) -> Result<ProductRuntime<'static>, HostError> {
        self.gate(owner).await?;
        let stage = if self.restored {
            self.restored_opening.as_ref().map(|o| o.stage())
        } else {
            self.opening.as_ref().map(|o| o.stage())
        };
        if self.runtime_bound || stage != Some(admission::ThreadStage::Published) {
            return Err(provider::Error::Binding.into());
        }
        self.runtime_bound = true;
        let result = async {
            let uid = linux::local_uid()?;
            provider::read(&self.instance, uid, &self.expected, &mut self.run, decoder, clock).await?;
            let mut hosted = HostedRuntime::bind_with_history(Arc::clone(&self.instance), self.expected.clone(), clock()).await?;
            hosted.pin_worker(self.run.worker())?;
            let inventory = owner.bind_inventory()?;
            Ok(ProductRuntime { hosted, inventory, instance: Arc::clone(&self.instance), worker: self.run.worker() })
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding));
        if result.is_err() || maintained.is_err() { let _ = owner.suspend().await; }
        match (result, maintained) { (Ok(h), Ok(())) => Ok(h), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Local owner chooses a workspace-relative file. Import uses the
    /// exact active native route and separate live classification, not IPC.
    #[cfg(feature="codex-attachment-service")]
    pub async fn import_local_attachment(
        &mut self,owner:&mut ProductCredentials,decoder:&wire_v2::Decoder,
        relative:&str,revision:u64,evidence:ai_domain::EvidenceId,terminal:&mut Terminal,
        classify:impl FnMut(&ai_context_engine::Scope,&Path,&std::fs::Metadata)
            ->ai_context_engine::retrieval::Admission,
    )->Result<super::codex_files::ImportedText,HostError>{
        self.gate(owner).await?;
        let route=self.run.review_text_route(clock(),decoder).map_err(provider::Error::from)?;
        let result=super::codex_files::ImportedText::import(&self.physical,route.clone(),relative,
            revision,evidence,terminal,classify).await.map_err(|_|provider::Error::Binding)?;
        self.gate(owner).await?;
        if self.run.review_text_route(clock(),decoder).map_err(provider::Error::from)?!=route{
            return Err(provider::Error::Binding.into());
        }
        Ok(result)
    }
    /// Prepare a whole verified text derivative and exact F09 read lease
    /// from a retained import. The registry must belong to this conversation.
    #[cfg(feature="codex-attachment-service")]
    pub async fn prepare_local_attachment<'f>(
        &mut self,owner:&mut ProductCredentials,decoder:&wire_v2::Decoder,
        imported:&'f super::codex_files::ImportedText,
        registry:&mut ai_context_engine::attachment_lifecycle::Registry,
        classify:impl FnMut(&ai_context_engine::Scope,&Path,&std::fs::Metadata)
            ->ai_context_engine::retrieval::Admission,
    )->Result<(ai_context_engine::attachment_context::Prepared<'f>,ai_context_engine::attachment_lifecycle::Lease),HostError>{
        self.gate(owner).await?;
        let route=self.run.review_text_route(clock(),decoder).map_err(provider::Error::from)?;
        let pair=imported.prepare(&self.physical,&route,registry,classify)
            .map_err(|_|provider::Error::Binding)?;
        self.gate(owner).await?;
        Ok(pair)
    }
    /// Cleanup still requires independent physical release evidence.
    pub fn into_run(self) -> (ActiveRun<'a, A, LinuxCodexAnchor>, PhysicalBoundary) { (self.run, self.physical) }
}
/// Foreground driver returns to its owner at a complete operation boundary.
/// A completed turn has not yet been committed to F01.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DriveExit { TerminalReady, Stopped }
/// Physical close, durable release and kernel population are independent
/// results. Empty cgroup alone never certifies release or logout.
pub struct RetainedClose {
    pub report: Result<process::retirement::CloseReport,HostError>,
    pub group_empty: std::io::Result<bool>,
    pub broker: Result<(),super::Error>,
    pub suspension: Option<Result<(),super::Error>>,
}
/// Final result of one supervised turn; no automatic successor.
pub enum TurnEnd {
    Published { history: provider::ImportedHistory, inventory_fault: bool },
    ReviewDeclined { inventory_fault: bool },
    Stopped { exit: process::DirectExit, inventory_fault: bool },
}
/// Preserve the original failure separately from shutdown and physical
/// cleanup. Even a successful direct exit does not release the journal hold.
pub struct TurnFailure {
    pub cause: HostError,
    pub broker: Option<super::Error>,
    pub physical: Option<Result<process::DirectExit, HostError>>,
    pub stop_requested: bool,
    pub inventory_fault: bool,
}
impl<'a> ProductRuntime<'a> {
    /// The runtime starts with no borrowed attachments and can adopt a
    /// short-lived local batch while retaining the same native owner.
    /// After explicit discard or successful send it can be rebound again.
    pub fn rebind_attachment_storage<'b>(self)->Result<ProductRuntime<'b>,Self>{
        let Self{hosted,inventory,instance,worker}=self;
        match hosted.rebind_attachment_storage(){
            Ok(hosted)=>Ok(ProductRuntime{hosted,inventory,instance,worker}),
            Err(hosted)=>Err(Self{hosted,inventory,instance,worker}),
        }
    }

    /// The full reviewed turn on the retained product owner. Shutdown is
    /// sampled between complete native effects, including during human
    /// review. No worker or authority is dropped on a rejected publication.
    #[allow(clippy::too_many_arguments)]
    pub async fn supervise_turn<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &mut wire_v2::Decoder, terminal: &mut Terminal, store_text: bool,
        stop: impl std::future::Future<Output = ()>,
        exit_review: impl FnOnce(&process::ExitScope, process::DirectExit, u64)
            -> Result<process::ExitReview, process::Error>,
    ) -> Result<TurnEnd, TurnFailure> {
        use std::{cell::Cell, future::{Future,poll_fn}, task::Poll};
        let claim = if Arc::ptr_eq(&self.instance, &owner.instance)
            && Arc::ptr_eq(&self.instance, &active.instance) && self.worker == active.run.worker() {
            self.hosted.claim_supervision(&self.instance, &active.run)
        } else { Err(provider::Error::Binding.into()) };
        if let Err(cause) = claim {
            return Err(TurnFailure { cause, broker: None, physical: None,
                stop_requested: false, inventory_fault: false });
        }
        let stopped = Cell::new(false);
        let inventory_fault = Cell::new(false);
        let key = active.run.segment().thread.binding().selection().account.clone();
        let physical = &active.physical;
        let instance = &self.instance;
        let inventory = &self.inventory;
        tokio::pin!(stop);
        let mut gate = async || -> Result<(), HostError> {
            if stopped.get() || poll_fn(|cx| Poll::Ready(stop.as_mut().poll(cx).is_ready())).await {
                stopped.set(true);
                return Err(provider::Error::Busy.into());
            }
            physical.check().map_err(|_| provider::Error::Binding)?;
            owner.native_gate(instance, &key).await?;
            if inventory.serve_once(owner).await.is_err() { inventory_fault.set(true); }
            if poll_fn(|cx| Poll::Ready(stop.as_mut().poll(cx).is_ready())).await {
                stopped.set(true);
                return Err(provider::Error::Busy.into());
            }
            Ok(())
        };
        let result = async {
            let mut ticks = tokio::time::interval(Duration::from_millis(20));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                ticks.tick().await;
                self.hosted.drive_active_terminal_guarded(instance, &mut active.run,
                    decoder, terminal, clock, &mut gate).await?;
                if let Some(outcome) = active.run.terminal() {
                    if outcome == codex::Outcome::Unknown {
                        return Err(provider::Error::ReconciliationRequired.into());
                    }
                    if active.run.native_reply_pending() { continue; }
                    let saved = self.hosted.finish_terminal_guarded(instance, &mut active.run, decoder,
                        store_text && outcome == codex::Outcome::Completed, terminal, clock, &mut gate).await?;
                    return Ok::<_,HostError>(match saved {
                        Some(history) => TurnEnd::Published { history, inventory_fault: inventory_fault.get() },
                        None => TurnEnd::ReviewDeclined { inventory_fault: inventory_fault.get() },
                    });
                }
            }
        }.await;
        drop(gate);
        let cause = match result { Ok(end) => return Ok(end), Err(error) => error };
        self.hosted.seal();
        let broker = owner.suspend().await.err();
        let physical = self.hosted.stop_owned(&mut active.run, true, clock, exit_review).await;
        match (stopped.get(), broker, physical) {
            (true, None, Ok(exit)) => Ok(TurnEnd::Stopped { exit, inventory_fault: inventory_fault.get() }),
            (stop_requested, broker, physical) => Err(TurnFailure {
                cause, broker, physical: Some(physical), stop_requested,
                inventory_fault: inventory_fault.get(),
            }),
        }
    }

    /// Serve the already admitted native run. Never select on a physical
    /// read/write future: finish each bounded cycle before checking stop.
    /// On stop/error retain both owners for explicit physical cleanup.
    pub async fn serve_until<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &mut wire_v2::Decoder, terminal: &mut Terminal,
        stop: impl std::future::Future<Output = ()>,
    ) -> Result<DriveExit, HostError> {
        if self.hosted.terminal_published() || self.hosted.closed() || self.hosted.reconciliation_required() {
            return Err(provider::Error::Binding.into());
        }
        tokio::pin!(stop);
        let mut ticks = tokio::time::interval(Duration::from_millis(20));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let outcome = loop {
            let stopping = tokio::select! {
                biased;
                _ = &mut stop => true,
                _ = ticks.tick() => false,
            };
            if stopping { break Ok(DriveExit::Stopped); }
            if let Err(e) = self.drive(owner, active, decoder, terminal).await { break Err(e); }
            let now = match SystemClock.now_ms() {
                Ok(now) => now,
                Err(_) => break Err(provider::Error::Binding.into()),
            };
            match active.run.review_live_usage(now, decoder) {
                Ok(live) if live.receipt().is_some_and(|r| r.terminal().is_some()) => {
                    if active.run.terminal() == Some(codex::Outcome::Unknown) {
                        break Err(provider::Error::ReconciliationRequired.into());
                    }
                    // Interrupt acknowledgement can arrive after terminal.
                    if !active.run.native_reply_pending() { break Ok(DriveExit::TerminalReady); }
                }
                Ok(_) => {}
                Err(e) => break Err(provider::Error::from(e).into()),
            }
        };
        if !matches!(&outcome, Ok(DriveExit::TerminalReady)) {
            self.hosted.seal();
            let suspended = owner.suspend().await.map_err(|_| HostError::from(provider::Error::Binding));
            return match (outcome, suspended) {
                (Ok(value), Ok(())) => Ok(value),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
        }
        outcome
    }
    /// Stop the pinned worker even after broker suspension. A direct exit
    /// leaves the durable hold unresolved; the owner must reconcile it.
    pub async fn stop_owned<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        confirmed: bool,
        review: impl FnOnce(&process::ExitScope, process::DirectExit, u64)
            -> Result<process::ExitReview, process::Error>,
    ) -> Result<process::DirectExit, HostError> {
        if !confirmed || !Arc::ptr_eq(&self.instance, &owner.instance)
            || !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        self.hosted.seal();
        // Cleanup is intentionally attempted even if the broker fence
        // reports an error. Neither result is evidence of released custody.
        let suspended = owner.suspend().await.map_err(|_| HostError::from(provider::Error::Binding));
        let stopped = self.hosted.stop_owned(&mut active.run, true, clock, review).await;
        match (stopped, suspended) {
            (Ok(exit), Ok(())) => Ok(exit),
            (Err(e), _) | (_, Err(e)) => Err(e),
        }
    }

    pub async fn drive<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &mut wire_v2::Decoder, terminal: &mut Terminal,
    ) -> Result<ActiveTick, HostError> {
        if !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        if let Err(e) = active.gate(owner).await {
            self.hosted.seal();
            let _ = owner.suspend().await;
            return Err(e.into());
        }
        let result = async {
            let key = active.run.segment().thread.binding().selection().account.clone();
            let physical = &active.physical;
            let instance = &self.instance;
            let inventory = &self.inventory;
            self.hosted.drive_active_terminal_guarded(instance, &mut active.run, decoder, terminal, clock,
                async || {
                    physical.check().map_err(|_| provider::Error::Binding)?;
                    owner.native_gate(instance, &key).await?;
                    // Read-only transport faults must not stop native inference.
                    let _ = inventory.serve_once(owner).await;
                    Ok(())
                }).await
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding))
            .and_then(|_| active.physical.check().map_err(|_| HostError::from(provider::Error::Binding)));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        match (result, maintained) { (Ok(t), Ok(())) => Ok(t), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Discover the exact canonical terminal sequence and review the full
    /// escaped response before persistence. A denial is not a failed run.
    pub async fn finish_terminal<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder, store_text: bool, terminal: &mut Terminal,
    ) -> Result<Option<provider::ImportedHistory>, HostError> {
        if !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let key = active.run.segment().thread.binding().selection().account.clone();
        let physical = &active.physical;
        let instance = &self.instance;
        let inventory = &self.inventory;
        let result = self.hosted.finish_terminal_guarded(instance, &mut active.run, decoder,
            store_text, terminal, clock, async || {
                physical.check().map_err(|_| provider::Error::Binding)?;
                owner.native_gate(instance, &key).await?;
                let _ = inventory.serve_once(owner).await;
                Ok(())
            }).await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding))
            .and_then(|_| active.physical.check().map_err(|_| HostError::from(provider::Error::Binding)));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        match (result, maintained) { (Ok(v), Ok(())) => Ok(v), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Park the exact completed worker on independently verified
    /// checkpoint evidence; retain the local history surface.
    pub async fn park_completed<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        observation: pg::lifecycle::Observation, checkpoint: pg::lifecycle::sessions::Checkpoint,
        decoder: &wire_v2::Decoder,
    ) -> Result<(), HostError> {
        if !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let result = self.hosted.park_completed(&mut active.run, observation, checkpoint, decoder, clock);
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding))
            .and_then(|_| active.physical.check().map_err(|_| HostError::from(provider::Error::Binding)));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        result.and(maintained)?;
        active.expected.runtime_generation = active.run.segment().generation;
        Ok(())
    }
    /// Prepare a single batch of already-authorized F09 text derivatives.
    /// No client-provided path, raw upload or approval becomes a grant.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_attachments<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&wire_v2::Decoder,batch:ai_domain::JobId,message:&ai_domain::MessageId,
        sequence:u64,selected:&[ai_context_engine::attachment_export::codex::Attachment<'a,'_>],
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        resolve_destination:impl FnOnce(&process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_read:impl FnMut(&process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<bool,ai_context_engine::attachment_export::codex::Error>,
        expires_ms:u64,
    )->Result<(),HostError>{
        if !Arc::ptr_eq(&self.instance,&active.instance)||self.worker!=active.run.worker(){
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        self.hosted.prepare_attachment_offer(&self.instance,&mut active.run,decoder,
            batch,message,sequence,selected,registry,resolve_destination,check_read,expires_ms,clock).await?;
        if let Err(e)=active.gate(owner).await{
            self.hosted.seal();let _=owner.suspend().await;return Err(e.into());
        }
        Ok(())
    }
    /// Consume an exact reviewed attachment batch under the original
    /// physical custody and credential broker. No text-only fallback.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_attachments<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&mut wire_v2::Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        policy:&ai_tool_broker::Policy,
        resolve_destination:impl FnOnce(&process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_acl:impl FnMut(&process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<(bool,bool),ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut Terminal,
    )->Result<provider::runtime_host::AttachmentTick,HostError>{
        if !Arc::ptr_eq(&self.instance,&active.instance)||self.worker!=active.run.worker(){
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let key=active.run.segment().thread.binding().selection().account.clone();
        let physical=&active.physical;
        let instance=&self.instance;
        let inventory=&self.inventory;
        let result=self.hosted.drive_attachments_terminal_guarded(instance,&mut active.run,decoder,
            registry,current,policy,resolve_destination,check_acl,terminal,clock,
            async ||{
                physical.check().map_err(|_|provider::Error::Binding)?;
                owner.native_gate(instance,&key).await?;
                let _=inventory.serve_once(owner).await;
                Ok(())
            }).await;
        let maintained=owner.maintain_once().await.map_err(|_|HostError::from(provider::Error::Binding))
            .and_then(|_|active.physical.check().map_err(|_|HostError::from(provider::Error::Binding)));
        match(result,maintained){
            (Ok(tick),Ok(()))=>Ok(tick),
            (Err(e),_)|(_,Err(e))=>{
                self.hosted.seal();let _=owner.suspend().await;Err(e)
            }
        }
    }
    /// Connect locally imported whole-text derivatives to the F09
    /// preparation path. The current classifier is consulted for every
    /// exact fragment; a filename match alone is insufficient.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_local_batch<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&wire_v2::Decoder,batch:ai_domain::JobId,message:&ai_domain::MessageId,
        sequence:u64,selected:&[ai_context_engine::attachment_export::codex::Attachment<'a,'_>],
        imported:&[&super::codex_files::ImportedText],
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        resolve_destination:impl FnOnce(&process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        mut classify:impl FnMut(&ai_context_engine::Scope,&Path,&std::fs::Metadata)
            ->ai_context_engine::retrieval::Admission,
        expires_ms:u64,
    )->Result<(),HostError>{
        if selected.is_empty()||selected.len()!=imported.len()
            ||selected.iter().zip(imported).any(|(s,i)|s.fragment.original()!=i.source()){
            return Err(provider::Error::Binding.into());
        }
        self.prepare_attachments(owner,active,decoder,batch,message,sequence,selected,registry,
            resolve_destination,|route,fragment|{
                let mut candidates=imported.iter().filter(|i|i.source()==fragment.original());
                let Some(source)=candidates.next()else{return Ok(false);};
                if candidates.next().is_some(){return Ok(false);}
                Ok(source.check_fragment(route,fragment,&mut classify).is_ok())
            },expires_ms).await
    }
    /// Consume that same local batch only when both the live file check
    /// and separate external export ACL succeed. The existing terminal
    /// and policy review still govern transmission.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_local_batch<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&mut wire_v2::Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        imported:&[&super::codex_files::ImportedText],policy:&ai_tool_broker::Policy,
        resolve_destination:impl FnOnce(&process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        mut classify:impl FnMut(&ai_context_engine::Scope,&Path,&std::fs::Metadata)
            ->ai_context_engine::retrieval::Admission,
        mut export_acl:impl FnMut(&process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<bool,ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut Terminal,
    )->Result<provider::runtime_host::AttachmentTick,HostError>{
        if current.is_empty()||current.len()!=imported.len()
            ||current.iter().zip(imported).any(|(s,i)|s.fragment.original()!=i.source()){
            return Err(provider::Error::Binding.into());
        }
        self.drive_attachments(owner,active,decoder,registry,current,policy,
            resolve_destination,|route,fragment|{
                let mut candidates=imported.iter().filter(|i|i.source()==fragment.original());
                let Some(source)=candidates.next()else{return Ok((false,false));};
                if candidates.next().is_some()||source.check_fragment(route,fragment,&mut classify).is_err(){
                    return Ok((false,false));
                }
                let allowed=export_acl(route,fragment)?;
                // Check the file again after the independently supplied ACL.
                let current=source.check_fragment(route,fragment,&mut classify).is_ok();
                Ok((current,current&&allowed))
            },terminal).await
    }
    /// Drive an already prepared local batch, then hand the exact same
    /// worker to the normal turn supervisor. The proposal never enables
    /// the ordinary text controller until its one-use send succeeds.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn supervise_local_batch<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&mut wire_v2::Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        imported:&[&super::codex_files::ImportedText],policy:&ai_tool_broker::Policy,
        mut resolve_destination:impl FnMut(&process::managed::TextRoute)
            ->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        mut classify:impl FnMut(&ai_context_engine::Scope,&Path,&std::fs::Metadata)
            ->ai_context_engine::retrieval::Admission,
        mut export_acl:impl FnMut(&process::managed::TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)
            ->Result<bool,ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut Terminal,store_text:bool,
        stop:impl std::future::Future<Output=()>,
        exit_review:impl FnOnce(&process::ExitScope,process::DirectExit,u64)
            ->Result<process::ExitReview,process::Error>,
    )->Result<TurnEnd,TurnFailure>{
        use std::{cell::Cell,future::{Future,poll_fn},task::Poll};
        if !Arc::ptr_eq(&self.instance,&owner.instance)||!Arc::ptr_eq(&self.instance,&active.instance)
            ||self.worker!=active.run.worker()
            ||self.hosted.mode()!=provider::runtime_host::Mode::Attachments
            ||self.hosted.check_product_instance(&self.instance).is_err()
            ||current.is_empty()||current.len()!=imported.len()
            ||current.iter().zip(imported).any(|(s,i)|s.fragment.original()!=i.source()){
            return Err(TurnFailure{cause:provider::Error::Binding.into(),broker:None,
                physical:None,stop_requested:false,inventory_fault:false});
        }
        let stopped=Cell::new(false);
        let inventory_fault=Cell::new(false);
        let key=active.run.segment().thread.binding().selection().account.clone();
        let physical=&active.physical;
        let instance=&self.instance;
        let inventory=&self.inventory;
        tokio::pin!(stop);
        let mut gate=async ||->Result<(),HostError>{
            if stopped.get()||poll_fn(|cx|Poll::Ready(stop.as_mut().poll(cx).is_ready())).await{
                stopped.set(true);return Err(provider::Error::Busy.into());
            }
            physical.check().map_err(|_|provider::Error::Binding)?;
            owner.native_gate(instance,&key).await?;
            if inventory.serve_once(owner).await.is_err(){inventory_fault.set(true);}
            if poll_fn(|cx|Poll::Ready(stop.as_mut().poll(cx).is_ready())).await{
                stopped.set(true);return Err(provider::Error::Busy.into());
            }
            Ok(())
        };
        let result=async{
            let mut ticks=tokio::time::interval(Duration::from_millis(20));
            ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop{
                ticks.tick().await;
                let tick=self.hosted.drive_attachments_terminal_guarded(instance,&mut active.run,
                    decoder,registry,current,policy,&mut resolve_destination,
                    |route,fragment|{
                        let mut candidates=imported.iter().filter(|i|i.source()==fragment.original());
                        let Some(source)=candidates.next()else{return Ok((false,false));};
                        if candidates.next().is_some()||source.check_fragment(route,fragment,&mut classify).is_err(){
                            return Ok((false,false));
                        }
                        let allowed=export_acl(route,fragment)?;
                        let current=source.check_fragment(route,fragment,&mut classify).is_ok();
                        Ok((current,current&&allowed))
                    },terminal,clock,&mut gate).await?;
                if tick.ticket.is_some(){
                    // A request receipt is not a terminal result. The
                    // ordinary supervisor performs all response polling.
                    if self.hosted.mode()!=provider::runtime_host::Mode::Active{
                        return Err(provider::Error::ReconciliationRequired.into());
                    }
                    break Ok::<(),HostError>(());
                }
            }
        }.await;
        drop(gate);
        match result{
            Ok(())=>{
                let mut end=self.supervise_turn(owner,active,decoder,terminal,store_text,
                    stop.as_mut(),exit_review).await;
                // Preserve faults observed while serving the attachment mode.
                match &mut end{
                    Ok(TurnEnd::Published{inventory_fault:f,..})|
                    Ok(TurnEnd::ReviewDeclined{inventory_fault:f})|
                    Ok(TurnEnd::Stopped{inventory_fault:f,..})=>*f|=inventory_fault.get(),
                    Err(f)=>f.inventory_fault|=inventory_fault.get(),
                }
                end
            }
            Err(cause)=>{
                self.hosted.seal();
                let broker=owner.suspend().await.err();
                let physical=self.hosted.stop_owned(&mut active.run,true,clock,exit_review).await;
                match(stopped.get(),broker,physical){
                    (true,None,Ok(exit))=>Ok(TurnEnd::Stopped{exit,inventory_fault:inventory_fault.get()}),
                    (stop_requested,broker,physical)=>Err(TurnFailure{cause,broker,
                        physical:Some(physical),stop_requested,inventory_fault:inventory_fault.get()}),
                }
            }
        }
    }

    /// Discard a prepared but unconsumed attachment batch only after a
    /// separate operator decision; this does not send its saved prompt.
    #[cfg(feature="codex-attachment-service")]
    pub async fn discard_attachments<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&wire_v2::Decoder,terminal:&mut Terminal,
    )->Result<(),HostError>{
        if !Arc::ptr_eq(&self.instance,&active.instance)||self.worker!=active.run.worker()
            ||self.hosted.mode()!=provider::runtime_host::Mode::Attachments{
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        if !terminal.challenge("Discard the prepared Codex attachment batch without sending anything?",Duration::from_secs(20)).await.unwrap_or(false){
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        self.hosted.enter_active(&self.instance,active.expected.clone(),&mut active.run,decoder,true,clock).await?;
        if let Err(e)=active.gate(owner).await{
            self.hosted.seal();let _=owner.suspend().await;return Err(e.into());
        }
        Ok(())
    }
    /// Offer compaction on the exact retained worker. No F01 run is
    /// created until an independently reviewed maintenance intent is consumed.
    pub async fn offer_maintenance<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder, maintenance: ai_domain::RunId, correlation: ai_domain::CorrelationId,
    ) -> Result<(), HostError> {
        if !Arc::ptr_eq(&self.instance,&active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let mut nonce=[0u8;32];
        getrandom::fill(&mut nonce).map_err(|_|provider::Error::Binding)?;
        self.hosted.enter_deferred_maintenance(&self.instance,maintenance,correlation,
            &mut active.run,decoder,nonce,clock).await?;
        if let Err(e)=active.gate(owner).await {
            self.hosted.seal();
            let _=owner.suspend().await;
            return Err(e.into());
        }
        Ok(())
    }
    /// Withdraw or expire only an unadmitted proposal. The previous run
    /// and retained native checkpoint stay unchanged.
    pub async fn discard_maintenance<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder,
    ) -> Result<(), HostError> {
        if !Arc::ptr_eq(&self.instance,&active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        self.hosted.discard_deferred_maintenance(&self.instance,&mut active.run,decoder,clock).await?;
        if let Err(e)=active.gate(owner).await {
            self.hosted.seal();
            let _=owner.suspend().await;
            return Err(e.into());
        }
        Ok(())
    }
    /// Consume the reviewed proposal, commit a separate canonical
    /// maintenance receipt and synchronize the retained successor binding.
    /// No implicit prompt, fabricated occupancy or automatic new turn.
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_maintenance<A>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder, compact_gate: &mut pg::compaction::Gate,
        access: pg::lifecycle::AccessReview, resume: pg::lifecycle::sessions::ResumeReview,
        timeout_ms: u64, terminal: &mut Terminal,
        review: impl FnOnce(&process::reuse::Retention,&pg::lifecycle::Lease)
            -> Result<(process::reuse::Review,pg::compaction::Live,pg::compaction::Review),process::Error>,
    ) -> Result<Option<provider::CompactResult>, HostError>
    where A: wire_v2::journal_host::Authority + process::compact::Host {
        if !Arc::ptr_eq(&self.instance,&active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let key=active.run.segment().thread.binding().selection().account.clone();
        let physical=&active.physical;
        let instance=&self.instance;
        let inventory=&self.inventory;
        // Deferred admission derives the actual sequence transactionally.
        // Zero cannot authorize the legacy preadmitted-run path.
        let result=self.hosted.drive_maintenance_terminal_guarded(instance,&mut active.run,
            decoder,compact_gate,access,resume,0,timeout_ms,terminal,clock,
            async || {
                physical.check().map_err(|_|provider::Error::Binding)?;
                owner.native_gate(instance,&key).await?;
                let _=inventory.serve_once(owner).await;
                Ok(())
            },review).await;
        let maintained=owner.maintain_once().await.map_err(|_|HostError::from(provider::Error::Binding))
            .and_then(|_|active.physical.check().map_err(|_|HostError::from(provider::Error::Binding)));
        match (result,maintained) {
            (Ok(result),Ok(())) => {
                if result.is_some() {
                    active.expected.run=active.run.lease().run.clone();
                    active.expected.runtime_generation=active.run.segment().generation;
                }
                Ok(result)
            }
            (Err(e),_)|(_,Err(e)) => {
                self.hosted.seal();
                let _=owner.suspend().await;
                Err(e)
            }
        }
    }
    /// Continue on the same retained process and same native thread.
    /// F01 creates exactly one successor, not a replay of the old run.
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_successor<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder, next: ai_domain::RunId, correlation: &ai_domain::CorrelationId,
        access: pg::lifecycle::AccessReview, resume: pg::lifecycle::sessions::ResumeReview,
        frame_limit: usize, terminal: &mut Terminal,
        review: impl FnOnce(&process::reuse::Retention, &pg::lifecycle::Lease)
            -> Result<process::reuse::Review, process::Error>,
    ) -> Result<(), HostError> {
        if !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let result = async {
            let (db, broker) = owner.ready_parts().map_err(|_| provider::Error::Binding)?;
            let physical=&active.physical;
            self.hosted.resume_successor_terminal(db, broker, &mut active.run, decoder,
                next.clone(), correlation, access, resume, frame_limit, terminal, clock,
                move |retention,lease|{
                    physical.check().map_err(|_|process::Error::Review)?;
                    let reviewed=review(retention,lease)?;
                    physical.check().map_err(|_|process::Error::Review)?;
                    Ok(reviewed)
                }).await
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding))
            .and_then(|_| active.physical.check().map_err(|_| HostError::from(provider::Error::Binding)));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        result.and(maintained)?;
        active.expected.run = next;
        active.expected.runtime_generation = active.run.segment().generation;
        Ok(())
    }
    /// Explicit clean retirement of a parked worker, including one parked
    /// after compaction. Cleanup is available with the broker suspended.
    /// Keep publication, kernel observation and broker maintenance distinct.
    pub async fn close_retained<A>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_,A>,
        terminal: &mut Terminal,
    ) -> Result<RetainedClose,HostError>
    where A: wire_v2::journal_host::Authority + process::retirement::RetainedExitAuthority {
        if !Arc::ptr_eq(&self.instance,&owner.instance)
            || !Arc::ptr_eq(&self.instance,&active.instance)
            || self.worker!=active.run.worker() || !active.run.retained() {
            return Err(provider::Error::Binding.into());
        }
        let prompt=format!("Close retained Codex worker for account {} epoch {}, run {}. No logout or automatic restart.",
            active.expected.account.id.escape_default(),active.expected.account.epoch,
            active.expected.run.as_str().escape_default());
        if !terminal.challenge(&prompt,Duration::from_secs(20)).await.unwrap_or(false) {
            return Err(provider::Error::Binding.into());
        }
        let report=self.hosted.close_retained(&mut active.run,true,clock).await;
        let group_empty=active.physical.observe_empty();
        let broker=owner.maintain_once().await;
        if report.as_ref().map_or(true,|r|r.publication.is_err())
            || !matches!(&group_empty,Ok(true)) || broker.is_err() {
            self.hosted.seal();
            let suspension=owner.suspend().await;
            return Ok(RetainedClose { report,group_empty,broker,suspension:Some(suspension) });
        }
        Ok(RetainedClose { report,group_empty,broker,suspension:None })
    }
    /// Service the retained conversation between completed turns and
    /// after compaction, without starting a provider operation.
    pub async fn serve_retained_idle<A:wire_v2::journal_host::Authority>(
        &mut self,owner:&mut ProductCredentials,active:&mut ProductActive<'_,A>,
        decoder:&wire_v2::Decoder,
    )->Result<bool,HostError>{
        if !Arc::ptr_eq(&self.instance,&active.instance)||self.worker!=active.run.worker(){
            return Err(provider::Error::Binding.into());
        }
        let result=async{
            active.gate(owner).await?;
            let _=self.inventory.serve_once(owner).await;
            let handled=self.hosted.serve_retained_idle(&self.instance,&mut active.run,decoder,clock).await?;
            active.gate(owner).await?;
            Ok::<bool,HostError>(handled)
        }.await;
        if result.is_err(){self.hosted.seal();let _=owner.suspend().await;}
        result
    }
    /// Completed history remains readable without reissuing a provider RPC.
    pub async fn serve_published_history(&self, owner: &mut ProductCredentials) -> Result<bool, HostError> {
        if !Arc::ptr_eq(&self.instance, &owner.instance) || !self.hosted.terminal_published() {
            return Err(provider::Error::Binding.into());
        }
        owner.maintain_once().await.map_err(|_| provider::Error::Binding)?;
        self.inventory.serve_once(owner).await?;
        self.hosted.serve_history_once(&self.instance, clock).await
    }
    /// Preserve the underlying runtime for explicitly reviewed terminal
    /// publication, maintenance or physical cleanup by the trusted owner.
    pub fn into_hosted(self) -> HostedRuntime<'a> { self.hosted }
}
