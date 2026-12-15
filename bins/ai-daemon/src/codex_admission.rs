//! Product composition of the first native Codex process. Account selection
//! precedes F01 run creation; admission requires the exact linked model run.
//! No fabricated review, arbitrary process command, account fallback or
//! automatic retry. Every physical owner is returned or retained on failure.
use crate::{canonical_provider, codex_provider};
use ai_domain::{CorrelationId, EvidenceId, SessionId};
use ai_persistence::{BillingKind,Instance,ProviderAccountKey,ProviderKind,StoreError};
use ai_provider_gateway as pg;
use pg::{
    AccountSnapshot,Negotiated,ThreadOrigin,Billing,Mode,
    codex::{self,profile_journal::{AnchorStore,Journal,SelectionReview},wire_v2},
    credential_broker::host,
    credential_vault::OsStore,
    lifecycle::{AccessReview,Observation,Pool,Surface,WorkerId,
        sessions::{Book,Segment,ResumeReview},
        process::{self,Prepared,LaunchReview,admission::{self,Reservation,StartingProcess,ReadyProcess},
            bootstrap,cgroup,managed::{self,ActiveRun,OpeningIdentity,UnboundThread,Rejected},retirement::RetiringProcess},
        dispatch::NativeLink},
};
use std::path::Path;

#[derive(Debug)]
pub enum Error {
    Store(StoreError),
    Broker(host::Error),
    Admission(admission::Failure),
    Process(process::Error),
    Gateway(codex_provider::Error),
    Managed(managed::Error),
    Host(codex_provider::runtime_host::HostError),
    Review,
}
impl From<StoreError> for Error{fn from(e:StoreError)->Self{Self::Store(e)}}
impl From<host::Error> for Error{fn from(e:host::Error)->Self{Self::Broker(e)}}
impl From<admission::Failure> for Error{fn from(e:admission::Failure)->Self{Self::Admission(e)}}
impl From<process::Error> for Error{fn from(e:process::Error)->Self{Self::Process(e)}}
impl From<codex_provider::Error> for Error{fn from(e:codex_provider::Error)->Self{Self::Gateway(e)}}
impl From<managed::Error> for Error{fn from(e:managed::Error)->Self{Self::Managed(e)}}
impl From<codex_provider::runtime_host::HostError> for Error{fn from(e:codex_provider::runtime_host::HostError)->Self{Self::Host(e)}}

