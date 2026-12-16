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
// Discovery can locate an explicitly prepared maintenance offer after
// terminal publication. It cannot resurrect a consumed plan or ordinary
// terminal cache. The existing controller still validates UID and expiry.
fn discoverable(pinned:bool,published:bool,maintenance_offer:bool)->bool{
    pinned&&(!published||maintenance_offer)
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
    /// Change the lifetime of the attachment plan storage only when
    /// there is no attachment controller to carry borrowed fragments.
    /// Preserve the listener, history, revision and worker exactly.
    pub fn rebind_attachment_storage<'b>(self)->Result<HostedRuntime<'b>,Self>{
        if self.mode()==Mode::Attachments{return Err(self);}
        let Self{listener,history,controller,expected,reconcile,published_terminal,closed,worker}=self;
        let controller=match controller{
            Controller::Active(e)=>Controller::Active(e),
            Controller::Maintenance(e)=>Controller::Maintenance(e),
            #[cfg(not(feature="codex-attachment-service"))]
            Controller::Marker(_)=>Controller::Marker(std::marker::PhantomData),
            #[cfg(feature="codex-attachment-service")]
            Controller::Attachments(e)=>return Err(Self{
                listener,history,controller:Controller::Attachments(e),expected,
                reconcile,published_terminal,closed,worker,
            }),
        };
        Ok(HostedRuntime{listener,history,controller,expected,reconcile,published_terminal,closed,worker})
    }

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
    #[cfg(feature="linux-product-credentials")]
    pub(crate) fn check_product_instance(&self,db:&Instance)->Result<(),HostError>{
        if self.closed||self.reconcile||self.history.as_ref().is_none_or(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        Ok(())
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
    pub(crate) fn pin_worker(&mut self, worker: pg::lifecycle::WorkerId) -> Result<(), Error> {
        if self.worker.is_some_and(|w| w != worker) {
            return Err(Error::Binding);
        }
        self.worker = Some(worker);
        Ok(())
    }
    /// A supervisor may close both IPC surfaces before attempting
    /// physical cleanup; this never publishes a terminal or releases a hold.
    #[cfg(feature="linux-product-credentials")]
    pub(crate) fn fence_supervision(&mut self){self.seal();}
    #[cfg(feature="linux-product-credentials")]
    pub(crate) fn claim_supervision<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&ActiveRun<'_,A,S>,
    )->Result<(),HostError>{
        let selected=&run.segment().thread.binding().selection().account;
        if self.closed||self.reconcile||self.published_terminal||self.mode()!=Mode::Active
            ||run.status()!=pg::lifecycle::process::managed::OwnerStatus::Active
            ||run.lease().run!=self.expected.run
            ||run.segment().generation!=self.expected.runtime_generation
            ||selected.provider.as_str()!="codex"||selected.account.as_str()!=self.expected.account.id
            ||self.history.as_ref().is_none_or(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        self.pin_worker(run.worker())?;
        Ok(())
    }
    pub(crate) fn seal(&mut self) {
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
        self.enter_maintenance_inner(db,maintenance_run,run,decoder,nonce,None,clock).await
    }
    /// Product proposal for a fresh local ID, not yet persisted as a run.
    pub async fn enter_deferred_maintenance<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,maintenance_run:RunId,correlation:ai_domain::CorrelationId,
        run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,nonce:[u8;32],clock:impl FnMut()->u64,
    )->Result<(),HostError>{
        self.enter_maintenance_inner(db,maintenance_run,run,decoder,nonce,Some(correlation),clock).await
    }
    async fn enter_maintenance_inner<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,maintenance_run:RunId,run:&mut ActiveRun<'_,A,S>,
        decoder:&Decoder,nonce:[u8;32],deferred:Option<ai_domain::CorrelationId>,mut clock:impl FnMut()->u64,
    )->Result<(),HostError>{
        let consumed=matches!(&self.controller,Controller::Maintenance(e) if !e.has_plan());
        if self.closed
            || self.reconcile
            || !self.published_terminal
            || (self.mode()!=Mode::Active&&!consumed)
            || self.controller.pending()
        {
            return Err(Error::Busy.into());
        }
        if self.worker != Some(run.worker())
            ||run.lease().run!=self.expected.run
            ||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        if consumed{
            let uid=linux::local_uid()?;
            let now=clock();
            let route=run.review_retained_route(now,decoder).map_err(Error::from)?;
            let receipt=db.provider_compaction_receipt(uid,&self.expected.session,&self.expected.run)
                .await.map_err(Error::from)?.ok_or(Error::Binding)?;
            let at=clock();
            if at<now||receipt.observed_ms>now
                ||receipt.checkpoint_after!=route.mapping.checkpoint
                ||receipt.runtime_generation!=route.retention.segment.generation
                ||run.review_retained_route(at,decoder).map_err(Error::from)?!=route{
                return Err(Error::Binding.into());
            }
        }
        let seed = next_revision(self.controller.high_water())?;
        let next = maintenance::Endpoint::prepare_inner(
            db,&self.expected,maintenance_run,run,decoder,nonce,seed,deferred,clock,
        )
        .await?;
        self.controller = Controller::Maintenance(next);
        Ok(())
    }
    /// Restore the retained predecessor without writing a cancellation
    /// event for a proposal that was never admitted. The native process
    /// stays parked; no automatic successor or message is sent.
    pub async fn discard_deferred_maintenance<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        mut clock:impl FnMut()->u64,
    )->Result<(),HostError>{
        if self.closed||self.reconcile||!self.published_terminal||self.mode()!=Mode::Maintenance
            ||self.worker!=Some(run.worker())||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        let now=clock();
        let initial=run.review_retained_route(now,decoder).map_err(Error::from)?;
        self.maintenance().ok_or(Error::Binding)?.verify_discard(db,run,decoder,now).await?;
        let at=clock();
        if at<now||run.review_retained_route(at,decoder).map_err(Error::from)?!=initial{
            self.seal();return Err(Error::Binding.into());
        }
        let seed=next_revision(self.controller.high_water())?;
        self.controller=Controller::Active(controls::Endpoint::new_seeded(self.expected.clone(),at,seed)?);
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
    /// Prepare a single batch from the canonical saved message and real
    /// F09 prepared fragments. No arbitrary client path or approval is
    /// accepted by the runtime. The host retains the registry and leases.
    #[cfg(feature="codex-attachment-service")]
    #[allow(clippy::too_many_arguments)]
    pub async fn prepare_attachment_offer<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        batch:ai_domain::JobId,message:&MessageId,sequence:u64,
        selected:&[ai_context_engine::attachment_export::codex::Attachment<'a,'_>],
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        resolve_destination:impl FnOnce(&TextRoute)->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_read:impl FnMut(&TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)->Result<bool,ai_context_engine::attachment_export::codex::Error>,
        expires_ms:u64,mut clock:impl FnMut()->u64,
    )->Result<(),HostError>{
        if self.closed||self.reconcile||self.published_terminal||self.mode()!=Mode::Active
            ||self.controller.pending()||self.worker!=Some(run.worker())
            ||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        let uid=linux::local_uid()?;
        let mut nonce=[0u8;32];getrandom::fill(&mut nonce).map_err(|_|Error::Binding)?;
        let plan=attachments::prepare(db,uid,&self.expected,run,decoder,message,sequence,selected,
            registry,resolve_destination,check_read,nonce,expires_ms,&mut clock).await?;
        self.enter_attachments(batch,plan,clock())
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
    /// One bounded poll, canonical check and local exchange in attachment
    /// mode. Never service the ordinary text controller while a batch
    /// exists, including during independent terminal confirmation.
    #[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
    async fn observe_attachments<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&mut Decoder,
        tick:&mut AttachmentTick,clock:&mut impl FnMut()->u64,
    )->Result<(),HostError>{
        if self.closed||self.reconcile||self.published_terminal||self.mode()!=Mode::Attachments
            ||self.worker!=Some(run.worker())||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        let uid=linux::local_uid()?;
        let result=async{
            self.attachments().ok_or(Error::Binding)?.revalidate(db,run,decoder,&mut *clock).await?;
            let mut polled=poll_recorded(db,uid,&self.expected,run,decoder,20,&mut *clock).await?;
            if tick.evidence.len().saturating_add(polled.evidence.len())>1024{
                return Err(Error::ReconciliationRequired.into());
            }
            tick.evidence.append(&mut polled.evidence);
            tick.handled|=self.serve_history_once(db,&mut *clock).await?;
            self.attachments().ok_or(Error::Binding)?.revalidate(db,run,decoder,&mut *clock).await?;
            tick.handled|=self.serve_one(20,&mut *clock).await?;
            Ok::<(),HostError>(())
        }.await;
        // A failed observation is not permission to downgrade to text.
        if result.is_err(){self.seal();}
        result
    }
    /// Drive the exclusive attachment offer through a real local human
    /// review. During review keep polling and allow withdrawal. Send only
    /// after a fresh canonical check and exact one-use F09 confirmation.
    /// No implicit text-only fallback, no replay after a partial effect.
    #[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_attachments_terminal<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&mut Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        policy:&ai_tool_broker::Policy,
        resolve_destination:impl FnOnce(&TextRoute)->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_acl:impl FnMut(&TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)->Result<(bool,bool),ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut crate::provider_auth_launcher::Terminal,clock:impl FnMut()->u64,
    )->Result<AttachmentTick,HostError>{
        self.drive_attachments_terminal_guarded(db,run,decoder,registry,current,policy,
            resolve_destination,check_acl,terminal,clock,async ||Ok(())).await
    }
    /// Product callers keep their credential broker live throughout the
    /// human review, including the final observation before native I/O.
    #[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_attachments_terminal_guarded<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&mut Decoder,
        registry:&ai_context_engine::attachment_lifecycle::Registry,
        current:&[ai_context_engine::attachment_export::codex::Attachment<'_,'_>],
        policy:&ai_tool_broker::Policy,
        resolve_destination:impl FnOnce(&TextRoute)->Result<ai_context_engine::attachment_export::Destination,ai_context_engine::attachment_export::codex::Error>,
        check_acl:impl FnMut(&TextRoute,&ai_context_engine::attachment_context::Prepared<'_>)->Result<(bool,bool),ai_context_engine::attachment_export::codex::Error>,
        terminal:&mut crate::provider_auth_launcher::Terminal,mut clock:impl FnMut()->u64,
        mut gate:impl std::ops::AsyncFnMut()->Result<(),HostError>,
    )->Result<AttachmentTick,HostError>{
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let mut tick=AttachmentTick{handled:false,evidence:Vec::new(),ticket:None};
        self.observe_attachments(db,run,decoder,&mut tick,&mut clock).await?;
        let Some(intent)=self.attachments().and_then(|e|e.pending().cloned()) else{return Ok(tick);};
        let now=clock();
        let (description,digest)=self.attachments().ok_or(Error::Binding)?.local_review(&intent,now)?;
        let remaining=intent.expires_ms().checked_sub(now).ok_or(Error::Binding)?;
        if remaining==0{return Err(Error::Binding.into());}
        let challenge=terminal.challenge(&description,Duration::from_millis(remaining.min(30_000)));
        tokio::pin!(challenge);
        let mut timer=tokio::time::interval(Duration::from_millis(20));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let approved=loop{
            if clock()>=intent.expires_ms()||self.attachments().and_then(|e|e.pending())!=Some(&intent){break false;}
            tokio::select!{
                biased;
                result=&mut challenge=>break result.unwrap_or(false),
                _=timer.tick()=>{
                    if let Err(e)=gate().await{self.seal();return Err(e);}
                    self.observe_attachments(db,run,decoder,&mut tick,&mut clock).await?;
                },
            }
        };
        if !approved||clock()>=intent.expires_ms()||self.attachments().and_then(|e|e.pending())!=Some(&intent){
            if let Some(e)=self.attachments(){e.discard_pending(&intent)?;}
            return Ok(tick);
        }
        if let Err(e)=gate().await{self.seal();return Err(e);}
        self.observe_attachments(db,run,decoder,&mut tick,&mut clock).await?;
        if let Err(e)=gate().await{self.seal();return Err(e);}
        if self.attachments().and_then(|e|e.pending())!=Some(&intent){return Ok(tick);}
        let (_,fresh)=self.attachments().ok_or(Error::Binding)?.local_review(&intent,clock())?;
        if fresh!=digest{return Err(Error::Binding.into());}
        let mut confirmation=AttachmentApproval{intent:Some(intent.clone()),digest};
        // Install the uncertainty fence BEFORE the consuming async call.
        // Keep the existing history only on fully successful send/sample.
        let history=self.history.take();self.seal();
        let ticket=match &mut self.controller{
            Controller::Attachments(e)=>e.execute(&intent,&mut confirmation,db,run,decoder,
                registry,current,policy,resolve_destination,check_acl,2_000,&mut clock).await?,
            _=>return Err(Error::Binding.into()),
        };
        let seed=next_revision(self.controller.high_water())?;
        let mut next=controls::Endpoint::new_seeded(self.expected.clone(),clock(),seed)?;
        next.sample(db,run,decoder,&mut clock).await?;
        self.pin_worker(run.worker())?;
        self.controller=Controller::Active(next);self.history=history;self.reconcile=false;
        tick.ticket=Some(ticket);Ok(tick)
    }

    /// One product-facing active tick on the already admitted and bound
    /// native owner. There is no worker creation or hidden task. A terminal
    /// receipt is not polled again. The caller retains cleanup authority.
    pub async fn observe_active<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &mut Decoder,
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
        // A terminal receipt can precede the outstanding interrupt acknowledgement.
        let poll = if terminal && !run.native_reply_pending() {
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
        Ok(ActiveTick::Observed { poll, handled })
    }
    fn pending_active(&self) -> Option<&controls::Intent> {
        match &self.controller {
            Controller::Active(e) => e.pending(),
            _ => None,
        }
    }
    /// Legacy trusted confirmation adapter, retaining existing semantics.
    pub async fn drive_active<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &mut Decoder,
        confirmation: &mut impl controls::Confirmation,
        mut clock: impl FnMut() -> u64,
    ) -> Result<ActiveTick, HostError> {
        let observed = self.observe_active(db,run,decoder,&mut clock).await?;
        self.execute_observed(observed,db,run,decoder,confirmation,clock).await
    }
    async fn execute_observed<A: Authority, S: AnchorStore>(
        &mut self,
        observed: ActiveTick,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        confirmation: &mut impl controls::Confirmation,
        mut clock: impl FnMut()->u64,
    ) -> Result<ActiveTick, HostError> {
        let (poll,handled)=match observed {
            ActiveTick::Observed{poll,handled}=>(poll,handled),
            ActiveTick::TerminalPublished=>return Ok(ActiveTick::TerminalPublished),
            ActiveTick::Effect{..}=>return Err(Error::Binding.into()),
        };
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
    /// Product terminal confirmation, bound to the exact pending intent
    /// and full reviewed text/route. While the human decides, continue
    /// polling and serving withdrawal. The challenge cannot execute a
    /// provider action; the existing execute path rechecks all live gates.
    #[cfg(feature="canonical-provider-host")]
    pub async fn drive_active_terminal<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A,S>,
        decoder: &mut Decoder,
        terminal: &mut crate::provider_auth_launcher::Terminal,
        clock: impl FnMut()->u64,
    ) -> Result<ActiveTick,HostError> {
        self.drive_active_terminal_guarded(db,run,decoder,terminal,clock,async ||Ok(())).await
    }
    /// Product-only gate is checked before observing, while awaiting
    /// human approval and immediately before consuming the exact intent.
    /// The caller can service the same broker/inventory or latch shutdown.
    #[cfg(feature="canonical-provider-host")]
    pub async fn drive_active_terminal_guarded<A: Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&mut Decoder,
        terminal:&mut crate::provider_auth_launcher::Terminal,mut clock:impl FnMut()->u64,
        mut gate:impl std::ops::AsyncFnMut()->Result<(),HostError>,
    )->Result<ActiveTick,HostError>{
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let mut observed=self.observe_active(db,run,decoder,&mut clock).await?;
        let Some(intent)=self.pending_active().cloned() else{return Ok(observed);};
        let now=clock();
        if now>=intent.expires_ms(){self.reject_active(&intent)?;return Ok(observed);}
        let plan=if intent.action()==wire::Action::SendSavedText{
            let (id,seq)=intent.message().ok_or(Error::Binding)?;
            let mut nonce=[0u8;32];
            getrandom::fill(&mut nonce).map_err(|_|Error::Binding)?;
            match prepare_saved_prompt_until(db,linux::local_uid()?,&self.expected,
                run,decoder,id,seq,nonce,intent.expires_ms(),&mut clock).await {
                Ok(plan)=>Some(plan),
                Err(e)=>{
                    self.reject_active(&intent)?;
                    return Err(e.into());
                }
            }
        }else{None};
        let mut description=format!(
            "Codex action {:?} / account {} / epoch {} / session {} / run {} / revision {}",
            intent.action(), self.expected.account.id.escape_default(),self.expected.account.epoch,
            intent.session().as_str().escape_default(),intent.run().as_str().escape_default(),intent.revision()
        );
        if let Some(p)=&plan{
            // Escape all non-ASCII/control characters, including bidi
            // controls. Never allow saved text to inject terminal commands.
            use std::fmt::Write as _;
            let selection=p.route.binding().selection();
            let _=write!(description,
                "\nConversation: {}\nModel: {}\nSaved message: {} #{}\nExact escaped outgoing text ({} bytes):\n{}",
                selection.scope.conversation.as_str().escape_default(),
                selection.model.as_str().escape_default(),p.message_id().as_str().escape_default(),
                p.sequence(),p.preview().len(),p.preview().escape_default());
        }
        let deadline=plan.as_ref().map_or(intent.expires_ms(),|p|p.expires_ms().min(intent.expires_ms()));
        let at=clock();
        if at<now||at>=deadline{self.reject_active(&intent)?;return Ok(observed);}
        let review=terminal.challenge(&description,Duration::from_millis((deadline-at).min(15_000)));
        tokio::pin!(review);
        let mut timer=tokio::time::interval(Duration::from_millis(20));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let approved=loop{
            if self.pending_active()!=Some(&intent)||clock()>=deadline{break false;}
            tokio::select!{
                biased;
                result=&mut review=>break result.unwrap_or(false),
                _=timer.tick()=>{
                    if let Err(e)=gate().await{self.seal();return Err(e);}
                    let next=self.observe_active(db,run,decoder,&mut clock).await?;
                    observed=match merge_observed(observed,next){Ok(v)=>v,Err(e)=>{self.seal();return Err(e);}};
                }
            }
        };
        if !approved||self.pending_active()!=Some(&intent)||clock()>=deadline{
            self.reject_active(&intent)?;
            return Ok(observed);
        }
        // A final complete sample checks custody and any queued withdrawal
        // before consuming the independently reviewed effect.
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let next=self.observe_active(db,run,decoder,&mut clock).await?;
        observed=match merge_observed(observed,next){Ok(v)=>v,Err(e)=>{self.seal();return Err(e);}};
        if let Err(e)=gate().await{self.seal();return Err(e);}
        if self.pending_active()!=Some(&intent)||clock()>=deadline{
            self.reject_active(&intent)?;
            return Ok(observed);
        }
        let mut confirmation=TerminalApproval{intent:Some(intent.clone()),text:plan,deadline,confirmed:false};
        self.execute_observed(observed,db,run,decoder,&mut confirmation,clock).await
    }
    #[cfg(feature="canonical-provider-host")]
    fn reject_active(&mut self,intent:&controls::Intent)->Result<(),HostError>{
        if let Controller::Active(e)=&mut self.controller{e.reject(intent)?;}
        Ok(())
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
    /// Concrete local terminal review of the exact native outcome and
    /// optional complete assistant content. Derive event sequence from F01
    /// instead of accepting a guessed sequence from the client.
    #[cfg(feature="canonical-provider-host")]
    pub async fn finish_terminal<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        store_text:bool,terminal:&mut crate::provider_auth_launcher::Terminal,
        clock:impl FnMut()->u64,
    )->Result<Option<ImportedHistory>,HostError>{
        self.finish_terminal_guarded(db,run,decoder,store_text,terminal,clock,async ||Ok(())).await
    }
    #[cfg(feature="canonical-provider-host")]
    pub async fn finish_terminal_guarded<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        store_text:bool,terminal:&mut crate::provider_auth_launcher::Terminal,
        mut clock:impl FnMut()->u64,mut gate:impl std::ops::AsyncFnMut()->Result<(),HostError>,
    )->Result<Option<ImportedHistory>,HostError>{
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let uid=linux::local_uid()?;
        if self.history.as_ref().is_some_and(|h|!h.same_instance(db)){return Err(Error::Scope.into());}
        let seq=db.model_run_sequence(uid,&self.expected.session,&self.expected.run).await
            .map_err(Error::from)?.ok_or(Error::Binding)?;
        let plan=self.review_terminal(db,run,decoder,seq,store_text,&mut clock).await?;
        let live=resolve(db,uid,&self.expected,run,decoder,&mut clock,true).await?;
        let receipt=live.receipt().ok_or(Error::Binding)?;
        let (outcome,at)=receipt.terminal().ok_or(Error::Binding)?;
        if live.route()!=&plan.route||receipt.turn()!=&plan.turn||at!=plan.observed_ms
            ||terminal_state(outcome)?!=plan.state{return Err(Error::Binding.into());}
        let mut description=format!(
            "Publish Codex terminal {:?} / account {} epoch {} / run {} / model sequence {} / local conversation {}. Store completed response: {}.",
            plan.state,self.expected.account.id.escape_default(),self.expected.account.epoch,
            self.expected.run.as_str().escape_default(),seq,
            plan.route.binding().selection().scope.conversation.as_str().escape_default(),store_text);
        if store_text{
            use std::fmt::Write as _;
            if Some(completed_digest(&live)?)!=plan.text_digest{return Err(Error::Binding.into());}
            let _=write!(description,"\nCompleted messages: {}; omitted: {}. Exact escaped text follows.",
                live.public_text().len(),live.omitted_public_text());
            for message in live.public_text(){
                let _=write!(description,"\nMessage {} ({} bytes):\n{}",
                    message.id().as_str().escape_default(),message.body().len(),message.body().escape_default());
            }
        }
        let remaining=plan.expires_ms().checked_sub(clock()).ok_or(Error::Binding)?;
        if remaining==0{return Err(Error::Binding.into());}
        let review=terminal.challenge(&description,Duration::from_millis(remaining.min(30_000)));
        tokio::pin!(review);
        let mut ticks=tokio::time::interval(Duration::from_millis(20));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let approved=loop{
            if clock()>=plan.expires_ms(){break false;}
            tokio::select!{
                biased;
                result=&mut review=>break result.unwrap_or(false),
                _=ticks.tick()=>{if let Err(e)=gate().await{self.seal();return Err(e);}}
            }
        };
        if let Err(e)=gate().await{self.seal();return Err(e);}
        if !approved{return Ok(None);}
        let reviewed=clock();
        if reviewed>=plan.expires_ms()||db.model_run_sequence(uid,&self.expected.session,&self.expected.run).await
            .map_err(Error::from)?!=Some(seq){return Err(Error::Binding.into());}
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let confirmation=PromptConfirmation{digest:plan.digest(),confirmed:true,reviewed_ms:reviewed};
        self.publish_terminal(db,plan,confirmation,run,decoder,clock).await.map(Some)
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
        // Preserve the exact composer listener only across a successful
        // canonical publication; an uncertain commit drops it and seals.
        let history=self.history.take();
        self.seal();
        let result = persist_terminal(db, uid, plan, confirmation, run, decoder, clock).await?;
        self.history=history;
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
        // On success the same local composer remains available.
        let history=self.history.take();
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
        self.history=history;
        self.reconcile = false;
        Ok(())
    }
    /// Explicit successor on the exact retained child. Preserve the same
    /// account, negotiation, local conversation and native thread. Create
    /// F01 metadata before a physical lease transition. Seal both surfaces
    /// on any partial effect; no fallback to another account or new thread.
    #[cfg(feature="canonical-provider-host")]
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_successor_terminal<A:Authority,S:AnchorStore,B:pg::credential_vault::OsStore>(
        &mut self,db:&Instance,broker:&mut pg::credential_broker::host::Service<B>,
        run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,next_run:RunId,
        correlation:&ai_domain::CorrelationId,access:pg::lifecycle::AccessReview,
        resume:pg::lifecycle::sessions::ResumeReview,frame_limit:usize,
        terminal:&mut crate::provider_auth_launcher::Terminal,mut clock:impl FnMut()->u64,
        review:impl FnOnce(&pg::lifecycle::process::reuse::Retention,&pg::lifecycle::Lease)
            ->Result<pg::lifecycle::process::reuse::Review,pg::lifecycle::process::Error>,
    )->Result<(),HostError>{
        let post_compaction=matches!(&self.controller,Controller::Maintenance(e) if !e.has_plan());
        if self.closed||self.reconcile||!self.published_terminal
            ||(self.mode()!=Mode::Active&&!post_compaction)
            ||self.controller.pending()||self.worker!=Some(run.worker())
            ||self.history.as_ref().is_some_and(|h|!h.same_instance(db))
            ||next_run==self.expected.run||run.lease().run!=self.expected.run{
            return Err(Error::Binding.into());
        }
        let uid=linux::local_uid()?;
        let initial=run.review_retained_route(clock(),decoder).map_err(Error::from)?;
        let s=initial.retention.segment.thread.binding().selection();
        if initial.retention.previous.run!=self.expected.run
            ||initial.retention.segment.generation!=self.expected.runtime_generation
            ||initial.mapping.profile!=self.expected.profile_root
            ||s.account.account.as_str()!=self.expected.account.id||s.account.provider.as_str()!="codex"
            ||initial.account.key!=s.account||initial.negotiated.revision!=self.expected.negotiation
            ||crate::canonical_provider::negotiation_digest(&initial.negotiated)!=self.expected.capability_hash
            ||resume.segment!=initial.retention.segment||resume.native!=initial.mapping
            ||!resume.confirmed||!resume.official_ownership_verified||!resume.no_unresolved_effects
            ||access.binding!=*initial.retention.segment.thread.binding()
            ||access.surface!=pg::lifecycle::Surface::CodexAppServer
            ||access.profile_root!=initial.mapping.profile||access.native_identity!=initial.mapping.identity
            ||access.release!=initial.release||access.policy_revision!=initial.retention.segment.policy_revision{
            return Err(Error::Binding.into());
        }
        let scope=db.browser_session_scope(uid,&self.expected.session).await.map_err(Error::from)?.ok_or(Error::Scope)?;
        if s.scope.owner!=scope.owner||s.scope.workspace!=scope.workspace
            ||s.scope.project.as_ref()!=Some(&scope.project)||s.scope.conversation!=scope.conversation{
            return Err(Error::Scope.into());
        }
        let deadline=resume.expires_ms.min(access.expires_at_ms)
            .min(initial.account.valid_until_ms).min(initial.negotiated.valid_until_ms);
        let at=clock();
        let remaining=deadline.checked_sub(at).ok_or(Error::Binding)?;
        if remaining==0{return Err(Error::Binding.into());}
        crate::canonical_auth::check_native_broker(broker,&s.account,at).await.map_err(|_|Error::Binding)?;
        let description=format!("Resume retained Codex conversation {} on same account {} epoch {}, previous run {}, next run {}. No automatic prompt or context transfer.",
            scope.conversation.as_str().escape_default(),self.expected.account.id.escape_default(),
            self.expected.account.epoch,self.expected.run.as_str().escape_default(),next_run.as_str().escape_default());
        if !terminal.challenge(&description,Duration::from_millis(remaining.min(15_000))).await.unwrap_or(false){
            return Err(Error::Binding.into());
        }
        let now=clock();
        if now<at||now>=deadline||run.review_retained_route(now,decoder).map_err(Error::from)?!=initial{
            return Err(Error::Binding.into());
        }
        crate::canonical_auth::check_native_broker(broker,&s.account,now).await.map_err(|_|Error::Binding)?;
        let seed=next_revision(self.controller.high_water())?;
        let history=self.history.take();
        self.seal();
        if post_compaction||db.provider_compaction_receipt(uid,&self.expected.session,&self.expected.run).await.map_err(Error::from)?.is_some(){
            db.create_post_compaction_codex_model_run(uid,&scope,&self.expected.run,initial.native.as_str(),
                initial.mapping.checkpoint,initial.retention.segment.generation,&next_run,correlation,
                &self.expected.account,self.expected.capability_revision,self.expected.capability_hash,
                deadline,||Ok(clock())).await.map_err(Error::from)?;
        }else{
            db.create_successor_codex_model_run(uid,&scope,&self.expected.run,initial.native.as_str(),
                &next_run,correlation,&self.expected.account,self.expected.capability_revision,
                self.expected.capability_hash,deadline,||Ok(clock())).await.map_err(Error::from)?;
        }
        let at=clock();
        if at>=deadline||run.review_retained_route(at,decoder).map_err(Error::from)?!=initial{
            return Err(Error::ReconciliationRequired.into());
        }
        crate::canonical_auth::check_native_broker(broker,&s.account,at).await
            .map_err(|_|Error::ReconciliationRequired)?;
        let at=clock();
        if at>=deadline||run.review_retained_route(at,decoder).map_err(Error::from)?!=initial{
            return Err(Error::ReconciliationRequired.into());
        }
        run.resume(at,next_run.clone(),access,resume,initial.account.clone(),initial.negotiated.clone(),
            frame_limit,decoder,review).map_err(Error::from)?;
        let mut expected=self.expected.clone();expected.run=next_run;
        let mut next=controls::Endpoint::new_seeded(expected.clone(),clock(),seed)?;
        next.sample(db,run,decoder,&mut clock).await?;
        let at=clock();
        if at>=deadline{return Err(Error::ReconciliationRequired.into());}
        crate::canonical_auth::check_native_broker(broker,&s.account,at).await
            .map_err(|_|Error::ReconciliationRequired)?;
        if clock()>=deadline{return Err(Error::ReconciliationRequired.into());}
        self.pin_worker(run.worker())?;
        self.controller=Controller::Active(next);self.expected=expected;
        self.history=history;self.published_terminal=false;self.reconcile=false;
        Ok(())
    }

    /// Bounded local composer service after a terminal has been parked
    /// or maintenance has completed. No native poll, no provider proposal
    /// and no automatic continuation. The product owner checks F18 around
    /// this call; a changed native route seals the endpoint.
    pub async fn serve_retained_idle<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        mut clock:impl FnMut()->u64,
    )->Result<bool,HostError>{
        let consumed=matches!(&self.controller,Controller::Maintenance(e) if !e.has_plan());
        if self.closed||self.reconcile||!self.published_terminal
            ||(self.mode()!=Mode::Active&&!consumed)||self.controller.pending()
            ||self.worker!=Some(run.worker())||run.lease().run!=self.expected.run
            ||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        let result=async{
            let uid=linux::local_uid()?;
            let now=clock();
            let route=run.review_retained_route(now,decoder).map_err(Error::from)?;
            retained_owner_binding(db,uid,&self.expected,&route,now).await?;
            let receipt=db.provider_compaction_receipt(uid,&self.expected.session,&self.expected.run)
                .await.map_err(Error::from)?;
            if (consumed&&receipt.is_none())||receipt.as_ref().is_some_and(|r|
                r.observed_ms>now||r.checkpoint_after!=route.mapping.checkpoint
                ||r.runtime_generation!=route.retention.segment.generation){
                return Err(Error::Binding.into());
            }
            let at=clock();
            if at<now||run.review_retained_route(at,decoder).map_err(Error::from)?!=route{
                return Err(Error::Binding.into());
            }
            let handled=self.serve_history_once(db,&mut clock).await?;
            let after=clock();
            if after<at||run.review_retained_route(after,decoder).map_err(Error::from)?!=route{
                return Err(Error::Binding.into());
            }
            retained_owner_binding(db,uid,&self.expected,&route,after).await?;
            Ok::<bool,HostError>(handled)
        }.await;
        if result.is_err(){self.seal();}
        result
    }

    /// One bounded retained-plan observation, never a provider turn poll.
    #[cfg(feature="canonical-provider-host")]
    async fn observe_maintenance<A:Authority,S:AnchorStore>(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        clock:&mut impl FnMut()->u64,
    )->Result<(),HostError>{
        if self.closed||self.reconcile||!self.published_terminal||self.mode()!=Mode::Maintenance
            ||self.worker!=Some(run.worker())||self.history.as_ref().is_some_and(|h|!h.same_instance(db)){
            return Err(Error::Binding.into());
        }
        let result=async{
            self.maintenance().ok_or(Error::Binding)?.revalidate(db,run,decoder,&mut *clock).await?;
            self.serve_history_once(db,&mut *clock).await?;
            self.maintenance().ok_or(Error::Binding)?.revalidate(db,run,decoder,&mut *clock).await?;
            self.serve_one(20,&mut *clock).await?;
            Ok::<(),HostError>(())
        }.await;
        if self.maintenance().is_some_and(|e|e.expired_deferred(clock())){
            if let Err(e)=self.discard_deferred_maintenance(db,run,decoder,&mut *clock).await{
                self.seal();return Err(e);
            }
            return Ok(());
        }
        if result.is_err(){self.seal();}
        result
    }
    /// Review and consume a retained maintenance intent through the real
    /// local terminal. Keep broker checks and withdrawal live during review.
    /// No client-provided approval and no implicit compaction on a tick.
    #[cfg(feature="canonical-provider-host")]
    #[allow(clippy::too_many_arguments)]
    pub async fn drive_maintenance_terminal_guarded<
        A:Authority+pg::lifecycle::process::compact::Host,S:AnchorStore,
    >(
        &mut self,db:&Instance,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,
        compact_gate:&mut pg::compaction::Gate,access:pg::lifecycle::AccessReview,
        resume:pg::lifecycle::sessions::ResumeReview,expected_sequence:u64,timeout_ms:u64,
        terminal:&mut crate::provider_auth_launcher::Terminal,mut clock:impl FnMut()->u64,
        mut gate:impl std::ops::AsyncFnMut()->Result<(),HostError>,
        review:impl FnOnce(&pg::lifecycle::process::reuse::Retention,&pg::lifecycle::Lease)
            ->Result<(pg::lifecycle::process::reuse::Review,pg::compaction::Live,pg::compaction::Review),pg::lifecycle::process::Error>,
    )->Result<Option<CompactResult>,HostError>{
        if let Err(e)=gate().await{self.seal();return Err(e);}
        if self.maintenance().is_some_and(|e|e.expired_deferred(clock())){
            if let Err(e)=self.discard_deferred_maintenance(db,run,decoder,&mut clock).await{
                self.seal();return Err(e);
            }
            return Ok(None);
        }
        self.observe_maintenance(db,run,decoder,&mut clock).await?;
        let Some(intent)=self.maintenance().and_then(|e|e.pending().cloned()) else{return Ok(None);};
        let now=clock();
        if self.maintenance().is_some_and(|e|e.expired_deferred(now)){
            if let Err(e)=self.discard_deferred_maintenance(db,run,decoder,&mut clock).await{
                self.seal();return Err(e);
            }
            return Ok(None);
        }
        let (description,digest)=self.maintenance().ok_or(Error::Binding)?.local_review(&intent,now)?;
        let remaining=intent.expires_ms().checked_sub(now).ok_or(Error::Binding)?;
        if remaining==0{return Err(Error::Binding.into());}
        let challenge=terminal.challenge(&description,Duration::from_millis(remaining.min(15_000)));
        tokio::pin!(challenge);
        let mut timer=tokio::time::interval(Duration::from_millis(20));
        timer.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let approved=loop{
            if clock()>=intent.expires_ms()||self.maintenance().and_then(|e|e.pending())!=Some(&intent){break false;}
            tokio::select!{
                biased;
                result=&mut challenge=>break result.unwrap_or(false),
                _=timer.tick()=>{
                    if let Err(e)=gate().await{self.seal();return Err(e);}
                    self.observe_maintenance(db,run,decoder,&mut clock).await?;
                }
            }
        };
        if !approved||clock()>=intent.expires_ms()||self.maintenance().and_then(|e|e.pending())!=Some(&intent){
            if let Some(e)=self.maintenance(){e.reject(&intent)?;}
            if self.maintenance().is_some_and(|e|e.expired_deferred(clock())){
                if let Err(e)=gate().await{self.seal();return Err(e);}
                if let Err(e)=self.discard_deferred_maintenance(db,run,decoder,&mut clock).await{
                    self.seal();return Err(e);
                }
            }
            return Ok(None);
        }
        if let Err(e)=gate().await{self.seal();return Err(e);}
        self.observe_maintenance(db,run,decoder,&mut clock).await?;
        if let Err(e)=gate().await{self.seal();return Err(e);}
        if self.maintenance().and_then(|e|e.pending())!=Some(&intent){return Ok(None);}
        let (_,fresh)=self.maintenance().ok_or(Error::Binding)?.local_review(&intent,clock())?;
        if fresh!=digest{self.seal();return Err(Error::Binding.into());}
        // Only now may an independently reviewed deferred proposal create
        // its canonical run. From this point any error is reconciliation,
        // never another attempt at admission or provider dispatch.
        let admitted=self.maintenance().ok_or(Error::Binding)?
            .admit_deferred(db,&intent,run,decoder,&mut clock).await;
        let sequence=match admitted{
            Ok(Some(sequence))=>sequence,
            Ok(None)=>expected_sequence,
            Err(e)=>{self.seal();return Err(e.into());}
        };
        if let Err(e)=gate().await{self.seal();return Err(e);}
        let mut approval=MaintenanceApproval(Some(intent.clone()));
        let result=self.complete_maintenance(db,&intent,&mut approval,run,compact_gate,access,resume,
            decoder,sequence,timeout_ms,clock,review).await;
        if result.is_err(){self.seal();}
        result.map(Some)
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
        let expected=&self.expected;
        let discoverable=discoverable(self.worker.is_some(),self.published_terminal,
            matches!(&*controller,Controller::Maintenance(e) if e.has_plan()));
        match tokio::time::timeout(
            Duration::from_millis(20),
            linux::provider_runtime_session(peer, |uid, mut r| {
                if r.operation!=wire::Operation::Discover as i32{
                    return controller.dispatch(uid,r,clock());
                }
                // Validate the unmodified request before translating to
                // the same controller's exact read-only status. Never
                // discover another session or expose a stale owner.
                if !discoverable||r.session!=expected.session.as_str()
                    ||wire::validate_request(&r).ok()!=Some(wire::Operation::Discover){
                    return wire::Reply{version:wire::VERSION,sequence:r.sequence,code:wire::Code::Unavailable as i32,..Default::default()};
                }
                r.operation=wire::Operation::Status as i32;
                r.run=expected.run.as_str().into();
                let mut reply=controller.dispatch(uid,r,clock());
                if reply.code==wire::Code::Ok as i32{
                    // Discovery is an address only. The client must
                    // re-read exact status; no cached control permission.
                    reply.allowed.clear();reply.pending=0;
                    reply.pending_message_id.clear();reply.pending_message_sequence=0;
                }
                reply
            }),
        )
        .await
        {
            Ok(Ok(())) => Ok(true),
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Ok(false),
        }
    }
}

