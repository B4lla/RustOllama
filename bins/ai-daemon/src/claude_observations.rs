//! Read-only native human observations; never a CLI/SDK invocation or
//! provider permission. Unknown is not zero. No raw UI text is retained.
use ai_domain::{EvidenceId, SessionId};
use ai_provider_gateway::claude::manual::{
    AttemptId,
    authorization::{AccountObservation, Pin},
    capability_policy::{self as cap, Feature, NativeObservation},
};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Unavailable,
    /// An independent local reviewer withdrew the prior observation.
    /// Unlike temporary absence this explicitly retires cached telemetry.
    Withdrawn,
    Identity,
    Expired,
    Invalid,
    Capability(cap::Error),
}
pub struct Request<'a> {
    pub session: &'a SessionId,
    pub pin: &'a Pin,
    pub attempt: Option<&'a AttemptId>,
}
/// Only a trusted local observer implementing official native account/UI
/// review may supply these fields. No raw terminal strings or JSON decoder.
pub trait Observer {
    fn current(&mut self, request: &Request<'_>) -> Result<Batch, Error>;
    /// Optional nonblocking fence for cached data during a local review.
    /// No new observation is consumed by this check.
    fn invalidated(&self)->bool{false}
}
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum WindowKind {
    Session,
    Weekly,
    ModelSpecific,
    Other,
}
#[derive(Clone)]
pub struct Window {
    pub kind: WindowKind,
    /// Reported percentage in basis points; may exceed 100%.
    pub used_basis_points: Option<u32>,
    pub reset_unix_ms: Option<u64>,
}
#[derive(Clone)]
pub struct Context {
    pub attempt: AttemptId,
    pub used_tokens: Option<u64>,
    pub max_tokens: Option<u64>,
}
#[derive(Clone)]
pub struct Batch {
    pub session: SessionId,
    pub login: AccountObservation,
    pub evidence: EvidenceId,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub capabilities: Vec<NativeObservation>,
    pub windows: Vec<Window>,
    pub context: Option<Context>,
}

/// Bounded, single-session handoff from the trusted local native reviewer.
/// No IPC input, terminal scraping or provider commands. A new review replaces
/// the previous one; account/attempt mismatches discard it rather than replay.
#[derive(Default)]
pub struct ReviewedObserver {
    pending: Option<(Batch, Option<AttemptId>)>,
}
impl ReviewedObserver {
    pub fn replace(&mut self, request: &Request<'_>, batch: Batch, now: u64) -> Result<(), Error> {
        self.pending = None;
        project(request, batch.clone(), now)?;
        self.pending = Some((batch, request.attempt.cloned()));
        Ok(())
    }
    pub fn clear(&mut self) {
        self.pending = None;
    }
}
impl Observer for ReviewedObserver {
    fn current(&mut self, request: &Request<'_>) -> Result<Batch, Error> {
        let (batch, attempt) = self.pending.take().ok_or(Error::Unavailable)?;
        if &batch.session != request.session
            || attempt.as_ref() != request.attempt
            || batch
                .context
                .as_ref()
                .is_some_and(|c| request.attempt != Some(&c.attempt))
        {
            return Err(Error::Identity);
        }
        Ok(batch)
    }
}

/// One-slot, in-process handoff for an independently reviewed native
/// surface. It is not IPC, a terminal parser, a login source or an RPC.
/// Producer and receiver are deliberately not Clone. No queue of stale
/// samples can accumulate while a native owner is busy.
enum FeedItem{Empty,Reviewed(Batch,Option<AttemptId>),Withdrawn}
struct FeedSlot{
    item:FeedItem,
    high_water:Option<u64>,
    last_evidence:Option<EvidenceId>,
    // Latest attempt independently observed by the receiving owner.
    attempt:Option<AttemptId>,
}
pub struct ReviewPublisher{
    session:SessionId,
    pin:Pin,
    slot:std::sync::Arc<std::sync::Mutex<FeedSlot>>,
}
pub struct ReviewFeed{
    session:SessionId,
    proof:[u8;32],
    slot:std::sync::Arc<std::sync::Mutex<FeedSlot>>,
    disconnected_seen:bool,
}
/// Only a registered daemon owner may issue a feed bound to its own pin.
pub(crate) fn review_feed(session:&SessionId,pin:&Pin,attempt:Option<AttemptId>)->Result<(ReviewPublisher,ReviewFeed),Error>{
    let proof=pin.native_account_proof().map_err(|_|Error::Identity)?;
    let slot=std::sync::Arc::new(std::sync::Mutex::new(FeedSlot{
        item:FeedItem::Empty,high_water:None,last_evidence:None,attempt,
    }));
    Ok((ReviewPublisher{session:session.clone(),pin:pin.clone(),slot:slot.clone()},
        ReviewFeed{session:session.clone(),proof,slot,disconnected_seen:false}))
}
/// Read-only address for the trusted reviewer; not a native identity
/// proof or permission to inspect any other session or process.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ReviewTarget{
    pub session:SessionId,
    pub conversation:ai_domain::ConversationId,
    pub account:String,
    pub release:String,
    pub attempt:Option<AttemptId>,
}
impl ReviewPublisher{
    pub fn target(&self)->Result<ReviewTarget,Error>{
        if std::sync::Arc::strong_count(&self.slot)==1{return Err(Error::Withdrawn);}
        let slot=self.slot.try_lock().map_err(|_|Error::Unavailable)?;
        let verified=self.pin.verified();
        Ok(ReviewTarget{session:self.session.clone(),conversation:verified.account.scope.conversation.clone(),
            account:verified.account.key.account.as_str().into(),release:verified.target.release().into(),
            attempt:slot.attempt.clone()})
    }
    /// Submit only after fresh human/native review. The owning service
    /// independently verifies the attempt, current pin and clock again.
    /// A failed replacement retires the prior observation, not the owner.
    pub fn replace(&mut self,batch:Batch,attempt:Option<AttemptId>,now:u64)->Result<(),Error>{
        let mut slot=self.slot.try_lock().map_err(|_|Error::Unavailable)?;
        slot.item=FeedItem::Withdrawn;
        if attempt!=slot.attempt||batch.capabilities.len()>Feature::ALL.len()||batch.windows.len()>4{
            return Err(Error::Identity);
        }
        if slot.high_water.is_some_and(|t|batch.observed_ms<=t)
            ||slot.last_evidence.as_ref()==Some(&batch.evidence){
            return Err(Error::Invalid);
        }
        let request=Request{session:&self.session,pin:&self.pin,attempt:attempt.as_ref()};
        project(&request,batch.clone(),now)?;
        slot.high_water=Some(batch.observed_ms);
        slot.last_evidence=Some(batch.evidence.clone());
        slot.item=FeedItem::Reviewed(batch,attempt);
        Ok(())
    }
    /// Explicit invalidation is delivered once even without a replacement.
    pub fn withdraw(&mut self)->Result<(),Error>{
        self.slot.try_lock().map_err(|_|Error::Unavailable)?.item=FeedItem::Withdrawn;
        Ok(())
    }
}
impl Observer for ReviewFeed{
    fn invalidated(&self)->bool{
        if self.disconnected_seen{return false;}
        if std::sync::Arc::strong_count(&self.slot)==1{return true;}
        match self.slot.try_lock(){
            Ok(slot)=>matches!(&slot.item,FeedItem::Withdrawn),
            Err(std::sync::TryLockError::Poisoned(_))=>true,
            Err(std::sync::TryLockError::WouldBlock)=>false,
        }
    }
    fn current(&mut self,request:&Request<'_>)->Result<Batch,Error>{
        if request.session!=&self.session
            ||request.pin.native_account_proof().map_err(|_|Error::Identity)?!=self.proof{
            return Err(Error::Identity);
        }
        // Invalidate once, then return ordinary absence. Loss of an
        // optional observer must not prevent a later explicit native stop.
        if self.disconnected_seen{return Err(Error::Unavailable);}
        if std::sync::Arc::strong_count(&self.slot)==1{
            self.disconnected_seen=true;return Err(Error::Withdrawn);
        }
        let mut slot=match self.slot.try_lock(){
            Ok(slot)=>slot,
            Err(std::sync::TryLockError::WouldBlock)=>return Err(Error::Unavailable),
            Err(std::sync::TryLockError::Poisoned(_))=>{
                self.disconnected_seen=true;return Err(Error::Withdrawn);
            }
        };
        let changed=slot.attempt.as_ref()!=request.attempt;
        slot.attempt=request.attempt.cloned();
        match std::mem::replace(&mut slot.item,FeedItem::Empty){
            FeedItem::Empty if changed=>Err(Error::Withdrawn),
            FeedItem::Empty=>Err(Error::Unavailable),
            FeedItem::Withdrawn=>Err(Error::Withdrawn),
            FeedItem::Reviewed(batch,attempt)=>{
                if batch.session!=self.session||attempt.as_ref()!=request.attempt{
                    return Err(Error::Withdrawn);
                }
                Ok(batch)
            }
        }
    }
}

