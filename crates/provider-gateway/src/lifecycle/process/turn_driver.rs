//! Foreground one-turn Codex driver for the authenticated principal.
//! Owns the entire process lifecycle; no detached task, arbitrary JSON-RPC,
//! account fallback, raw credentials or fabricated completion. External
//! authority supplies reviewed OS/configuration, registry and history facts.
use super::{self as process, admission, bootstrap, managed, retirement, session_monitor, LaunchReview, Prepared};
use crate::{AccountSnapshot, Negotiated, codex::{self, profile_journal::{AnchorStore, Journal, SelectionReview},
    wire_v2::{self, journal_host, threads, startup}},
    credential_broker::{self, host::{Clock, codex_supervisor::CodexWork}, native_adapter},
    lifecycle::{AccessReview, Lease, Observation, Pool, Start, dispatch::{NativeLink,
        transport::{Error as WireError, approval::{Challenge, Decision}}},
        sessions::{Book, Checkpoint, ResumeReview, Segment}},
    telemetry::TokenSnapshot};
use ai_domain::EvidenceId;
use sha2::{Digest, Sha256};

#[cfg(target_os = "linux")]
pub type Containment = process::cgroup::Group;
#[cfg(windows)]
pub type Containment = process::job::Group;
#[cfg(target_os = "linux")]
type PhysicalProfile = super::linux_enrollment::LinuxRunProfile;
#[cfg(windows)]
type PhysicalProfile = super::windows_enrollment::WindowsRunProfile;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Broker(credential_broker::host::Error),
    Admission(admission::Failure),
    Managed(managed::Error),
    Process(process::Error),
    Review,
    Limit,
    Recovery,
}
impl From<credential_broker::host::Error> for Error {
    fn from(e: credential_broker::host::Error) -> Self { Self::Broker(e) }
}
impl From<admission::Failure> for Error {
    fn from(e: admission::Failure) -> Self { Self::Admission(e) }
}
impl From<managed::Error> for Error {
    fn from(e: managed::Error) -> Self { Self::Managed(e) }
}
impl From<process::Error> for Error {
    fn from(e: process::Error) -> Self { Self::Process(e) }
}

/// Explicitly selected local session incarnation. The registry/observer
/// must use this digest as HostObservation.session before issuing the grant.
/// It is not proof of authentication: startup independently verifies it.
pub fn session_digest(connection: &codex::ConnectionId, selection: &SelectionReview) -> [u8;32] {
    let mut h = Sha256::new();
    for field in [b"rust-ai/codex-driver-session/v1".as_slice(),
        connection.as_str().as_bytes(), selection.snapshot.key.owner.as_str().as_bytes(),
        selection.snapshot.key.account.as_str().as_bytes(), selection.run.as_str().as_bytes(),
        selection.profile.as_slice(), selection.identity.as_slice(), selection.release.as_slice(),
        selection.policy.as_slice(), selection.generation.to_le_bytes().as_slice()] {
        h.update((field.len() as u64).to_le_bytes());
        h.update(field);
    }
    h.finalize().into()
}

/// Exact reviewed job request, never accepted directly from public IPC.
pub struct Request {
    pub segment: Segment,
    pub selection: SelectionReview,
    pub access: AccessReview,
    pub negotiated: Negotiated,
    pub resume: Option<ResumeReview>,
    pub existing_link: Option<NativeLink>,
    pub connection: codex::ConnectionId,
    pub timeout_ms: u64,
    pub frame_limit: usize,
    /// Explicit local conversation response capture. No remote output.
    pub capture_response: bool,
    /// Linux uses a concrete pinned-profile bootstrap instead of trusting
    /// a host-defined account/model response projection.
    #[cfg(target_os = "linux")]
    pub linux_startup: super::linux_enrollment::RunPolicy,
    #[cfg(windows)]
    pub windows_startup: super::windows_enrollment::RunPolicy,
}

/// Built from the actual allocated Start (worker/epoch/deadline), not
/// from the requester's guessed ID. Group must already have the gate.
pub struct Launch {
    pub prepared: Prepared,
    pub review: LaunchReview,
    pub containment: Containment,
    pub bootstrap: bootstrap::Review,
    pub observation: Observation,
}