/// Fresh, independently authenticated reviews supplied by the owning host.
/// The scope and account are also derived from canonical storage.
pub struct FirstRun {
    pub session:SessionId,
    pub account:ProviderAccountKey,
    pub segment:Segment,
    pub selection:SelectionReview,
    pub access:AccessReview,
    pub negotiation:Negotiated,
    pub capability_revision:u64,
}
impl FirstRun{
    fn expected(&self)->codex_provider::ExpectedBinding{
        codex_provider::ExpectedBinding{
            session:self.session.clone(),run:self.selection.run.clone(),account:self.account.clone(),
            capability_revision:self.capability_revision,
            capability_hash:canonical_provider::negotiation_digest(&self.negotiation),
            negotiation:self.negotiation.revision.clone(),runtime_generation:self.segment.generation,
            profile_root:self.selection.profile,
        }
    }
    fn matches(&self)->bool{
        self.segment.generation==1&&matches!(self.segment.thread.origin(),ThreadOrigin::New)&&self.matches_binding()
    }
    fn matches_binding(&self)->bool{
        let s=self.segment.thread.binding().selection();
        self.account.epoch==1&&self.capability_revision>0&&self.segment.generation>0
            &&s.mode==Mode::NativeAgent&&self.segment.thread.binding().billing()==Billing::Subscription
            &&s.account.provider.as_str()=="codex"&&s.account.account.as_str()==self.account.id
            &&s.account==self.selection.snapshot.key&&s.scope==self.selection.scope
            &&self.negotiation.account==s.account
            &&self.access.surface==Surface::CodexAppServer
            &&&self.access.binding==self.segment.thread.binding()
            &&self.access.profile_root==self.selection.profile&&self.access.native_identity==self.selection.identity
            &&self.access.release==self.selection.release&&self.access.policy_revision==self.selection.policy
            &&self.selection.confirmed&&self.selection.registry_verified&&self.selection.official_route_verified
            &&self.selection.zero_additional_api_cost
    }
}
/// Repeat canonical and broker checks around asynchronous preparation.
async fn preflight<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,r:&FirstRun,book:&Book,
    existing:bool,clock:&mut impl FnMut()->u64,
)->Result<ai_persistence::BrowserSessionScope,Error>{
    if !r.matches()||!run_slot(db,uid,r,existing).await?{
        return Err(Error::Review);
    }
    let scope=db.browser_session_scope(uid,&r.session).await?.ok_or(Error::Review)?;
    if scope.owner!=r.selection.scope.owner||scope.workspace!=r.selection.scope.workspace
        ||Some(&scope.project)!=r.selection.scope.project.as_ref()||scope.conversation!=r.selection.scope.conversation
        ||book.view(&r.selection.scope).is_none_or(|b|b.current!=r.segment||!b.visible||b.awaiting_context||b.awaiting_checkpoint){
        return Err(Error::Review);
    }
    if existing{
        let link=db.run_session(uid,&r.selection.run).await?.ok_or(Error::Review)?;
        if link.session!=r.session||link.conversation!=scope.conversation
            ||link.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project){
            return Err(Error::Review);
        }
    }
    let at=clock();
    let account=db.provider_account(uid,&r.account).await?.ok_or(Error::Review)?;
    let capability=db.current_provider_capability(uid,&r.account,at).await?.ok_or(Error::Review)?;
    let inventory=broker.account_inventory(at,&r.selection.snapshot.key,0).await?;
    if !db.is_latest_provider_epoch(uid,&r.account).await?
        ||db.provider_account(uid,&r.account).await?.as_ref()!=Some(&account)
        ||!run_slot(db,uid,r,existing).await?{
        return Err(Error::Review);
    }
    let now=clock();
    if now<at||now>=r.selection.expires_ms||now>=r.access.expires_at_ms
        ||account.provider!=ProviderKind::Codex||account.billing!=BillingKind::Subscription
        ||account.revoked_ms.is_some()||account.bound_ms>now
        ||capability.revision!=r.capability_revision
        ||capability.hash!=canonical_provider::negotiation_digest(&r.negotiation)
        ||capability.observed_ms>now||capability.expires_ms.is_none_or(|t|t<=now)
        ||inventory.account!=r.selection.snapshot.key||inventory.revoked||!inventory.available||broker.dispatch_held()
        ||db.current_provider_capability(uid,&r.account,now).await?.as_ref()!=Some(&capability){
        return Err(Error::Review);
    }
    r.segment.thread.binding().revalidate(&r.selection.snapshot,&r.negotiation,now).map_err(|_|Error::Review)?;
    Ok(scope)
}
async fn run_slot(db:&Instance,uid:u32,r:&FirstRun,existing:bool)->Result<bool,Error>{
    Ok(if existing{db.first_unbound_model_run(uid,&r.session,&r.selection.run).await?}
    else{db.unused_provider_session(uid,&r.session).await?&&db.run_session(uid,&r.selection.run).await?.is_none()})
}
fn physical_slot(pool:&Pool,r:&FirstRun)->bool{
    !pool.views().iter().any(|w|w.surface==Surface::CodexAppServer)
        &&!pool.retired().any(|w|w.account==r.selection.snapshot.key&&w.reconciliation.is_none())
}
/// Create the local run and reserve its exact native worker. If the second
/// step fails, the canonical run remains recorded for explicit recovery;
/// a subsequent call cannot create a replacement or replay this one.
#[allow(clippy::too_many_arguments)]
pub async fn create_and_reserve<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,pool:&mut Pool,book:&mut Book,
    journal:&mut Journal,store:&mut impl AnchorStore,authority:&mut impl admission::Authority,
    request:FirstRun,correlation:&CorrelationId,mut clock:impl FnMut()->u64,
)->Result<Reserved,Error>{
    let scope=preflight(db,uid,broker,&request,book,false,&mut clock).await?;
    if !physical_slot(pool,&request){return Err(Error::Review);}
    let now=clock();
    journal.review_idle_selection(store,now,&request.selection).map_err(admission::Failure::from)?;
    authority.revalidate(&request.selection,&request.segment,&request.access,now)?;
    let deadline=request.selection.expires_ms.min(request.access.expires_at_ms)
        .min(request.selection.snapshot.valid_until_ms).min(request.negotiation.valid_until_ms);
    db.create_first_codex_model_run(uid,&scope,&request.selection.run,correlation,&request.account,
        request.capability_revision,canonical_provider::negotiation_digest(&request.negotiation),deadline,
        ||Ok(clock())).await?;
    reserve(db,uid,broker,pool,book,journal,store,authority,request,clock).await
}
/// One-use durable reservation. Dropping it leaves the existing journal hold
/// for recovery, not another admission. Preparing paths has no native effect.
pub struct Reserved{
    resume_link:Option<NativeLink>,
    reservation:Reservation,
    expected:codex_provider::ExpectedBinding,
    account:AccountSnapshot,
    negotiation:Negotiated,
}
pub async fn reserve<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,pool:&mut Pool,book:&mut Book,
    journal:&mut Journal,store:&mut impl AnchorStore,authority:&mut impl admission::Authority,
    request:FirstRun,mut clock:impl FnMut()->u64,
)->Result<Reserved,Error>{
    preflight(db,uid,broker,&request,book,true,&mut clock).await?;
    // ActiveRun currently admits only one physical Codex owner per Pool.
    if !physical_slot(pool,&request){return Err(Error::Review);}
    let expected=request.expected();
    let account=request.selection.snapshot.clone();
    let negotiation=request.negotiation.clone();
    let reservation=admission::reserve_new(pool,book,journal,store,authority,clock(),
        request.segment,request.selection,request.access,request.negotiation,None)?;
    Ok(Reserved{resume_link:None,reservation,expected,account,negotiation})
}
impl Reserved{
    pub fn expected(&self)->&codex_provider::ExpectedBinding{&self.expected}
    pub fn worker(&self)->WorkerId{self.reservation.start().worker}
    pub fn prepare(&self,exe:&Path,binary:[u8;32],profile:&Path,cwd:&Path)->Result<Prepared,Error>{
        Ok(Prepared::new(self.reservation.start().clone(),exe,binary,profile,cwd,None)?)
    }
    /// Actual physical start through the reviewed pre-exec cgroup gate.
    /// On launch failure the durable reservation must be reconciled.
    pub fn launch(
        self,pool:&mut Pool,prepared:Prepared,review:LaunchReview,journal:&Journal,
        store:&mut impl AnchorStore,authority:&mut impl admission::Authority,group:cgroup::Group,
        clock:impl FnOnce()->u64,
    )->Result<Starting,Error>{
        let process=self.reservation.launch_with_cgroup(pool,prepared,review,journal,store,authority,group,clock)?;
        Ok(Starting{resume_link:self.resume_link,process:Some(process),expected:self.expected,account:self.account,
            negotiation:self.negotiation,attempted:false,ready:None})
    }
}
/// Retain the physical owner before performing async bootstrap. A cancelled
/// or failed bootstrap cannot be repeated, even on the same connection.
pub struct Starting{
    resume_link:Option<NativeLink>,
    process:Option<StartingProcess>,
    expected:codex_provider::ExpectedBinding,
    account:AccountSnapshot,
    negotiation:Negotiated,
    attempted:bool,
    ready:Option<ReadyProcess>,
}
impl Starting{
    pub fn expected(&self)->&codex_provider::ExpectedBinding{&self.expected}
    pub fn worker(&self)->Option<WorkerId>{
        self.process.as_ref().map(StartingProcess::worker).or_else(||self.ready.as_ref().map(ReadyProcess::worker))
    }
    pub async fn bootstrap(
        &mut self,pool:&mut Pool,journal:&Journal,store:&mut impl AnchorStore,
        authority:&mut impl admission::Authority,review:bootstrap::Review,connection:codex::ConnectionId,
        decoder:&mut wire_v2::startup::Decoder,host:&mut impl wire_v2::startup::Host,
        observation:Observation,timeout_ms:u64,clock:impl FnMut()->u64,
    )->Result<(),Error>{
        if self.attempted||self.ready.is_some(){return Err(Error::Review);}
        self.attempted=true;
        let process=self.process.as_mut().ok_or(Error::Review)?;
        let (lease,session)=process.bootstrap(pool,journal,store,authority,review,connection,self.resume_link.as_ref().map(|l|l.protocol.clone()),decoder,host,observation,timeout_ms,clock).await?;
        let process=self.process.take().ok_or(Error::Review)?;
        match process.ready_owned(pool,lease,session){
            Ok(ready)=>{self.ready=Some(ready);Ok(())}
            Err((process,e))=>{self.process=Some(process);Err(e.into())}
        }
    }
    /// The caller retains cleanup on all rejected handoffs.
    pub fn take_ready(&mut self)->Option<Ready>{
        let ready=self.ready.take()?;
        Some(Ready{resume_link:self.resume_link.take(),process:ready,expected:self.expected.clone(),account:self.account.clone(),negotiation:self.negotiation.clone()})
    }
    pub fn into_retirement(self)->Option<RetiringProcess>{
        self.process.map(StartingProcess::into_retirement)
            .or_else(||self.ready.map(ReadyProcess::into_retirement))
    }
}
pub struct Ready{
    resume_link:Option<NativeLink>,
    process:ReadyProcess,
    expected:codex_provider::ExpectedBinding,
    account:AccountSnapshot,
    negotiation:Negotiated,
}
impl Ready{
    pub fn expected(&self)->&codex_provider::ExpectedBinding{&self.expected}
    pub fn into_retirement(self)->RetiringProcess{self.process.into_retirement()}
    /// Attach the actual bootstrapped process to the owning Book, journal
    /// and pinned authority. No native thread or IPC endpoint is invented.
    pub fn attach<'a,A:wire_v2::journal_host::Authority,S:AnchorStore>(
        self,pool:&'a mut Pool,book:&'a mut Book,journal:&'a mut Journal,store:&'a mut S,
        authority:&'a mut A,now:u64,frame_limit:usize,
    )->Result<(ActiveRun<'a,A,S>,codex_provider::ExpectedBinding),Rejected>{
        let run=ActiveRun::attach(self.process,pool,book,journal,store,authority,self.account,self.negotiation,self.resume_link.as_ref(),now,frame_limit)?;
        Ok((run,self.expected))
    }
}
/// Only after the independently verified native thread mapping has been
/// installed can the canonical session become bound and runtime be published.
pub async fn publish_first_thread<A:wire_v2::journal_host::Authority,S:AnchorStore>(
    db:&Instance,uid:u32,expected:&codex_provider::ExpectedBinding,run:&mut ActiveRun<'_,A,S>,
    decoder:&wire_v2::Decoder,clock:impl FnMut()->u64,
)->Result<(),Error>{
    if !db.first_unbound_model_run(uid,&expected.session,&expected.run).await?{
        return Err(Error::Review);
    }
    codex_provider::bind_first_session_until(db,uid,expected,run,decoder,u64::MAX,clock).await?;
    Ok(())
}

