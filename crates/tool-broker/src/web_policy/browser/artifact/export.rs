//! Exact one-file export intent. No disk write, download, ZIP, shell,
//! overwrite or cloud publication. Host owns destination and CAS checks.
use super::{Error, Hash, Kind, MAX_FILE, field, hash, id, valid};
use crate::{Action, Approval, Decision, Policy, Request, Scope};
use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
static NEXT: AtomicU64 = AtomicU64::new(1);
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub scope: Scope,
    pub artifact: String,
    pub revision: Hash,
    pub policy_revision: Hash,
    pub kind: Kind,
    pub source: Hash,
    pub bytes: u64,
    /// Host-chosen opaque exact destination (not model path).
    pub destination: Hash,
    pub evidence: Hash,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub review: Review,
    pub request: Request,
    pub instance: u64,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dispatch {
    pub intent: Intent,
    pub expires_ms: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Reviewed,
    Dispatched,
    Completed,
    Unknown,
    Reconciled,
    Rejected,
}
pub struct Gate {
    intent: Intent,
    phase: State,
    dispatch: Option<Dispatch>,
    now: u64,
}
impl Gate {
    pub fn new(now: u64, r: Review) -> Result<Self, Error> {
        if r.scope.conversation.is_none()
            || !id(&r.artifact)
            || r.bytes == 0
            || r.bytes > MAX_FILE as u64
            || ![
                r.revision,
                r.policy_revision,
                r.source,
                r.destination,
                r.evidence,
            ]
            .into_iter()
            .all(valid)
            || r.expires_ms <= now
            || r.expires_ms - now > 60_000
        {
            return Err(Error::Invalid);
        }
        let instance = NEXT
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |x| x.checked_add(1))
            .map_err(|_| Error::Limit)?;
        let mut h = Sha256::new();
        field(&mut h, b"artifact-export-new-file-v1");
        field(&mut h, &instance.to_be_bytes());
        field(&mut h, r.scope.owner.as_str().as_bytes());
        field(&mut h, r.scope.workspace.as_str().as_bytes());
        field(
            &mut h,
            r.scope
                .project
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(
            &mut h,
            r.scope
                .conversation
                .as_ref()
                .map_or("", |x| x.as_str())
                .as_bytes(),
        );
        field(&mut h, r.artifact.as_bytes());
        field(&mut h, &[r.kind.tag()]);
        for b in [
            r.revision,
            r.policy_revision,
            r.source,
            r.destination,
            r.evidence,
        ] {
            field(&mut h, &b);
        }
        field(&mut h, &r.bytes.to_be_bytes());
        field(&mut h, &r.expires_ms.to_be_bytes());
        let request = Request {
            scope: r.scope.clone(),
            action: Action::Write,
            fingerprint: h.finalize().into(),
        };
        Ok(Self {
            intent: Intent {
                review: r,
                request,
                instance,
            },
            phase: State::Reviewed,
            dispatch: None,
            now,
        })
    }
    pub fn intent(&self) -> &Intent {
        &self.intent
    }
    pub fn state(&self) -> State {
        self.phase
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.now {
            return Err(Error::Clock);
        }
        self.now = now;
        Ok(())
    }
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the observed source, destination and policy inputs explicit at the authorization boundary"
    )]
    pub fn authorize(
        &mut self,
        now: u64,
        i: &Intent,
        p: &Policy,
        approval: Approval,
        policy_revision: Hash,
        source_bytes: &[u8],
        destination_absent: bool,
    ) -> Result<Dispatch, Error> {
        self.clock(now)?;
        if self.phase != State::Reviewed || i != &self.intent {
            return Err(Error::Stale);
        }
        self.phase = State::Rejected;
        if now >= i.review.expires_ms
            || policy_revision != i.review.policy_revision
            || !destination_absent
            || source_bytes.len() as u64 != i.review.bytes
            || hash(source_bytes) != i.review.source
            || p.decide(&i.request) != Decision::Ask
        {
            return Err(Error::Denied);
        }
        let expires_ms = approval.expires_ms.min(i.review.expires_ms);
        let token = p
            .authorize(&i.request, Some(approval), now)
            .map_err(|_| Error::Denied)?;
        if !token.matches(&i.request, now) {
            return Err(Error::Denied);
        }
        let d = Dispatch {
            intent: i.clone(),
            expires_ms,
        };
        self.dispatch = Some(d.clone());
        self.phase = State::Dispatched;
        Ok(d)
    }
    pub fn revalidate(
        &mut self,
        now: u64,
        d: &Dispatch,
        p: &Policy,
        policy_revision: Hash,
    ) -> Result<(), Error> {
        self.clock(now)?;
        if self.phase != State::Dispatched || self.dispatch.as_ref() != Some(d) {
            return Err(Error::Stale);
        }
        if now >= d.expires_ms
            || policy_revision != d.intent.review.policy_revision
            || p.decide(&d.intent.request) != Decision::Ask
        {
            self.phase = State::Unknown;
            return Err(Error::Denied);
        }
        Ok(())
    }
    /// Trusted receipt of create-new (never overwrite), exact bytes and
    /// cleanup. Host must enforce destination, OS containment and atomicity.
    #[expect(
        clippy::too_many_arguments,
        reason = "Keep the independently verified destination, digest and evidence explicit in the receipt API"
    )]
    pub fn finish(
        &mut self,
        now: u64,
        d: &Dispatch,
        p: &Policy,
        policy_revision: Hash,
        destination: Hash,
        digest: Hash,
        evidence: Hash,
        created_new_and_verified: bool,
    ) -> Result<(), Error> {
        self.revalidate(now, d, p, policy_revision)?;
        if destination != d.intent.review.destination
            || digest != d.intent.review.source
            || !valid(evidence)
            || evidence == d.intent.review.evidence
            || !created_new_and_verified
        {
            self.phase = State::Unknown;
            return Err(Error::Evidence);
        }
        self.phase = State::Completed;
        Ok(())
    }
    pub fn interrupt(&mut self, d: &Dispatch) -> Result<(), Error> {
        if self.phase != State::Dispatched || self.dispatch.as_ref() != Some(d) {
            return Err(Error::Stale);
        }
        self.phase = State::Unknown;
        Ok(())
    }
    pub fn reconcile(
        &mut self,
        d: &Dispatch,
        evidence: Hash,
        confirmed: bool,
        effects_resolved: bool,
    ) -> Result<(), Error> {
        if self.phase != State::Unknown || self.dispatch.as_ref() != Some(d) {
            return Err(Error::Stale);
        }
        if !confirmed
            || !effects_resolved
            || !valid(evidence)
            || evidence == d.intent.review.evidence
        {
            return Err(Error::Evidence);
        }
        self.phase = State::Reconciled;
        Ok(())
    }
}