pub enum ThreadMode {
    ReadOnly,
    WorkspaceWrite(threads::WriteReview),
    Auto { write: Option<threads::WriteReview>, review: wire_v2::auto_compact::Review },
}
pub struct ThreadPlan {
    pub review: threads::Review,
    pub mode: ThreadMode,
}

pub struct ApprovalAnswer {
    pub decision: Decision,
    pub policy: ai_tool_broker::Policy,
    pub grant: Option<ai_tool_broker::Approval>,
}

/// Read-only state of the exact accepted terminal, pending run, native
/// mapping and most recent worker observation. The host need not invent
/// or reconstruct any of these values, including the initial mapping.
pub struct CompletionContext{
    pub fact:crate::lifecycle::dispatch::transport::TerminalFact,
    pub pending:crate::lifecycle::sessions::PendingRun,
    pub mapping:crate::lifecycle::sessions::NativeRef,
    pub previous:Observation,
}
impl CompletionContext{
    /// Compose a checkpoint from the verified existing mapping and the
    /// independently reviewed new history/revision and evidence.
    /// Calling this does not establish that the new history is authoritative.
    pub fn checkpoint(&self,history:crate::lifecycle::Digest,
        workspace_revision:crate::lifecycle::Digest,checkpoint:crate::lifecycle::Digest,
        mapping_evidence:EvidenceId,terminal_evidence:EvidenceId,evidence:EvidenceId,
        history_verified:bool)->Checkpoint{
        let mut mapping=self.mapping.clone();
        mapping.history=history;mapping.checkpoint=checkpoint;mapping.evidence=mapping_evidence;
        Checkpoint{pending:self.pending.clone(),history,workspace_revision,native:Some(mapping),
            terminal_evidence,evidence,history_verified}
    }
    fn check(&self,review:&CompletionReview)->Result<(),Error>{
        let observation=&review.observation;
        let checkpoint=&review.checkpoint;
        let next=checkpoint.native.as_ref().ok_or(Error::Review)?;
        if observation.worker!=self.previous.worker||observation.release!=self.previous.release
            ||observation.profile_root!=self.previous.profile_root
            ||observation.native_identity!=self.previous.native_identity
            ||observation.policy_revision!=self.previous.policy_revision
            ||observation.sequence<=self.previous.sequence||observation.evidence==self.previous.evidence
            ||checkpoint.pending!=self.pending||!checkpoint.history_verified
            ||checkpoint.terminal_evidence!=observation.evidence
            ||next.thread!=self.mapping.thread||next.native!=self.mapping.native
            ||next.profile!=self.mapping.profile||next.identity!=self.mapping.identity
            ||next.history!=checkpoint.history||next.checkpoint==self.mapping.checkpoint
            ||next.evidence==self.mapping.evidence||checkpoint.evidence==next.evidence
            ||checkpoint.evidence==observation.evidence||next.evidence==observation.evidence{
            return Err(Error::Review);
        }
        Ok(())
    }
}
/// Host derives turn-specific usage and reconciliation from actual tracked
/// events. Thread totals/last model-call totals alone are NOT turn usage.
pub struct CompletionReview {
    pub observation: Observation,
    pub checkpoint: Checkpoint,
    pub tokens: u64,
    pub zero_additional_cost: bool,
    pub effects_resolved: bool,
    pub permissions_resolved: bool,
}