/// One lifecycle for opening the first native thread. Keep this state
/// next to the retained ActiveRun. Cancellation after the first native
/// write leaves Uncertain; neither the open nor the publication is retried.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ThreadStage{Fresh,Uncertain,Published}
pub struct FirstThread{
    expected:codex_provider::ExpectedBinding,
    worker:WorkerId,
    stage:ThreadStage,
}
impl FirstThread{
    pub fn new<A:wire_v2::journal_host::Authority,S:AnchorStore>(
        expected:codex_provider::ExpectedBinding,run:&ActiveRun<'_,A,S>,
    )->Result<Self,Error>{
        if expected.run!=run.lease().run||expected.runtime_generation!=run.segment().generation
            ||run.phase()!=Some(codex::Phase::Ready){return Err(Error::Review);}
        Ok(Self{expected,worker:run.worker(),stage:ThreadStage::Fresh})
    }
    pub fn expected(&self)->&codex_provider::ExpectedBinding{&self.expected}
    pub fn stage(&self)->ThreadStage{self.stage}
    fn check_owner<A:wire_v2::journal_host::Authority,S:AnchorStore>(
        &self,run:&ActiveRun<'_,A,S>,
    )->Result<(),Error>{
        if self.stage!=ThreadStage::Fresh||self.worker!=run.worker()
            ||self.expected.run!=run.lease().run{return Err(Error::Review);}
        Ok(())
    }
    /// Independent host must establish the mapping from the actual
    /// acknowledged native ID, profile and checkpoint; no fabricated
    /// checkpoint digest from an IPC id is accepted here.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_and_publish<A:wire_v2::journal_host::Authority,S:AnchorStore,B:OsStore>(
        &mut self,db:&Instance,uid:u32,broker:&mut host::Service<B>,
        run:&mut ActiveRun<'_,A,S>,decoder:&mut wire_v2::Decoder,
        review:wire_v2::threads::Review,terminal:&mut crate::provider_auth_launcher::Terminal,
        map:impl FnOnce(&UnboundThread)->Result<NativeLink,Error>,
        mut clock:impl FnMut()->u64,
    )->Result<(),Error>{
        self.check_owner(run)?;
        let initial=run.review_first_opening(clock(),decoder)?;
        check_open_review(&initial,&review)?;
        check_opening(db,uid,broker,&self.expected,&initial,&mut clock).await?;
        let deadline=review.expires_ms.min(initial.lease.deadline_ms)
            .min(initial.account.valid_until_ms).min(initial.negotiated.valid_until_ms);
        let remaining=deadline.checked_sub(clock()).ok_or(Error::Review)?;
        if remaining==0{return Err(Error::Review);}
        let selection=initial.segment.thread.binding().selection();
        let description=format!("Open first read-only Codex thread. Account {} epoch {}; local conversation {}; run {}; model {}; workspace {}; effort {}. No automatic transfer or first prompt.",
            self.expected.account.id.escape_default(),self.expected.account.epoch,
            selection.scope.conversation.as_str().escape_default(),self.expected.run.as_str().escape_default(),
            review.model.escape_default(),review.cwd.escape_default(),
            review.reasoning_effort.as_deref().unwrap_or("default").escape_default());
        if !terminal.challenge(&description,std::time::Duration::from_millis(remaining.min(15_000))).await
            .map_err(|_|Error::Review)?{return Err(Error::Review);}
        check_opening(db,uid,broker,&self.expected,&initial,&mut clock).await?;
        if run.review_first_opening(clock(),decoder)?!=initial||clock()>=deadline{return Err(Error::Review);}
        // Mark before the first potentially effectful await. Even a failed
        // or cancelled request can have reached the actual App Server.
        self.stage=ThreadStage::Uncertain;
        let review_evidence=review.evidence.clone();
        let remaining=deadline.checked_sub(clock()).ok_or(Error::Review)?;
        if remaining==0{return Err(Error::Review);}
        let ticket=run.open_thread(review,decoder,remaining.min(2_000),&mut clock).await?;
        if ticket.operation()!=codex::Operation::StartThread||ticket.connection()!=&initial.connection{
            return Err(Error::Review);
        }
        let mut evidence:Vec<EvidenceId>=Vec::new();
        // A bounded poll without cancellation of an in-progress read.
        // Never open another thread after timeout or a rejected response.
        for _ in 0..256{
            if run.phase()==Some(codex::Phase::ThreadReady){break;}
            if run.phase()!=Some(codex::Phase::Ready){return Err(Error::Review);}
            let remaining=deadline.checked_sub(clock()).ok_or(Error::Review)?;
            if remaining==0{return Err(Error::Review);}
            run.poll(decoder,remaining.min(100),&mut clock,|id|{
                if evidence.len()>=1024{return Err(pg::lifecycle::dispatch::transport::Error::Limit);}
                evidence.push(id);Ok(())
            }).await?;
        }
        let proof=run.review_unbound_first_thread(clock(),decoder)?;
        if proof.opening!=initial||proof.evidence==review_evidence||clock()>=deadline{return Err(Error::Review);}
        let mapping=map(&proof)?;
        if mapping.protocol!=proof.native||mapping.mapping.evidence==proof.evidence
            ||mapping.mapping.evidence==review_evidence||mapping.mapping.thread!=*initial.segment.thread.id()
            ||mapping.mapping.profile!=initial.profile||mapping.mapping.identity!=initial.identity
            ||mapping.mapping.history!=initial.segment.history{return Err(Error::Review);}
        check_opening(db,uid,broker,&self.expected,&initial,&mut clock).await?;
        let now=clock();
        if now>=deadline||run.review_unbound_first_thread(now,decoder)?!=proof{return Err(Error::Review);}
        run.bind_native(now,mapping,decoder)?;
        codex_provider::bind_first_session_until(db,uid,&self.expected,run,decoder,deadline,&mut clock).await?;
        self.stage=ThreadStage::Published;
        Ok(())
    }
}
fn check_open_review(opening:&OpeningIdentity,r:&wire_v2::threads::Review)->Result<(),Error>{
    if r.lease!=opening.lease||r.connection!=opening.connection||r.binding!=opening.segment.thread
        ||r.release!=opening.release||r.native_identity!=opening.identity
        ||r.policy_revision!=opening.segment.policy_revision||r.resume.is_some()
        ||!r.configuration_verified||!r.ordinary_subscription_verified||!r.history_verified{
        return Err(Error::Review);
    }
    Ok(())
}
async fn check_opening<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,expected:&codex_provider::ExpectedBinding,
    opening:&OpeningIdentity,clock:&mut impl FnMut()->u64,
)->Result<(),Error>{
    let s=opening.segment.thread.binding().selection();
    let scope=db.browser_session_scope(uid,&expected.session).await?.ok_or(Error::Review)?;
    let link=db.run_session(uid,&expected.run).await?.ok_or(Error::Review)?;
    if expected.account.epoch!=1||opening.lease.run!=expected.run||opening.segment.generation!=expected.runtime_generation
        ||opening.profile!=expected.profile_root||opening.negotiated.revision!=expected.negotiation
        ||canonical_provider::negotiation_digest(&opening.negotiated)!=expected.capability_hash
        ||s.account!=opening.account.key||s.account.provider.as_str()!="codex"
        ||s.account.account.as_str()!=expected.account.id||s.account.owner!=scope.owner
        ||s.scope.owner!=scope.owner||s.scope.workspace!=scope.workspace
        ||s.scope.project.as_ref()!=Some(&scope.project)||s.scope.conversation!=scope.conversation
        ||link.session!=scope.session||link.conversation!=scope.conversation
        ||link.project.as_ref().is_none_or(|p|p.workspace!=scope.workspace||p.project!=scope.project)
        ||!db.first_unbound_model_run(uid,&expected.session,&expected.run).await?{
        return Err(Error::Review);
    }
    let at=clock();
    let account=db.provider_account(uid,&expected.account).await?.ok_or(Error::Review)?;
    let capability=db.current_provider_capability(uid,&expected.account,at).await?.ok_or(Error::Review)?;
    let inventory=broker.account_inventory(at,&opening.account.key,0).await?;
    if !db.is_latest_provider_epoch(uid,&expected.account).await?
        ||db.provider_account(uid,&expected.account).await?.as_ref()!=Some(&account)
        ||!db.first_unbound_model_run(uid,&expected.session,&expected.run).await?
        ||db.browser_session_scope(uid,&expected.session).await?.as_ref()!=Some(&scope){
        return Err(Error::Review);
    }
    let now=clock();
    if now<at||now>=opening.lease.deadline_ms||account.provider!=ProviderKind::Codex
        ||account.billing!=BillingKind::Subscription||account.revoked_ms.is_some()||account.bound_ms>now
        ||capability.revision!=expected.capability_revision||capability.hash!=expected.capability_hash
        ||capability.observed_ms>now||capability.expires_ms.is_none_or(|t|t<=now)
        ||inventory.account!=opening.account.key||!inventory.available||inventory.revoked||broker.dispatch_held()
        ||db.current_provider_capability(uid,&expected.account,now).await?.as_ref()!=Some(&capability){
        return Err(Error::Review);
    }
    opening.segment.thread.binding().revalidate(&opening.account,&opening.negotiated,now)
        .map_err(|_|Error::Review)?;
    Ok(())
}