#[derive(Debug, Serialize)]
pub struct CapabilityView {
    pub feature: &'static str,
    pub availability: &'static str,
    pub automation: bool,
    pub measured_telemetry: bool,
}
#[derive(Debug, Serialize)]
pub struct WindowView {
    pub kind: &'static str,
    pub used_basis_points: Option<u32>,
    pub reset_unix_ms: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct ContextView {
    pub used_tokens: Option<u64>,
    pub max_tokens: Option<u64>,
}
#[derive(Debug, Serialize)]
pub struct View {
    pub account: String,
    pub session: String,
    pub release: String,
    pub observed_ms: u64,
    pub expires_ms: u64,
    pub provenance: &'static str,
    pub capabilities: Vec<CapabilityView>,
    pub windows: Vec<WindowView>,
    pub context: Option<ContextView>,
    pub run_input_tokens: Option<u64>,
    pub run_output_tokens: Option<u64>,
    pub billed_tokens: Option<u64>,
}
fn feature(f: Feature) -> &'static str {
    use Feature::*;
    match f {
        InteractiveCli => "interactive_cli",
        Model => "model",
        Effort => "effort",
        Mcp => "mcp",
        Hooks => "hooks",
        Plugins => "plugins",
        Skills => "skills",
        Subagents => "subagents",
        NativePermissions => "native_permissions",
        Context => "context",
        Compact => "compact",
        Usage => "usage",
        SubscriptionLimits => "subscription_limits",
        Resume => "resume",
        StructuredEvents => "structured_events",
        Cancel => "cancel",
    }
}
fn window(w: WindowKind) -> &'static str {
    match w {
        WindowKind::Session => "session",
        WindowKind::Weekly => "weekly",
        WindowKind::ModelSpecific => "model_specific",
        WindowKind::Other => "other",
    }
}
fn available(a: cap::Availability) -> &'static str {
    match a {
        cap::Availability::Unknown => "unknown",
        cap::Availability::NativeHumanOnly => "native_human_only",
        cap::Availability::ProviderUnsupported => "unsupported",
        cap::Availability::BlockedByPolicy => "blocked",
    }
}
fn valid_time(observed: u64, expires: u64, now: u64, limit: u64) -> bool {
    observed <= now && now < expires && expires <= limit && expires - observed <= 120_000
}
pub(crate) fn project(request: &Request<'_>, batch: Batch, now: u64) -> Result<View, Error> {
    request
        .pin
        .matches(&batch.login, now)
        .map_err(|_| Error::Identity)?;
    if &batch.session != request.session || !request.pin.distinct_evidence(&batch.evidence) {
        return Err(Error::Identity);
    }
    let verified = request.pin.verified();
    if batch.observed_ms < batch.login.observed_at_ms
        || !valid_time(
            batch.observed_ms,
            batch.expires_ms,
            now,
            request
                .pin
                .expires_ms()
                .min(verified.valid_until_ms)
                .min(batch.login.valid_until_ms),
        )
    {
        return Err(Error::Expired);
    }
    if batch.capabilities.len() > Feature::ALL.len() || batch.windows.len() > 4 {
        return Err(Error::Invalid);
    }
    let mut caps = cap::Catalog::new(verified.clone(), now).map_err(Error::Capability)?;
    let mut seen = Vec::new();
    let mut evidence = Vec::new();
    let mut expires = batch.expires_ms;
    for observation in batch.capabilities {
        if seen.contains(&observation.feature)
            || observation.evidence == batch.evidence
            || !request.pin.distinct_evidence(&observation.evidence)
            || evidence.contains(&observation.evidence)
            || observation.observed_at_ms > batch.observed_ms
            || observation.observed_at_ms < batch.login.observed_at_ms
            || observation.valid_until_ms > batch.expires_ms
        {
            return Err(Error::Invalid);
        }
        seen.push(observation.feature);
        evidence.push(observation.evidence.clone());
        expires = expires.min(observation.valid_until_ms);
        caps.record(observation, now).map_err(Error::Capability)?;
    }
    let capabilities = caps
        .rows(cap::Route::OfficialInteractiveCli, now)
        .into_iter()
        .map(|r| CapabilityView {
            feature: feature(r.feature),
            availability: available(r.availability),
            automation: r.rustollama_automation,
            measured_telemetry: r.measured_telemetry,
        })
        .collect();
    let mut windows = Vec::new();
    let mut kinds = Vec::new();
    for w in batch.windows {
        if kinds.contains(&w.kind)
            || w.used_basis_points.is_some_and(|p| p > 1_000_000)
            || w.reset_unix_ms == Some(0)
            || (w.used_basis_points.is_none() && w.reset_unix_ms.is_none())
        {
            return Err(Error::Invalid);
        }
        kinds.push(w.kind);
        windows.push(WindowView {
            kind: window(w.kind),
            used_basis_points: w.used_basis_points,
            reset_unix_ms: w.reset_unix_ms,
        });
    }
    let context = match batch.context {
        None => None,
        Some(c) => {
            if request.attempt != Some(&c.attempt)
                || c.max_tokens == Some(0)
                || c.used_tokens
                    .zip(c.max_tokens)
                    .is_some_and(|(used, max)| used > max)
                || (c.used_tokens.is_none() && c.max_tokens.is_none())
            {
                return Err(Error::Invalid);
            }
            Some(ContextView {
                used_tokens: c.used_tokens,
                max_tokens: c.max_tokens,
            })
        }
    };
    Ok(View {
        account: verified.account.key.account.as_str().into(),
        session: request.session.as_str().into(),
        release: verified.target.release().into(),
        observed_ms: batch.observed_ms,
        expires_ms: expires,
        provenance: "reviewed_native_observation",
        capabilities,
        windows,
        context,
        run_input_tokens: None,
        run_output_tokens: None,
        billed_tokens: None,
    })
}
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_domain::{ConversationId, OwnerId, ProjectId, Support, WorkspaceId};
    use ai_provider_gateway::claude::manual::{
        Target, Verified,
        authorization::{Charge, NativeLogin},
    };
    use ai_provider_gateway::{
        AccountId, AccountKey, AccountSnapshot, AccountState, Billing, ProviderId, Scope,
    };
    use std::path::PathBuf;
    fn ev(s: &str) -> EvidenceId {
        EvidenceId::parse(s).unwrap()
    }
    fn login() -> AccountObservation {
        let owner = OwnerId::parse("owner").unwrap();
        let base = PathBuf::from("/fixture");
        let v = Verified {
            target: Target::new(
                base.join("claude"),
                base.join("project"),
                "fixture".into(),
                [1; 32],
                [2; 32],
            )
            .unwrap(),
            account: AccountSnapshot {
                key: AccountKey {
                    owner: owner.clone(),
                    provider: ProviderId::parse("claude").unwrap(),
                    account: AccountId::parse("account").unwrap(),
                },
                scope: Scope {
                    owner,
                    workspace: WorkspaceId::parse("workspace").unwrap(),
                    project: Some(ProjectId::parse("project").unwrap()),
                    conversation: ConversationId::parse("chat").unwrap(),
                },
                billing: Billing::Subscription,
                state: AccountState::Active,
                valid_until_ms: 100,
            },
            official_binary: ev("binary"),
            permitted_interactive_use: ev("terms"),
            subscription_no_extra_charge: ev("billing"),
            effective_config_review: ev("config"),
            workspace_review: ev("workspace"),
            observed_at_ms: 1,
            valid_until_ms: 80,
        };
        AccountObservation {
            verified: v,
            generation: 1,
            login_binding: ev("login"),
            isolation_evidence: ev("isolation"),
            login: NativeLogin::OfficialIsolated,
            charge: Charge::VerifiedNoExtraCharge,
            observed_at_ms: 1,
            valid_until_ms: 80,
        }
    }
    fn batch(login: AccountObservation, session: &SessionId, attempt: &AttemptId) -> Batch {
        let v = &login.verified;
        let capabilities = vec![NativeObservation {
            account: v.account.key.clone(),
            scope: v.account.scope.clone(),
            release: v.target.release().into(),
            feature: Feature::Context,
            support: Support::Supported,
            evidence: ev("cap"),
            observed_at_ms: 3,
            valid_until_ms: 20,
        }];
        Batch {
            session: session.clone(),
            login,
            evidence: ev("batch"),
            observed_ms: 4,
            expires_ms: 30,
            capabilities,
            windows: vec![Window {
                kind: WindowKind::Weekly,
                used_basis_points: Some(0),
                reset_unix_ms: None,
            }],
            context: Some(Context {
                attempt: attempt.clone(),
                used_tokens: None,
                max_tokens: Some(1000),
            }),
        }
    }
    #[test]
    fn native_projection_preserves_unknown_and_earliest_expiry() {
        let login = login();
        let pin = Pin::new(login.clone(), 2).unwrap();
        let session = SessionId::parse("s").unwrap();
        let attempt = AttemptId::parse("a").unwrap();
        let req = Request {
            session: &session,
            pin: &pin,
            attempt: Some(&attempt),
        };
        let view = project(&req, batch(login, &session, &attempt), 5).unwrap();
        assert_eq!(view.expires_ms, 20);
        assert_eq!(view.windows[0].used_basis_points, Some(0));
        assert_eq!(view.context.unwrap().used_tokens, None);
        assert!(
            view.capabilities
                .iter()
                .all(|c| !c.automation && !c.measured_telemetry)
        );
        assert!(
            view.capabilities
                .iter()
                .any(|c| c.feature == "context" && c.availability == "native_human_only")
        );
        assert!(
            view.capabilities
                .iter()
                .any(|c| c.feature == "structured_events" && c.availability == "blocked")
        );
        assert_eq!(view.billed_tokens, None);
    }
    #[test]
    fn rejects_other_attempt_account_and_invalid_context() {
        let login = login();
        let pin = Pin::new(login.clone(), 2).unwrap();
        let session = SessionId::parse("s").unwrap();
        let attempt = AttemptId::parse("a").unwrap();
        let other = AttemptId::parse("b").unwrap();
        let req = Request {
            session: &session,
            pin: &pin,
            attempt: Some(&attempt),
        };
        assert!(matches!(
            project(&req, batch(login.clone(), &session, &other), 5),
            Err(Error::Invalid)
        ));
        let mut b = batch(login.clone(), &session, &attempt);
        b.login.generation = 2;
        assert!(matches!(project(&req, b, 5), Err(Error::Identity)));
        let mut b = batch(login.clone(), &session, &attempt);
        b.context.as_mut().unwrap().used_tokens = Some(1001);
        assert!(matches!(project(&req, b, 5), Err(Error::Invalid)));
        let mut b = batch(login, &session, &attempt);
        b.windows.push(Window {
            kind: WindowKind::Weekly,
            used_basis_points: Some(5),
            reset_unix_ms: None,
        });
        assert!(matches!(project(&req, b, 5), Err(Error::Invalid)));
    }
    #[test]
    fn reviewed_handoff_is_single_use_and_replacement_fails_closed() {
        let login = login();
        let pin = Pin::new(login.clone(), 2).unwrap();
        let session = SessionId::parse("s").unwrap();
        let attempt = AttemptId::parse("a").unwrap();
        let req = Request {
            session: &session,
            pin: &pin,
            attempt: Some(&attempt),
        };
        let mut source = ReviewedObserver::default();
        source
            .replace(&req, batch(login.clone(), &session, &attempt), 5)
            .unwrap();
        assert!(source.current(&req).is_ok());
        assert!(matches!(source.current(&req), Err(Error::Unavailable)));
        source
            .replace(&req, batch(login.clone(), &session, &attempt), 5)
            .unwrap();
        assert!(
            source
                .replace(&req, batch(login, &session, &attempt), 30)
                .is_err()
        );
        assert!(matches!(source.current(&req), Err(Error::Unavailable)));
    }
    #[test]
    fn context_free_review_cannot_cross_attempt_change() {
        let login = login();
        let pin = Pin::new(login.clone(), 2).unwrap();
        let session = SessionId::parse("s").unwrap();
        let attempt = AttemptId::parse("a").unwrap();
        let req = Request {
            session: &session,
            pin: &pin,
            attempt: Some(&attempt),
        };
        let mut b = batch(login, &session, &attempt);
        b.context = None;
        let mut source = ReviewedObserver::default();
        source.replace(&req, b, 5).unwrap();
        let changed = Request {
            session: &session,
            pin: &pin,
            attempt: None,
        };
        assert!(matches!(source.current(&changed), Err(Error::Identity)));
        assert!(matches!(source.current(&req), Err(Error::Unavailable)));
    }
    #[test]
    fn batch_cannot_outlive_login_or_contain_future_capability() {
        let login = login();
        let pin = Pin::new(login.clone(), 2).unwrap();
        let session = SessionId::parse("s").unwrap();
        let attempt = AttemptId::parse("a").unwrap();
        let req = Request {
            session: &session,
            pin: &pin,
            attempt: Some(&attempt),
        };
        let mut b = batch(login.clone(), &session, &attempt);
        b.capabilities[0].observed_at_ms = 5;
        assert!(matches!(project(&req, b, 5), Err(Error::Invalid)));
        let mut b = batch(login, &session, &attempt);
        b.expires_ms = 81;
        assert!(matches!(project(&req, b, 5), Err(Error::Expired)));
    }
    #[test]
    fn managed_feed_is_bounded_single_use_and_retires_stale_samples(){
        let login=login();
        let pin=Pin::new(login.clone(),2).unwrap();
        let session=SessionId::parse("s").unwrap();
        let attempt=AttemptId::parse("a").unwrap();
        let req=Request{session:&session,pin:&pin,attempt:Some(&attempt)};
        let (mut publisher,mut feed)=review_feed(&session,&pin,Some(attempt.clone())).unwrap();
        assert_eq!(publisher.target().unwrap().conversation.as_str(),"chat");
        assert_eq!(publisher.target().unwrap().attempt.as_ref(),Some(&attempt));
        publisher.replace(batch(login.clone(),&session,&attempt),Some(attempt.clone()),5).unwrap();
        assert!(feed.current(&req).is_ok());
        assert!(matches!(feed.current(&req),Err(Error::Unavailable)));
        assert!(publisher.replace(batch(login.clone(),&session,&attempt),Some(attempt.clone()),5).is_err());
        assert!(matches!(feed.current(&req),Err(Error::Withdrawn)));
        let mut next=batch(login.clone(),&session,&attempt);
        next.observed_ms=6;next.evidence=ev("next");
        publisher.replace(next,Some(attempt.clone()),6).unwrap();
        let other=AttemptId::parse("b").unwrap();
        let wrong=Request{session:&session,pin:&pin,attempt:Some(&other)};
        assert!(matches!(feed.current(&wrong),Err(Error::Withdrawn)));
        assert_eq!(publisher.target().unwrap().attempt.as_ref(),Some(&other));
        assert!(matches!(feed.current(&req),Err(Error::Withdrawn)));
        assert!(matches!(feed.current(&req),Err(Error::Unavailable)));
        let mut next=batch(login,&session,&attempt);
        next.observed_ms=7;next.evidence=ev("third");
        publisher.replace(next,Some(attempt.clone()),7).unwrap();
        publisher.withdraw().unwrap();
        assert!(feed.invalidated());
        assert!(matches!(feed.current(&req),Err(Error::Withdrawn)));
        assert!(!feed.invalidated());
        drop(publisher);
        assert!(feed.invalidated());
        assert!(matches!(feed.current(&req),Err(Error::Withdrawn)));
        assert!(!feed.invalidated());
        assert!(matches!(feed.current(&req),Err(Error::Unavailable)));
    }
    #[test]
    fn observations_are_bounded_and_expire() {
        assert!(valid_time(10, 20, 10, 20));
        assert!(!valid_time(10, 20, 20, 20));
        assert!(!valid_time(11, 20, 10, 20));
        assert!(!valid_time(10, 21, 15, 20));
        assert!(!valid_time(0, 120_001, 10, 120_001));
    }
}