/// Driver callbacks are principal-local, independently verified and
/// bounded. The wire Host projects actual deltas/items into an authenticated
/// sink; persist_event commits its evidence before the driver advances.
/// No default allow, synthetic exit, or inferred successful turn.
pub trait Host: startup::Host {
    fn prepare_launch(&mut self, start: &Start, now: u64) -> Result<Launch, Error>;
    fn thread_plan(&mut self, lease: &Lease, segment: &Segment,
        connection: &codex::ConnectionId, now: u64) -> Result<ThreadPlan, Error>;
    /// On the anchored resume path the driver supplies the exact private
    /// reference from the previous checkpoint, rather than expecting the
    /// UI/host to reconstruct it. Keep the existing plan review and do
    /// not overwrite a conflicting independently reviewed reference.
    fn thread_plan_resume(&mut self,lease:&Lease,segment:&Segment,connection:&codex::ConnectionId,
        expected:&NativeLink,raw:&str,now:u64)->Result<ThreadPlan,Error>{
        let mut plan=self.thread_plan(lease,segment,connection,now)?;
        if !plan.review.history_verified||!plan.review.configuration_verified
            ||!plan.review.ordinary_subscription_verified{return Err(Error::Review);}
        if let Some((id,wire))=&plan.review.resume{
            if id!=&expected.protocol||wire!=raw{return Err(Error::Review);}
        }else{
            plan.review.resume=Some((expected.protocol.clone(),raw.to_owned()));
        }
        Ok(plan)
    }
    /// Review the actual bounded provider history against the previous
    /// checkpoint, not merely the fact that the pager reached its end.
    /// Must compare authoritative history and ownership; never infer
    /// a match from the presence of a snapshot.
    /// Exact pre-prompt local F01 transcript, loaded by the owning runtime
    /// and rechecked in its queued-message transaction. Never IPC input.
    fn prior_transcript(&self)->Option<&[[u8;32]]>{None}
    fn review_resumed_history(&mut self,_segment:&Segment,_lease:&Lease,_expected:&NativeLink,
        _observed:&wire_v2::history::Snapshot,_now:u64)->Result<(),Error>{
        Err(Error::Review)
    }
    fn native_link(&mut self, segment: &Segment, lease: &Lease,
        native: &codex::NativeThreadRef, evidence: &EvidenceId, now: u64)
        -> Result<NativeLink, Error>;
    fn persist_event(&mut self, evidence: EvidenceId) -> Result<(), WireError>;
    /// Local UI only. Updates are tentative until the durable broker receipt
    /// and chat transaction complete; no private reasoning or tool output.
    fn publish_chat_update(&mut self, _update: &wire_v2::chat_stream::Update)
        -> Result<(), WireError> { Ok(()) }
    /// Opt-in, read-only provider quota RPC, not a credit reset or billing change.
    fn wants_quota(&self)->bool {false}
    fn publish_usage(&mut self,_usage:&UsageView)->Result<(),WireError>{Ok(())}
    /// Return a decision only from the actual local policy/explicit user
    /// approval. None fails closed; no automatic acceptance.
    fn approval<'a>(&'a mut self, challenge: &'a Challenge, now: u64)
        -> impl std::future::Future<Output = Result<ApprovalAnswer, Error>> + 'a;
    fn completion(&mut self, segment: &Segment, lease: &Lease, outcome: codex::Outcome,
        usage: Option<&TokenSnapshot>, now: u64) -> Result<CompletionReview, Error>;
    /// The normal driver supplies the actual correlated terminal fact
    /// and captured message count. Older hosts still provide the same
    /// independent completion review; the fact never grants approval.
    fn completion_observed(&mut self,context:&CompletionContext,
        usage:Option<&TokenSnapshot>,now:u64)->Result<CompletionReview,Error>{
        self.completion(&context.pending.segment,context.fact.lease(),context.fact.outcome(),usage,now)
    }
    fn review_exit(&mut self, scope: &process::ExitScope, direct: process::DirectExit,
        now: u64) -> Result<process::ExitReview, process::Error>;
}

/// Sanitized provider-reported quota, with native identity removed.
#[derive(Clone,PartialEq,Eq)]
pub struct QuotaView{
    pub account:crate::AccountKey,
    pub observed_ms:u64,pub expires_ms:u64,pub complete:bool,
    pub ordinary_usage_allowed:Option<bool>,
    pub windows:Vec<crate::telemetry::PercentWindow>,
}
/// Context capacity and latest model-call usage retain their provenance;
/// neither is relabelled as context occupancy or turn totals.
#[derive(Clone,PartialEq,Eq)]
pub struct UsageView{
    pub tokens:Option<TokenSnapshot>,
    pub quota:Option<QuotaView>,
}
fn usage_view<A:journal_host::Authority,S:AnchorStore>(active:&managed::ActiveRun<'_,A,S>,now:u64)->UsageView{
    let quota=active.quota(now).map(|q|{
        let p=q.projection();
        QuotaView{account:p.account.clone(),observed_ms:p.observed_ms,expires_ms:p.expires_ms,
            complete:p.complete,ordinary_usage_allowed:q.ordinary_usage_allowed,windows:p.windows.clone()}
    });
    UsageView{tokens:active.telemetry().and_then(|l|l.tokens()).cloned(),quota}
}
/// Only exposed after durable local checkpoint and physical cleanup.
pub struct Report {
    pub segment: Segment,
    pub outcome: codex::Outcome,
    pub tokens: u64,
    pub usage: Option<TokenSnapshot>,
    pub quota:Option<QuotaView>,
    pub responses: Vec<String>,
}