/// Cold restoration uses the exact durable checkpoint, not a retained
/// worker. The existing official identity and native history reviews
/// are mandatory; a recorded provider session alone is insufficient.
pub struct ColdResume {
    pub request:FirstRun,
    pub restore:codex::checkpoint::RestoreReview,
    pub resume:ResumeReview,
}
#[allow(clippy::too_many_arguments)]
pub async fn restore_and_reserve<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,pool:&mut Pool,book:&mut Book,
    journal:&mut Journal,store:&mut impl AnchorStore,authority:&mut impl admission::Authority,
    cold:ColdResume,correlation:&CorrelationId,terminal:&mut crate::provider_auth_launcher::Terminal,
    mut clock:impl FnMut()->u64,
)->Result<Reserved,Error>{
    let ColdResume{request:r,restore,resume}=cold;
    let at=clock();
    let expected=r.expected();
    let deadline=r.selection.expires_ms.min(r.access.expires_at_ms)
        .min(r.selection.snapshot.valid_until_ms).min(r.negotiation.valid_until_ms)
        .min(restore.expires_ms).min(resume.expires_ms);
    let remaining=deadline.checked_sub(at).ok_or(Error::Review)?;
    if remaining==0||!r.matches_binding()||!physical_slot(pool,&r)
        ||book.view(&r.selection.scope).is_some()||resume.segment!=r.segment
        ||!resume.confirmed||!resume.official_ownership_verified||!resume.no_unresolved_effects
        ||!restore.confirmed||!restore.ownership_verified||!restore.history_verified
        ||!restore.no_unresolved_effects||!restore.no_live_workers||!restore.registry_verified
        ||!restore.current_segment_verified||!restore.local_session_live||!restore.read_only_profile_verified
        ||restore.generation!=r.selection.generation||restore.profile!=r.selection.profile
        ||restore.identity!=r.selection.identity||restore.release!=r.selection.release
        ||restore.last_run==r.selection.run||resume.native.thread!=*r.segment.thread.id()
        ||resume.native.profile!=restore.profile||resume.native.identity!=restore.identity
        ||resume.native.checkpoint!=restore.checkpoint||resume.native.history!=r.segment.history
        ||[&restore.evidence,&resume.evidence,&r.selection.evidence,&r.access.evidence]
            .iter().enumerate().any(|(i,e)|[&restore.evidence,&resume.evidence,&r.selection.evidence,&r.access.evidence][..i].contains(e)){
        return Err(Error::Review);
    }
    let scope=db.browser_session_scope(uid,&r.session).await?.ok_or(Error::Review)?;
    if scope.owner!=r.selection.scope.owner||scope.workspace!=r.selection.scope.workspace
        ||Some(&scope.project)!=r.selection.scope.project.as_ref()||scope.conversation!=r.selection.scope.conversation{
        return Err(Error::Review);
    }
    let saved=db.inspect_provider_session(uid,&r.session,at).await?.ok_or(Error::Review)?;
    if saved.state!=ai_persistence::ProviderSessionState::Saved||saved.provider!=ProviderKind::Codex
        ||saved.binding.account!=r.account||saved.binding.capability_revision!=r.capability_revision
        ||!db.is_latest_provider_epoch(uid,&r.account).await?{return Err(Error::Review);}
    let cap=db.current_provider_capability(uid,&r.account,at).await?.ok_or(Error::Review)?;
    if cap.revision!=expected.capability_revision||cap.hash!=expected.capability_hash
        ||cap.expires_ms.is_none_or(|t|t<=at){return Err(Error::Review);}
    let native=codex::NativeThreadRef::parse(&saved.binding.thread_ref).map_err(|_|Error::Review)?;
    let anchor=journal.require_published(store).map_err(admission::Failure::from)?;
    if anchor!=restore.anchor{return Err(Error::Review);}
    let checkpoint=journal.checkpoint_view(anchor,&r.selection.snapshot.key,r.segment.thread.id())
        .map_err(admission::Failure::from)?.ok_or(Error::Review)?;
    if checkpoint.last_run!=restore.last_run||checkpoint.checkpoint!=restore.checkpoint
        ||checkpoint.segment_generation!=r.segment.generation||checkpoint.profile_generation!=restore.generation
        ||checkpoint.profile!=restore.profile||checkpoint.identity!=restore.identity||checkpoint.release!=restore.release
        ||checkpoint.native!=resume.native.native||checkpoint.history!=resume.native.history
        ||checkpoint.workspace_revision!=r.segment.workspace_revision||checkpoint.policy_revision!=r.segment.policy_revision{
        return Err(Error::Review);
    }
    crate::canonical_auth::check_native_broker(broker,&r.selection.snapshot.key,at).await.map_err(|_|Error::Review)?;
    let text=format!("Restore saved Codex conversation {} / account {} epoch {} / previous run {} / next run {}. Same verified profile and checkpoint; no history transfer or implicit prompt.",
        scope.conversation.as_str().escape_default(),r.account.id.escape_default(),r.account.epoch,
        restore.last_run.as_str().escape_default(),r.selection.run.as_str().escape_default());
    if !terminal.challenge(&text,std::time::Duration::from_millis(remaining.min(20_000))).await
        .map_err(|_|Error::Review)?{return Err(Error::Review);}
    let now=clock();
    if now<at||now>=deadline||!physical_slot(pool,&r)||book.view(&r.selection.scope).is_some()
        ||db.inspect_provider_session(uid,&r.session,now).await?.as_ref()!=Some(&saved)
        ||db.current_provider_capability(uid,&r.account,now).await?.as_ref()!=Some(&cap)
        ||db.browser_session_scope(uid,&r.session).await?.as_ref()!=Some(&scope)
        ||!db.is_latest_provider_epoch(uid,&r.account).await?
        ||journal.require_published(store).map_err(admission::Failure::from)?!=anchor{
        return Err(Error::Review);
    }
    crate::canonical_auth::check_native_broker(broker,&r.selection.snapshot.key,now).await.map_err(|_|Error::Review)?;
    let now=clock();
    if now>=deadline{return Err(Error::Review);}
    journal.review_idle_selection(store,now,&r.selection).map_err(admission::Failure::from)?;
    authority.revalidate(&r.selection,&r.segment,&r.access,now)?;
    // F01 enforces completed exact predecessor, no competing run, current
    // account and capability in a single transaction. No replay if the
    // subsequent physical reservation fails.
    if db.provider_compaction_receipt(uid,&r.session,&restore.last_run).await?.is_some(){
        // Check the durable receipt against the independently reviewed
        // journal checkpoint in the same canonical admission transaction.
        db.create_post_compaction_codex_model_run(uid,&scope,&restore.last_run,native.as_str(),
            checkpoint.checkpoint,checkpoint.segment_generation,&r.selection.run,correlation,
            &r.account,r.capability_revision,expected.capability_hash,deadline,||Ok(clock())).await?;
    }else{
        db.create_successor_codex_model_run(uid,&scope,&restore.last_run,native.as_str(),&r.selection.run,
            correlation,&r.account,r.capability_revision,expected.capability_hash,deadline,||Ok(clock())).await?;
    }
    let now=clock();
    if now>=deadline||!db.unbound_model_turn(uid,&r.session,&r.selection.run).await?
        ||journal.require_published(store).map_err(admission::Failure::from)?!=anchor{
        return Err(Error::Review);
    }
    // Existing journal implementation reconstructs the exact NativeRef
    // from durable evidence. Book::admit compares it to ResumeReview.
    journal.restore_checkpoint(now,&restore,r.segment.clone(),&r.selection.snapshot,&r.negotiation,pool,book)
        .map_err(admission::Failure::from)?;
    book.visible(&r.selection.scope,true).map_err(|_|Error::Review)?;
    let account=r.selection.snapshot.clone();let negotiation=r.negotiation.clone();
    let resume_link=NativeLink{protocol:native,mapping:resume.native.clone()};
    let reservation=admission::reserve_new(pool,book,journal,store,authority,clock(),
        r.segment,r.selection,r.access,r.negotiation,Some(resume))?;
    Ok(Reserved{resume_link:Some(resume_link),reservation,expected,account,negotiation})
}