#[cfg(feature="canonical-provider-host")]
struct MaintenanceApproval(Option<maintenance::Intent>);
#[cfg(feature="canonical-provider-host")]
impl maintenance::Confirmation for MaintenanceApproval{
    fn confirm(&mut self,intent:&maintenance::Intent,preview:&CompactPreview,now:u64)->bool{
        self.0.take().as_ref()==Some(intent)&&now<intent.expires_ms()
            &&now<preview.expires_ms&&preview.session==intent.session().as_str()
            &&preview.maintenance_run==intent.maintenance_run().as_str()
    }
}
/// Attachment driver result. A ticket is only a native request receipt,
/// not a completed response. All observed evidence remains bounded.
#[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
pub struct AttachmentTick{
    pub handled:bool,
    pub evidence:Vec<EvidenceId>,
    pub ticket:Option<Ticket>,
}
#[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
struct AttachmentApproval{
    intent:Option<attachments::BatchIntent>,
    digest:[u8;32],
}
#[cfg(all(feature="codex-attachment-service",feature="canonical-provider-host"))]
impl attachments::Confirmation for AttachmentApproval{
    fn confirm(&mut self,intent:&attachments::BatchIntent,plan:&attachments::SavedAttachments<'_>,now:u64)->bool{
        self.intent.take().as_ref()==Some(intent)&&now<intent.expires_ms()
            &&now<plan.expires_ms()&&plan.digest()==self.digest
    }
}
/// Keep the latest full preview while retaining all newly accepted evidence
/// from the bounded review interval. Overflow fails closed, not silently.
#[cfg(feature="canonical-provider-host")]
fn merge_observed(old:ActiveTick,new:ActiveTick)->Result<ActiveTick,HostError>{
    match (old,new){
        (ActiveTick::Observed{poll:old,handled:a},ActiveTick::Observed{poll:new,handled:b})=>{
            let poll=match (old,new){
                (Some(mut old),Some(mut new))=>{
                    if old.evidence.len().saturating_add(new.evidence.len())>1024{
                        return Err(Error::ReconciliationRequired.into());
                    }
                    old.evidence.append(&mut new.evidence);
                    new.evidence=old.evidence;
                    Some(new)
                }
                (Some(p),None)|(None,Some(p))=>Some(p),
                (None,None)=>None,
            };
            Ok(ActiveTick::Observed{poll,handled:a||b})
        }
        _=>Err(Error::Binding.into()),
    }
}
/// Private one-use authorization. The preflight plan's nonce and time
/// differ from the final plan; compare all semantic bindings and full
/// content, not a digest produced from a different review.
#[cfg(feature="canonical-provider-host")]
struct TerminalApproval{
    intent:Option<controls::Intent>,
    text:Option<SavedPrompt>,
    deadline:u64,
    confirmed:bool,
}
#[cfg(feature="canonical-provider-host")]
impl controls::Confirmation for TerminalApproval{
    fn confirm(&mut self,intent:&controls::Intent,now:u64)->bool{
        self.confirmed=self.intent.take().is_some_and(|p|&p==intent)
            &&now<self.deadline;
        self.confirmed
    }
    fn confirm_text(&mut self,intent:&controls::Intent,plan:&SavedPrompt,now:u64)->bool{
        let approved=std::mem::take(&mut self.confirmed);
        approved&&now<self.deadline&&intent.message()==Some((plan.message_id(),plan.sequence()))
            &&self.text.take().is_some_and(|p|p.expected==plan.expected&&p.route==plan.route
                &&p.id==plan.id&&p.sequence==plan.sequence&&p.body==plan.body&&now<p.expires_ms())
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
    fn discovery_only_exposes_live_or_offered_owner(){
        assert!(!discoverable(false,false,false));
        assert!(!discoverable(false,true,true));
        assert!(discoverable(true,false,false));
        assert!(!discoverable(true,true,false));
        assert!(discoverable(true,true,true));
    }
    #[test]
    fn transition_revisions_are_monotonic_and_never_wrap() {
        assert_eq!(next_revision(42).ok(), Some(43));
        assert!(next_revision(u64::MAX - 1).is_err());
        assert!(next_revision(u64::MAX).is_err());
    }
}