fn stamp(clock: &impl Clock) -> u64 { clock.now_ms().unwrap_or(u64::MAX) }
pub(crate) fn check_request(request: &Request) -> Result<(), Error> {
    if request.timeout_ms == 0 || request.timeout_ms > 30_000 || request.frame_limit == 0
        || request.frame_limit > crate::framing::MAX_FRAME_BYTES
        || request.resume.is_some() != request.existing_link.is_some() {
        return Err(Error::Review);
    }
    if let (Some(resume), Some(link)) = (&request.resume, &request.existing_link) {
        if resume.segment != request.segment || resume.native != link.mapping {
            return Err(Error::Review);
        }
    }
    Ok(())
}
fn clean_outcome(outcome: codex::Outcome) -> Result<credential_broker::Outcome, Error> {
    match outcome {
        codex::Outcome::Completed => Ok(credential_broker::Outcome::Completed),
        codex::Outcome::Interrupted => Ok(credential_broker::Outcome::CancelledClean),
        codex::Outcome::Failed => Ok(credential_broker::Outcome::FailedClean),
        codex::Outcome::Unknown => Err(Error::Recovery),
    }
}
async fn wait_pending<A: journal_host::Authority, S: AnchorStore>(
    active: &mut managed::ActiveRun<'_, A, S>, host: &mut impl Host,
    decoder: &mut wire_v2::Decoder, clock: &impl Clock, timeout: u64,
) -> Result<(), Error> {
    while active.pending() {
        if active.approval().is_some() || active.authentication_fault().is_some() {
            return Err(Error::Review);
        }
        let updates = active.poll_chat(decoder, timeout, || stamp(clock), |e| host.persist_event(e)).await?;
        for update in &updates {
            host.publish_chat_update(update).map_err(|e| Error::Managed(e.into()))?;
        }
    }
    Ok(())
}

