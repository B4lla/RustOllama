//! Product composition of the native Codex runtime imported from PR #32.
//! Physical identity, cgroup and release authority remain explicit inputs.
//! No second F01 lease, synthetic provider thread or automatic account fallback.
use super::*;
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
    inner: admission::Reserved,
    instance: Arc<Instance>,
}
pub struct ProductStarting {
    inner: admission::Starting,
    instance: Arc<Instance>,
}
pub struct ProductReady {
    inner: admission::Ready,
    instance: Arc<Instance>,
}
pub enum AttachFailure {
    Denied(ProductReady),
    Rejected(Rejected),
}
pub struct ProductActive<'a, A: wire_v2::journal_host::Authority> {
    run: ActiveRun<'a, A, LinuxCodexAnchor>,
    expected: provider::ExpectedBinding,
    instance: Arc<Instance>,
}
pub struct ProductRuntime<'a> {
    hosted: HostedRuntime<'a>,
    instance: Arc<Instance>,
    worker: pg::lifecycle::WorkerId,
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
        result.and(checked).and(maintained)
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
            let inner = admission::create_and_reserve(db, uid, broker, pool, book, &mut journal.journal,
                &mut journal.anchor, authority, request, correlation, clock).await?;
            Ok(ProductReserved { inner, instance: Arc::clone(db) })
        }.await;
        // A failed post-check leaves a durable reservation, not a live child.
        let checked = self.check_codex_anchored(journal).await.map_err(|_| E::Review);
        let maintained = self.maintain_once().await.map_err(|_| E::Review);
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

    async fn check_process_owner(&mut self, instance: &Arc<Instance>, journal: &mut ProductCodexJournal)
        -> Result<(), admission::Error> {
        if !Arc::ptr_eq(&self.instance, instance) { return Err(admission::Error::Review); }
        self.check_codex_anchored(journal).await.map_err(|_| admission::Error::Review)?;
        self.maintain_once().await.map_err(|_| admission::Error::Review)?;
        self.ready_parts().map_err(|_| admission::Error::Review)?;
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
        pool: &mut Pool, prepared: process::Prepared, review: process::LaunchReview,
        authority: &mut impl process::admission::Authority, group: process::cgroup::Group,
    ) -> Result<ProductStarting, admission::Error> {
        owner.check_process_owner(&self.instance, journal).await?;
        let inner = self.inner.launch(pool, prepared, review, &journal.journal,
            &mut journal.anchor, authority, group, clock)?;
        Ok(ProductStarting { inner, instance: self.instance })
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
        owner.check_process_owner(&self.instance, journal).await?;
        let result = self.inner.bootstrap(pool, &journal.journal, &mut journal.anchor,
            authority, review, connection, decoder, host, observation, timeout_ms, clock).await;
        let checked = owner.check_process_owner(&self.instance, journal).await;
        if result.is_err() || checked.is_err() { let _ = owner.suspend().await; }
        result.and(checked)
    }
    pub fn take_ready(&mut self) -> Option<ProductReady> {
        Some(ProductReady { inner: self.inner.take_ready()?, instance: Arc::clone(&self.instance) })
    }
    pub fn into_retirement(self) -> Option<RetiringProcess> { self.inner.into_retirement() }
}
impl ProductReady {
    pub fn into_retirement(self) -> RetiringProcess { self.inner.into_retirement() }
    pub async fn attach<'a, A: wire_v2::journal_host::Authority>(
        self, owner: &mut ProductCredentials, journal: &'a mut ProductCodexJournal,
        pool: &'a mut Pool, book: &'a mut Book, authority: &'a mut A, frame_limit: usize,
    ) -> Result<ProductActive<'a, A>, AttachFailure> {
        if owner.check_process_owner(&self.instance, journal).await.is_err() {
            return Err(AttachFailure::Denied(self));
        }
        let Ok(now) = SystemClock.now_ms() else { return Err(AttachFailure::Denied(self)); };
        let (run, expected) = self.inner.attach(pool, book, &mut journal.journal,
            &mut journal.anchor, authority, now, frame_limit).map_err(AttachFailure::Rejected)?;
        Ok(ProductActive { run, expected, instance: self.instance })
    }
}
impl<'a, A: wire_v2::journal_host::Authority> ProductActive<'a, A> {
    pub fn expected(&self) -> &provider::ExpectedBinding { &self.expected }
    async fn gate(&self, owner: &mut ProductCredentials) -> Result<(), provider::Error> {
        let key = &self.run.segment().thread.binding().selection().account;
        owner.native_gate(&self.instance, key).await
    }
    /// Open the first reviewed native thread; no arbitrary RPC or write
    /// authority. The native host independently verifies the response.
    pub async fn open_thread(&mut self, owner: &mut ProductCredentials,
        review: wire_v2::threads::Review, decoder: &wire_v2::Decoder, timeout_ms: u64,
        terminal: &mut Terminal,
    ) -> Result<codex::Ticket, provider::Error> {
        self.gate(owner).await?;
        if review.resume.is_some() { return Err(provider::Error::Binding); }
        let remaining = review.expires_ms.checked_sub(clock()).filter(|v| *v > 0)
            .ok_or(provider::Error::Binding)?;
        let prompt = format!("Open first Codex thread, account {:?}, run {:?}, model {:?}, cwd {:?}.",
            self.expected.account.id, self.expected.run.as_str(), review.model, review.cwd);
        if !terminal.challenge(&prompt, Duration::from_millis(remaining.min(20_000)))
            .await.map_err(|_| provider::Error::Binding)? { return Err(provider::Error::Binding); }
        self.gate(owner).await?;
        let result = self.run.open_thread(review, decoder, timeout_ms, clock).await.map_err(provider::Error::from);
        let maintained = owner.maintain_once().await.map_err(|_| provider::Error::Binding);
        if result.is_err() || maintained.is_err() { let _ = owner.suspend().await; }
        match (result, maintained) { (Ok(t), Ok(())) => Ok(t), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    pub async fn poll_thread(&mut self, owner: &mut ProductCredentials, decoder: &mut wire_v2::Decoder,
        timeout_ms: u64, evidence: impl FnMut(ai_domain::EvidenceId)
            -> Result<(), pg::lifecycle::dispatch::transport::Error>,
    ) -> Result<process::ReadProgress, provider::Error> {
        self.gate(owner).await?;
        let result = self.run.poll(decoder, timeout_ms, clock, evidence).await.map_err(provider::Error::from);
        let maintained = owner.maintain_once().await.map_err(|_| provider::Error::Binding);
        if result.is_err() || maintained.is_err() { let _ = owner.suspend().await; }
        match (result, maintained) { (Ok(p), Ok(())) => Ok(p), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Bind an independently reviewed native reference to F01, then expose
    /// the authenticated runtime and composer sockets for this exact run.
    pub async fn publish_thread(&mut self, owner: &mut ProductCredentials,
        link: pg::lifecycle::dispatch::NativeLink, decoder: &wire_v2::Decoder,
    ) -> Result<ProductRuntime<'a>, HostError> {
        self.gate(owner).await?;
        let result = async {
            let now = SystemClock.now_ms().map_err(|_| provider::Error::Binding)?;
            self.run.bind_native(now, link, decoder).map_err(provider::Error::from)?;
            let uid = linux::local_uid()?;
            provider::bind_session(&self.instance, uid, &self.expected, &mut self.run, decoder, clock).await?;
            let mut hosted = HostedRuntime::bind_with_history(Arc::clone(&self.instance), self.expected.clone(), clock()).await?;
            hosted.pin_worker(self.run.worker())?;
            Ok(ProductRuntime { hosted, instance: Arc::clone(&self.instance), worker: self.run.worker() })
        }.await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding));
        if result.is_err() || maintained.is_err() { let _ = owner.suspend().await; }
        match (result, maintained) { (Ok(h), Ok(())) => Ok(h), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Cleanup still requires independent physical release evidence.
    pub fn into_run(self) -> ActiveRun<'a, A, LinuxCodexAnchor> { self.run }
}
impl<'a> ProductRuntime<'a> {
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
        let result = self.hosted.drive_active_terminal(&self.instance, &mut active.run, decoder, terminal, clock).await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        match (result, maintained) { (Ok(t), Ok(())) => Ok(t), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Persist the exact completed provider turn and optional response
    /// text with a fresh terminal approval. A lost commit reply seals the
    /// runtime; the canonical event must be inspected, never replayed.
    pub async fn publish_terminal<A: wire_v2::journal_host::Authority>(
        &mut self, owner: &mut ProductCredentials, active: &mut ProductActive<'_, A>,
        decoder: &wire_v2::Decoder, expected_sequence: u64, store_text: bool,
        terminal: &mut Terminal,
    ) -> Result<provider::ImportedHistory, HostError> {
        if !Arc::ptr_eq(&self.instance, &active.instance) || self.worker != active.run.worker() {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let plan = self.hosted.review_terminal(&self.instance, &mut active.run, decoder,
            expected_sequence, store_text, clock).await?;
        let now = SystemClock.now_ms().map_err(|_| provider::Error::Binding)?;
        let remaining = plan.expires_ms().checked_sub(now).filter(|v| *v > 0)
            .ok_or(provider::Error::Binding)?;
        let digest = plan.digest();
        let fingerprint = digest.iter().map(|b| format!("{b:02x}")).collect::<Vec<_>>().join("");
        let prompt = format!("Publish reviewed Codex terminal event. Account {:?}, session {:?}, run {:?}, sequence {}, outcome {:?}, store response text {}, digest {}.",
            active.expected.account.id, active.expected.session.as_str(), active.expected.run.as_str(),
            expected_sequence, plan.state(), plan.stores_text(), fingerprint);
        if !terminal.challenge(&prompt, Duration::from_millis(remaining.min(20_000)))
            .await.map_err(|_| provider::Error::Binding)? {
            return Err(provider::Error::Binding.into());
        }
        active.gate(owner).await?;
        let reviewed_ms = SystemClock.now_ms().map_err(|_| provider::Error::Binding)?;
        if reviewed_ms < now || reviewed_ms >= plan.expires_ms() {
            return Err(provider::Error::Binding.into());
        }
        let confirmation = provider::PromptConfirmation { digest, confirmed: true, reviewed_ms };
        let result = self.hosted.publish_terminal(&self.instance, plan, confirmation, &mut active.run,
            decoder, clock).await;
        let maintained = owner.maintain_once().await.map_err(|_| HostError::from(provider::Error::Binding));
        if result.is_err() || maintained.is_err() {
            self.hosted.seal();
            let _ = owner.suspend().await;
        }
        match (result, maintained) { (Ok(v), Ok(())) => Ok(v), (Err(e), _) | (_, Err(e)) => Err(e) }
    }
    /// Completed history remains readable without reissuing a provider RPC.
    pub async fn serve_published_history(&self, owner: &mut ProductCredentials) -> Result<bool, HostError> {
        if !Arc::ptr_eq(&self.instance, &owner.instance) || !self.hosted.terminal_published() {
            return Err(provider::Error::Binding.into());
        }
        owner.maintain_once().await.map_err(|_| provider::Error::Binding)?;
        self.hosted.serve_history_once(&self.instance, clock).await
    }
    /// Preserve the underlying runtime for explicitly reviewed terminal
    /// publication, maintenance or physical cleanup by the trusted owner.
    pub fn into_hosted(self) -> HostedRuntime<'a> { self.hosted }
}