/// Separate one-shot state for a cold, already reserved native owner.
/// The old canonical binding is immutable, never republished as new.
pub struct RestoredThread{
    expected:codex_provider::ExpectedBinding,
    worker:WorkerId,
    stage:ThreadStage,
}
impl RestoredThread{
    pub fn new<A:wire_v2::journal_host::Authority,S:AnchorStore>(
        expected:codex_provider::ExpectedBinding,run:&ActiveRun<'_,A,S>,
    )->Result<Self,Error>{
        if expected.run!=run.lease().run||expected.runtime_generation!=run.segment().generation
            ||run.phase()!=Some(codex::Phase::Ready){return Err(Error::Review);}
        Ok(Self{expected,worker:run.worker(),stage:ThreadStage::Fresh})
    }
    pub fn expected(&self)->&codex_provider::ExpectedBinding{&self.expected}
    pub fn stage(&self)->ThreadStage{self.stage}
    #[allow(clippy::too_many_arguments)]
    pub async fn resume_and_verify<A:wire_v2::journal_host::Authority,S:AnchorStore,B:OsStore>(
        &mut self,db:&Instance,uid:u32,broker:&mut host::Service<B>,run:&mut ActiveRun<'_,A,S>,
        decoder:&mut wire_v2::Decoder,review:wire_v2::threads::Review,
        terminal:&mut crate::provider_auth_launcher::Terminal,
        verify_history:impl FnOnce(&wire_v2::history::Snapshot,&Segment)->Result<bool,Error>,
        mut clock:impl FnMut()->u64,
    )->Result<Vec<EvidenceId>,Error>{
        if self.stage!=ThreadStage::Fresh||self.worker!=run.worker()||self.expected.run!=run.lease().run{
            return Err(Error::Review);
        }
        let initial=run.review_restored_opening(clock(),decoder)?;
        let saved=check_restored(db,uid,broker,&self.expected,&initial,&mut clock).await?;
        let native=codex::NativeThreadRef::parse(&saved.binding.thread_ref).map_err(|_|Error::Review)?;
        if review.lease!=initial.lease||review.connection!=initial.connection||review.binding!=initial.segment.thread
            ||review.release!=initial.release||review.native_identity!=initial.identity
            ||review.policy_revision!=initial.segment.policy_revision
            ||review.resume.as_ref().is_none_or(|(id,_)|id!=&native)
            ||!review.configuration_verified||!review.ordinary_subscription_verified||!review.history_verified{
            return Err(Error::Review);
        }
        let deadline=review.expires_ms.min(initial.lease.deadline_ms)
            .min(initial.account.valid_until_ms).min(initial.negotiated.valid_until_ms);
        let remaining=deadline.checked_sub(clock()).ok_or(Error::Review)?;
        if remaining==0{return Err(Error::Review);}
        let text=format!("Resume exact saved Codex thread. Account {} epoch {}; conversation {}; run {}; model {}; workspace {}. Read native history before sending; no content copied automatically.",
            self.expected.account.id.escape_default(),self.expected.account.epoch,
            initial.segment.thread.binding().selection().scope.conversation.as_str().escape_default(),
            self.expected.run.as_str().escape_default(),review.model.escape_default(),review.cwd.escape_default());
        if !terminal.challenge(&text,std::time::Duration::from_millis(remaining.min(15_000))).await
            .map_err(|_|Error::Review)?{return Err(Error::Review);}
        if check_restored(db,uid,broker,&self.expected,&initial,&mut clock).await?!=saved
            ||run.review_restored_opening(clock(),decoder)?!=initial||clock()>=deadline{return Err(Error::Review);}
        self.stage=ThreadStage::Uncertain;
        let remaining=deadline.checked_sub(clock()).filter(|n|*n>0).ok_or(Error::Review)?;
        let ticket=run.open_thread(review,decoder,remaining.min(2_000),&mut clock).await?;
        if ticket.operation()!=codex::Operation::ResumeThread||ticket.connection()!=&initial.connection{return Err(Error::Review);}
        let mut evidence=Vec::new();
        // One bounded loop for both acknowledgement and complete paginated
        // history. A pending read is polled, never repeated. Any incomplete
        // or changed revision leaves the runtime unpublished.
        for _ in 0..512{
            let remaining=deadline.checked_sub(clock()).filter(|n|*n>0).ok_or(Error::Review)?;
            if run.native_reply_pending(){
                run.poll(decoder,remaining.min(100),&mut clock,|id|{
                    if evidence.len()>=1024{return Err(pg::lifecycle::dispatch::transport::Error::Limit);}
                    evidence.push(id);Ok(())
                }).await?;
                continue;
            }
            if run.phase()!=Some(codex::Phase::ThreadReady){return Err(Error::Review);}
            if run.history().is_some(){break;}
            if run.read_history_page(decoder,remaining.min(2_000),&mut clock).await?.is_none(){
                return Err(Error::Review);
            }
        }
        let history=run.history().ok_or(Error::Review)?;
        if !verify_history(history,&initial.segment)?{return Err(Error::Review);}
        let now=clock();
        let route=run.review_text_route(now,decoder)?;
        if now>=deadline||route.native()!=&native||route.lease()!=&initial.lease||route.segment()!=&initial.segment
            ||check_restored(db,uid,broker,&self.expected,&initial,&mut clock).await?!=saved
            ||clock()>=deadline{return Err(Error::Review);}
        self.stage=ThreadStage::Published;
        Ok(evidence)
    }
}
async fn check_restored<B:OsStore>(
    db:&Instance,uid:u32,broker:&mut host::Service<B>,expected:&codex_provider::ExpectedBinding,
    opening:&OpeningIdentity,clock:&mut impl FnMut()->u64,
)->Result<ai_persistence::SavedProviderSession,Error>{
    let s=opening.segment.thread.binding().selection();
    let scope=db.browser_session_scope(uid,&expected.session).await?.ok_or(Error::Review)?;
    let at=clock();
    let saved=db.inspect_provider_session(uid,&expected.session,at).await?.ok_or(Error::Review)?;
    let capability=db.current_provider_capability(uid,&expected.account,at).await?.ok_or(Error::Review)?;
    if opening.lease.run!=expected.run||opening.segment.generation!=expected.runtime_generation
        ||opening.profile!=expected.profile_root||opening.negotiated.revision!=expected.negotiation
        ||canonical_provider::negotiation_digest(&opening.negotiated)!=expected.capability_hash
        ||expected.account.epoch!=1||s.account!=opening.account.key||s.account.provider.as_str()!="codex"
        ||s.account.account.as_str()!=expected.account.id||s.account.owner!=scope.owner
        ||s.scope.owner!=scope.owner||s.scope.workspace!=scope.workspace
        ||s.scope.project.as_ref()!=Some(&scope.project)||s.scope.conversation!=scope.conversation
        ||saved.state!=ai_persistence::ProviderSessionState::Saved||saved.provider!=ProviderKind::Codex
        ||saved.binding.account!=expected.account||saved.binding.capability_revision!=expected.capability_revision
        ||capability.revision!=expected.capability_revision||capability.hash!=expected.capability_hash
        ||!db.is_latest_provider_epoch(uid,&expected.account).await?
        ||!db.unbound_model_turn(uid,&expected.session,&expected.run).await?{return Err(Error::Review);}
    crate::canonical_auth::check_native_broker(broker,&s.account,at).await.map_err(|_|Error::Review)?;
    let now=clock();
    if now<at||now>=opening.lease.deadline_ms||capability.expires_ms.is_none_or(|t|t<=now)
        ||db.inspect_provider_session(uid,&expected.session,now).await?.as_ref()!=Some(&saved)
        ||db.current_provider_capability(uid,&expected.account,now).await?.as_ref()!=Some(&capability)
        ||db.browser_session_scope(uid,&expected.session).await?.as_ref()!=Some(&scope){
        return Err(Error::Review);
    }
    opening.segment.thread.binding().revalidate(&opening.account,&opening.negotiated,now).map_err(|_|Error::Review)?;
    Ok(saved)
}