async fn drive_active<A: journal_host::Authority + retirement::RetainedExitAuthority, S: AnchorStore>(
    active: &mut managed::ActiveRun<'_, A, S>, host: &mut impl Host,
    decoder: &mut wire_v2::Decoder, clock: &impl Clock, connection: &codex::ConnectionId,
    resumed: bool, text: &str, timeout: u64, physical: &mut session_monitor::Driver,
    profile: &mut PhysicalProfile, workspace:&std::path::Path,
    saved_wire:Option<&str>,existing_link:Option<&NativeLink>,
) -> Result<Report, Error> {
    physical.check(clock.now_ms()?)?;
    profile.check_live(clock.now_ms()?)?;
    let now=clock.now_ms()?;
    let plan=match (existing_link,saved_wire){
        (Some(link),Some(raw))=>host.thread_plan_resume(active.lease(),active.segment(),connection,link,raw,now)?,
        (_,None)=>host.thread_plan(active.lease(),active.segment(),connection,now)?,
        (None,Some(_))=>return Err(Error::Review),
    };
    // This check is mandatory even if a host overrides the default.
    match (existing_link,plan.review.resume.as_ref()){
        (Some(link),Some((id,raw))) if id==&link.protocol
            &&saved_wire.is_none_or(|saved|saved==raw)=>{},
        (None,None)=>{},
        _=>return Err(Error::Review),
    }
    profile.check_thread_plan(&plan.review)?;
    // Match the exact working directory used for the gated child. A
    // provider-reported cwd or caller-selected unrelated path cannot
    // substitute for the reviewed launch directory.
    if std::fs::canonicalize(&plan.review.cwd).map_err(|_|Error::Review)?!=workspace
        || std::fs::canonicalize(workspace).map_err(|_|Error::Review)?!=workspace {
        return Err(Error::Review);
    }
    let auto = matches!(&plan.mode, ThreadMode::Auto { .. });
    match plan.mode {
        ThreadMode::ReadOnly => { active.open_thread(plan.review, decoder, timeout, || stamp(clock)).await?; }
        ThreadMode::WorkspaceWrite(write) => {
            active.open_write_thread(plan.review, write, decoder, timeout, || stamp(clock)).await?;
        }
        ThreadMode::Auto { write, review } => {
            active.open_thread_auto(plan.review, write, review, decoder, timeout, || stamp(clock)).await?;
        }
    }
    wait_pending(active, host, decoder, clock, timeout).await?;
    if active.phase() != Some(codex::Phase::ThreadReady) { return Err(Error::Review); }
    let now = clock.now_ms()?;
    let (native, proof) = active.native_proof(now, decoder)?;
    // Commit the independently reviewed thread proof only once, after
    // the transport has correlated the actual response.
    host.persist_event(proof.clone()).map_err(|e|Error::Managed(e.into()))?;
    if !resumed {
        let link=match active.initial_projected_link(clock.now_ms()?,decoder)?{
            Some(link)=>link,
            None if native.as_str().starts_with("ct-")=>return Err(Error::Review),
            None=>host.native_link(active.segment(),active.lease(),&native,&proof,now)?,
        };
        if link.protocol != native { return Err(Error::Review); }
        active.bind_native(clock.now_ms()?, link, decoder)?;
    } else {
        // Mandatory bounded, revision-checked history pagination before
        // sending any new message on a restored provider thread.
        for _ in 0..=128 {
            if active.history_ready() { break; }
            if active.read_history_page(decoder, timeout, || stamp(clock)).await?.is_none() {
                break;
            }
            wait_pending(active, host, decoder, clock, timeout).await?;
        }
        if !active.history_ready() { return Err(Error::Review); }
        let history=active.history().ok_or(Error::Review)?;
        let expected=existing_link.ok_or(Error::Review)?;
        // For an ordinary projected conversation, compare the actual
        // provider messages with the transaction-checked local prefix.
        // Ownership was independently reviewed at admission and thread
        // bootstrap. Complex effect history still needs the inner host.
        let simple_verified=if saved_wire.is_some()
            && matches!(active.segment().thread.origin(),crate::ThreadOrigin::New){
            let prior=host.prior_transcript().ok_or(Error::Review)?;
            if !history.matches_transcript(prior){return Err(Error::Review);}
            history.simple_chat()
        }else{false};
        if !simple_verified{
            host.review_resumed_history(active.segment(),active.lease(),expected,history,clock.now_ms()?)?;
        }
        physical.check(clock.now_ms()?)?;
        profile.check_live(clock.now_ms()?)?;
    }

    if host.wants_quota() && active.segment().thread.binding().capabilities().rate_windows==ai_domain::Support::Supported {
        active.read_quota(decoder,timeout,||stamp(clock)).await?;
        wait_pending(active,host,decoder,clock,timeout).await?;
    }
    let mut last_usage=usage_view(active,clock.now_ms()?);
    host.publish_usage(&last_usage).map_err(|e|Error::Managed(e.into()))?;
    physical.check(clock.now_ms()?)?;
    profile.check_live(clock.now_ms()?)?;
    if auto { active.send_text_auto(text, decoder, timeout, || stamp(clock)).await?; }
    else { active.send_text(text, decoder, timeout, || stamp(clock)).await?; }
    loop {
        physical.check(clock.now_ms()?)?;
        if active.authentication_fault().is_some() { return Err(Error::Review); }
        if let Some(challenge) = active.approval().cloned() {
            let now = clock.now_ms()?;
            let budget = challenge.expires_ms().min(active.lease().deadline_ms)
                .checked_sub(now).filter(|n| *n > 0).ok_or(Error::Review)?;
            let answer = active.wait_brokered(tokio::time::timeout(
                std::time::Duration::from_millis(budget), host.approval(&challenge, now)))
                .await?.map_err(|_| Error::Review)??;
            // The decision may have taken time. Recheck the actual profile
            // and containment before sending any effectful approval.
            physical.check(clock.now_ms()?)?;
            profile.check_live(clock.now_ms()?)?;
            active.answer_approval(&challenge, answer.decision, &answer.policy, answer.grant,
                decoder, timeout, || stamp(clock)).await?;
            continue;
        }
        if let Some(outcome) = active.terminal() {
            if !active.pending() && !active.approvals_unresolved() {
                let _ = clean_outcome(outcome)?;
                profile.check_live(clock.now_ms()?)?;
                let UsageView{tokens:usage,quota}=usage_view(active,clock.now_ms()?);
                let context=active.completion_context()?;
                let fact=&context.fact;
                if fact.lease()!=active.lease()||fact.connection()!=connection||fact.thread()!=&native
                    ||fact.outcome()!=outcome||fact.observed_ms()>clock.now_ms()?{return Err(Error::Review);}
                let completion = host.completion_observed(&context,usage.as_ref(),clock.now_ms()?)?;
                context.check(&completion)?;
                if !completion.zero_additional_cost || !completion.effects_resolved
                    || !completion.permissions_resolved { return Err(Error::Review); }
                let tokens = completion.tokens;
                let responses = active.take_chat_messages()?;
                if responses.len()!=fact.assistant_items()
                    ||(outcome==codex::Outcome::Completed&&fact.user_items()!=1){
                    return Err(Error::Review);
                }
                // Bind the exact intended local publication to the existing
                // anchored checkpoint before closing the process. The F01
                // driver will independently recompute this after receipt.
                if native.as_str().starts_with("ct-")
                    &&matches!(active.segment().thread.origin(),crate::ThreadOrigin::New){
                    let prior=if resumed{host.prior_transcript().ok_or(Error::Review)?}
                        else{&[]};
                    let mut fingerprints=prior.to_vec();
                    fingerprints.push(wire_v2::history::message_fingerprint(false,text).map_err(|_|Error::Review)?);
                    for response in &responses{
                        fingerprints.push(wire_v2::history::message_fingerprint(true,response).map_err(|_|Error::Review)?);
                    }
                    active.bind_transcript(wire_v2::history::transcript_commitment(&fingerprints))?;
                }
                active.park(clock.now_ms()?, completion.observation, completion.checkpoint, decoder)?;
                let segment = active.segment().clone();
                physical.closing(clock.now_ms()?)?;
                let close = active.close_retained(|| stamp(clock)).await?;
                close.publication.map_err(|_| Error::Recovery)?;
                return Ok(Report { segment, outcome, tokens, usage, quota, responses });
            }
        }
        let updates = active.poll_chat(decoder, timeout, || stamp(clock), |e| host.persist_event(e)).await?;
        for update in &updates {
            host.publish_chat_update(update).map_err(|e| Error::Managed(e.into()))?;
        }
        let current=usage_view(active,clock.now_ms()?);
        if current!=last_usage{
            host.publish_usage(&current).map_err(|e|Error::Managed(e.into()))?;
            last_usage=current;
        }
    }
}

