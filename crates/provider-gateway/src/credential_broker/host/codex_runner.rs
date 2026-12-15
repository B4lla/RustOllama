//! Complete foreground broker orchestration for a principal-owned Codex turn.
//! The caller already owns the F01 lease, registry, protected journals and
//! trusted observer. No request may come directly from an untrusted client.
use super::{Clock, Error as BrokerError, RegisteredRun, Service, OsStore,
    codex_accounts, codex_supervisor::CodexSupervisor};
use crate::{codex::{account_registry::Registry, anchor_store::Protection,
    profile_journal::{AnchorStore, Journal}, wire_v2::{self, journal_host, startup}},
    credential_broker::{Access, Hash, Live, Operation, native_adapter, remote_result},
    lifecycle::{Pool, sessions::Book, process::{admission, retirement, turn_driver, session_monitor}}};
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Broker(BrokerError),
    Account(codex_accounts::Error),
    Driver(turn_driver::Error),
    Registry(crate::lifecycle::process::Error),
    Review,
}
impl From<BrokerError> for Error {
    fn from(e: BrokerError) -> Self { Self::Broker(e) }
}
impl From<codex_accounts::Error> for Error {
    fn from(e: codex_accounts::Error) -> Self { Self::Account(e) }
}
pub struct Intent {
    pub request: turn_driver::Request,
    pub access: Access,
    pub live: Live,
    pub host: native_adapter::HostObservation,
    pub text: String,
    pub grant_evidence: EvidenceId,
    pub completion_evidence: EvidenceId,
    pub nonce: Hash,
    pub confirmed: bool,
}
pub struct Completed {
    pub report: turn_driver::Report,
    pub receipt: remote_result::PendingReceipt,
}
impl Intent {
    /// Structural preflight only. Never grants authority or starts a process.
    pub fn validate(&self)->Result<(),Error>{check(self)}
}
fn check(intent: &Intent) -> Result<(), Error> {
    let Operation::Native(native) = &intent.access.operation else { return Err(Error::Review); };
    let digest: Hash = Sha256::digest(intent.text.as_bytes()).into();
    let request=&intent.request;
    turn_driver::check_request(request).map_err(Error::Driver)?;
    let selection=&request.selection;
    let binding=request.segment.thread.binding();
    if !intent.confirmed || intent.text.trim().is_empty() || intent.text.len()>65_536
        || intent.text.contains('\0') || intent.live.access != intent.access
        || intent.access.job.run!=selection.run || intent.access.job.scope!=selection.scope
        || intent.access.credential.account!=selection.snapshot.key
        || intent.access.credential.generation!=selection.generation
        || intent.access.policy_revision!=selection.policy
        || intent.access.job.deadline_ms>selection.expires_ms
        || intent.access.job.deadline_ms>request.access.expires_at_ms
        || intent.access.job.deadline_ms>request.negotiated.valid_until_ms
        || intent.access.job.deadline_ms>selection.snapshot.valid_until_ms
        || intent.access.job.deadline_ms>intent.live.valid_until_ms
        || intent.access.job.deadline_ms>intent.host.valid_until_ms
        || request.segment.policy_revision!=selection.policy
        || binding.selection().scope!=selection.scope || binding.selection().account!=selection.snapshot.key
        || &request.access.binding!=binding || request.access.profile_root!=selection.profile
        || request.access.native_identity!=selection.identity || request.access.release!=selection.release
        || request.access.policy_revision!=selection.policy || request.access.evidence==selection.evidence
        || intent.host.credential_locator!=intent.access.credential.id
        || intent.host.credential_generation!=selection.generation || intent.host.policy_revision!=selection.policy
        || intent.live.provider.as_ref().is_none_or(|p|p.profile!=selection.snapshot||p.negotiated!=request.negotiated)
        || intent.grant_evidence==selection.evidence || intent.completion_evidence==selection.evidence
        || native.thread != intent.request.segment.thread || native.request_sha256 != digest
        || intent.host.request_sha256 != digest || intent.host.thread != native.thread
        || intent.host.surface != native_adapter::Surface::CodexAppServer
        || intent.host.account != intent.request.selection.snapshot.key
        || intent.host.session != turn_driver::session_digest(&intent.request.connection, &intent.request.selection)
        || intent.grant_evidence == intent.completion_evidence
    {
        return Err(Error::Review);
    }
    Ok(())
}
/// Observer obtains current registry/profile/OS supervision facts on every
/// call. For a terminal it must independently verify the just-completed
/// incarnation, not claim that a closed child is still online.
pub trait Observer {
    fn observe(&mut self) -> impl std::future::Future<
        Output = Result<(Live, native_adapter::HostObservation), BrokerError>> + '_;
    fn observe_terminal(&mut self) -> impl std::future::Future<
        Output = Result<(Live,native_adapter::HostObservation),BrokerError>> + '_ {
        self.observe()
    }
}
/// Fixed reviewed local authorization lease. There is deliberately no
/// renewal method, and no new observation/evidence ID is generated by
/// the driver. This is only usable within the original live policy
/// window, while the central broker and physical monitor recheck state.
/// The authenticated command owner keeps the cancellation sender alive.
pub struct FixedObserver<'a,C>{
    live:Live,host:native_adapter::HostObservation,clock:&'a C,
    cancel:tokio::sync::watch::Receiver<bool>,
}
impl<'a,C:Clock> FixedObserver<'a,C>{
    pub fn from_intent(intent:&Intent,clock:&'a C,cancel:tokio::sync::watch::Receiver<bool>)
        ->Result<Self,Error>{
        check(intent)?;
        let this=Self{live:intent.live.clone(),host:intent.host.clone(),clock,cancel};
        this.current()?;
        Ok(this)
    }
    fn current(&self)->Result<(),BrokerError>{
        let now=self.clock.now_ms()?;
        if *self.cancel.borrow()||self.cancel.has_changed().is_err()
            ||now<self.live.observed_ms||now<self.host.observed_ms
            ||now>=self.live.valid_until_ms||now>=self.host.valid_until_ms
            ||now>=self.live.access.job.deadline_ms{
            return Err(BrokerError::Recovery);
        }
        Ok(())
    }
}
impl<C:Clock> Observer for FixedObserver<'_,C>{
    async fn observe(&mut self)->Result<(Live,native_adapter::HostObservation),BrokerError>{
        self.current()?;
        Ok((self.live.clone(),self.host.clone()))
    }
}