/// Receive the real broker-owned work item and drive its exact OS child
/// through startup, conversation, turn, checkpoint and verified retirement.
/// Every error leaves the broker hold for explicit reconciliation; no retry.
pub(crate) async fn execute<A, S, H>(
    work: CodexWork, request: Request, mut physical: session_monitor::Driver, pool: &mut Pool, book: &mut Book,
    journal: &mut Journal, store: &mut S, authority: &mut A, host: &mut H,
    startup_decoder: &mut startup::Decoder, decoder: &mut wire_v2::Decoder, clock: &impl Clock,
) -> Result<Report, Error>
where A: admission::Authority + journal_host::Authority + retirement::RetainedExitAuthority,
    S: AnchorStore, H: Host,
{
    check_request(&request)?;
    let (permit, text, publisher) = work.into_parts();
    if publisher.session() != session_digest(&request.connection, &request.selection) {
        return Err(Error::Review);
    }
    let account: AccountSnapshot = request.selection.snapshot.clone();
    let negotiated = request.negotiated.clone();
    let resume_link=request.existing_link.clone();
    let resume_native = resume_link.as_ref().map(|l| l.protocol.clone());
    let resumed = resume_native.is_some();
    let saved_wire=if let Some(link)=&request.existing_link{
        let head=journal.require_published(store).map_err(|_|Error::Recovery)?;
        match journal.projected_resume(head,&request.segment).map_err(|_|Error::Recovery)?{
            Some((saved,wire))=>{
                if saved.protocol!=link.protocol||saved.mapping!=link.mapping{return Err(Error::Review);}
                Some(wire)
            }
            None if link.protocol.as_str().starts_with("ct-")=>return Err(Error::Recovery),
            None=>None,
        }
    }else{None};
    let reservation = admission::reserve_brokered(pool, book, journal, store, authority,
        clock.now_ms()?, request.segment, request.selection, request.access, request.negotiated,
        request.resume, permit)?;
    let mut launch = host.prepare_launch(reservation.start(), clock.now_ms()?)?;
    let workspace=launch.prepared.cwd.clone();
    physical.launching(publisher.session(),launch.containment.witness()?,clock.now_ms()?)?;
    #[cfg(target_os = "linux")]
    let mut physical_profile = {
        if request.linux_startup.schema != launch.bootstrap.schema { return Err(Error::Review); }
        let witness = launch.containment.witness()?;
        super::linux_enrollment::LinuxRunProfile::new(&launch.prepared, reservation.selection(), &negotiated,
            request.linux_startup, witness, clock.now_ms()?)?
    };
    #[cfg(windows)]
    let mut physical_profile = {
        if request.windows_startup.schema != launch.bootstrap.schema { return Err(Error::Review); }
        let witness = launch.containment.witness()?;
        super::windows_enrollment::WindowsRunProfile::new(&launch.prepared, reservation.selection(), &negotiated,
            request.windows_startup, witness, clock.now_ms()?)?
    };
    #[cfg(target_os = "linux")]
    let mut starting = reservation.launch_with_cgroup(pool, launch.prepared, launch.review,
        journal, store, authority, launch.containment, || stamp(clock))?;
    #[cfg(windows)]
    let mut starting = reservation.launch_with_job(pool, launch.prepared, launch.review,
        journal, store, authority, launch.containment, || stamp(clock))?;
    let bootstrap_host = &mut physical_profile;
    let boot = starting.bootstrap(pool, journal, store, authority, launch.bootstrap,
        request.connection.clone(), resume_native, startup_decoder, bootstrap_host,
        launch.observation, request.timeout_ms, || stamp(clock)).await;
    let boot = boot.and_then(|value| {
        physical_profile.check_live(stamp(clock)).map_err(admission::Failure::from)?;
        physical.active(stamp(clock)).map_err(admission::Failure::from)?;
        Ok(value)
    });
    let (lease, session) = match boot {
        Ok(value) => value,
        Err(error) => {
            let mut retiring = starting.into_retirement();
            let _ = retiring.stop(pool, || stamp(clock), |s, d, n| host.review_exit(s, d, n)).await;
            return Err(error.into());
        }
    };
    let ready = match starting.ready_owned(pool, lease, session) {
        Ok(ready) => ready,
        Err((starting, error)) => {
            let mut retiring = starting.into_retirement();
            let _ = retiring.stop(pool, || stamp(clock), |s, d, n| host.review_exit(s, d, n)).await;
            return Err(error.into());
        }
    };
    let mut active = managed::ActiveRun::attach(ready, pool, book, journal, store, authority,
        account, negotiated, request.existing_link.as_ref(), clock.now_ms()?, request.frame_limit)
        .map_err(|rejected| Error::Managed(rejected.error))?;
    if request.capture_response { active.enable_chat_capture()?; }
    let report = match drive_active(&mut active, host, decoder, clock, &request.connection,
        resumed, &text, request.timeout_ms, &mut physical, &mut physical_profile,&workspace,saved_wire.as_deref(),resume_link.as_ref()).await {
        Ok(report) => report,
        Err(error) => {
            let _ = active.stop(|| stamp(clock), |s, d, n| host.review_exit(s, d, n)).await;
            return Err(error);
        }
    };
    if active.status() != managed::OwnerStatus::Closed { return Err(Error::Recovery); }
    physical_profile.check_closed(clock.now_ms()?)?;
    physical.closed(clock.now_ms()?)?;
    let terminal = native_adapter::Terminal {
        outcome: clean_outcome(report.outcome)?, session: publisher.session(),
        request_sha256: publisher.request_digest(), tokens: Some(report.tokens),
        zero_additional_cost: true, effects_resolved: true,
        permissions_resolved: true, terminal_event_verified: true,
    };
    publisher.publish(terminal)?;
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unknown_outcome_never_becomes_a_clean_terminal() {
        assert_eq!(clean_outcome(codex::Outcome::Unknown), Err(Error::Recovery));
        assert_eq!(clean_outcome(codex::Outcome::Completed), Ok(credential_broker::Outcome::Completed));
        assert_eq!(clean_outcome(codex::Outcome::Interrupted), Ok(credential_broker::Outcome::CancelledClean));
    }
}