/// Concrete wrapper joins physical lifecycle facts to independently
/// refreshed policy/peer/credential evidence. It never renews timestamps
/// itself and cannot promote a reserved profile to an authenticated child.
struct Monitored<'a,O,C>{
    inner:&'a mut O, clock:&'a C, monitor:session_monitor::Monitor,
    access:Access, session:Hash, request:Hash,
}
impl<O:Observer,C:Clock> Monitored<'_,O,C>{
    async fn review(&mut self,terminal:bool)->Result<(Live,native_adapter::HostObservation),BrokerError>{
        self.monitor.review(self.session,self.clock.now_ms()?,terminal).map_err(|_|BrokerError::Recovery)?;
        let (live,host)=if terminal{self.inner.observe_terminal().await?}else{self.inner.observe().await?};
        if live.access!=self.access||host.session!=self.session||host.request_sha256!=self.request
            ||host.account!=self.access.credential.account||host.credential_locator!=self.access.credential.id
            ||host.credential_generation!=self.access.credential.generation||host.policy_revision!=self.access.policy_revision{
            return Err(BrokerError::Recovery);
        }
        self.monitor.review(self.session,self.clock.now_ms()?,terminal).map_err(|_|BrokerError::Recovery)?;
        Ok((live,host))
    }
}
impl<O:Observer,C:Clock> Observer for Monitored<'_,O,C>{
    async fn observe(&mut self)->Result<(Live,native_adapter::HostObservation),BrokerError>{self.review(false).await}
    async fn observe_terminal(&mut self)->Result<(Live,native_adapter::HostObservation),BrokerError>{self.review(true).await}
}
/// A single authenticated foreground call. The registered collector and
/// real process driver run concurrently without spawning/detaching either.
/// If collection fails the broker stop channel interrupts process I/O;
/// the driver still gets its cleanup path before this function returns.
pub async fn execute<B, A, S, H, O, P, R>(
    service: Arc<Mutex<Service<B>>>, registry: &mut Registry<P,R>,
    intent: Intent, pool: &mut Pool, book: &mut Book,
    journal: &mut Journal, store: &mut S, authority: &mut A, host: &mut H,
    startup_decoder: &mut startup::Decoder, decoder: &mut wire_v2::Decoder,
    observer: &mut O, clock: &impl Clock,
) -> Result<Completed, Error>
where B: OsStore, A: admission::Authority + journal_host::Authority + retirement::RetainedExitAuthority,
    S: AnchorStore, H: turn_driver::Host, O: Observer, P: Protection, R: AnchorStore,
{
    check(&intent)?;
    let account = intent.request.selection.snapshot.key.clone();
    let now=clock.now_ms()?;
    let deadline=intent.access.job.deadline_ms.min(intent.host.valid_until_ms)
        .min(intent.live.valid_until_ms).min(intent.request.selection.expires_ms)
        .min(intent.request.negotiated.valid_until_ms);
    let (physical,monitor)=session_monitor::pair(intent.host.session,now,deadline,30_000).map_err(Error::Registry)?;
    let mut observer=Monitored{inner:observer,clock,monitor,access:intent.access.clone(),
        session:intent.host.session,request:intent.host.request_sha256};
    registry.review_selection(journal, store, &intent.request.selection, clock.now_ms()?)
        .map_err(Error::Registry)?;
    let grant = service.lock().await.issue_codex_turn(journal, store, clock,
        &intent.request.selection, intent.access.clone(), &intent.live,
        intent.grant_evidence, intent.nonce, true).await?;
    let (supervisor, receiver) = CodexSupervisor::pair();
    let mut registered = match RegisteredRun::start_native(service.clone(), clock,
        grant, intent.access.node, &intent.live, intent.text.as_bytes(), &intent.host,
        supervisor).await {
        Ok(run) => run,
        Err(error) => {
            let mut authority = service.lock().await;
            match clock.now_ms() {
                Ok(now) => { if authority.interrupt(now, &grant).await.is_err() { authority.fail_closed(); } }
                Err(_) => authority.fail_closed(),
            }
            return Err(error.into());
        }
    };
    let work = match receiver.await {
        Ok(work)=>work,
        Err(_)=>{
            drop(registered);
            let mut authority=service.lock().await;
            match clock.now_ms(){
                Ok(now)=>{if authority.interrupt(now,&grant).await.is_err(){authority.fail_closed();}}
                Err(_)=>authority.fail_closed(),
            }
            return Err(BrokerError::Recovery.into());
        }
    };
    let (driven, collected) = tokio::join!(
        turn_driver::execute(work, intent.request, physical, pool, book, journal, store, authority,
            host, startup_decoder, decoder, clock),
        registered.collect_native_observed(clock, &mut observer),
    );
    // Do not publish a terminal if the independent registry has changed
    // or failed while the process was active. Its physical owner is now
    // closed; central interruption preserves the hold for reconciliation.
    let verified = async {
        let report = driven.map_err(Error::Driver)?;
        collected?;
        if !registry.review_ready(journal, store, &account).map_err(Error::Registry)? {
            return Err(Error::Review);
        }
        let (live, proof) = tokio::time::timeout(std::time::Duration::from_secs(1), observer.observe_terminal())
            .await.map_err(|_| BrokerError::Recovery)??;
        Ok::<_, Error>((report, live, proof))
    }.await;
    let (report, live, proof) = match verified {
        Ok(result) => result,
        Err(error) => {
            drop(registered);
            let mut authority = service.lock().await;
            match clock.now_ms() {
                Ok(now) => { if authority.interrupt(now, &grant).await.is_err() { authority.fail_closed(); } }
                Err(_) => authority.fail_closed(),
            }
            return Err(error);
        }
    };
    let receipt=match registered.finish_native(clock,&live,&proof,intent.completion_evidence).await{
        Ok(receipt)=>receipt,
        Err(error)=>{
            // finish_native consumes the registration. Do not retry
            // completion or publish F01 output after an ambiguous error.
            // Recheck the broker and leave the exact grant interrupted
            // (or the service fail-closed if it cannot prove the state).
            let mut authority=service.lock().await;
            match clock.now_ms(){
                Ok(now)=>{if authority.interrupt(now,&grant).await.is_err(){authority.fail_closed();}}
                Err(_)=>authority.fail_closed(),
            }
            return Err(error.into());
        }
    };
    Ok(Completed { report, receipt })
}
