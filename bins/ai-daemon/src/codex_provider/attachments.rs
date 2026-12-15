//! Canonical saved prompt + explicitly reviewed F09 text derivatives.
//! The principal supplies actual attachment grants and holds their registry
//! and policy. This is not a file picker, decoder or network ACL authority.
use super::*;
use ai_context_engine::{
    attachment_context::Prepared,
    attachment_export::{
        Destination,
        codex::{Attachment, CodexPlan, Error as ExportError},
    },
    attachment_lifecycle::Registry,
};
use ai_domain::JobId;
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_runtime as wire,
};
use ai_tool_broker::Policy;

/// Single-use plan; never serialize the text, raw paths or grants to IPC.
pub struct SavedAttachments<'a> {
    prompt: SavedPrompt,
    attachments: CodexPlan<'a>,
    // Exact ordered provenance captured from the same reviewed F09 objects.
    // Local terminal only: never serialize source labels or hashes to IPC.
    source_review: String,
    digest: [u8; 32],
    expires_ms: u64,
}
impl SavedAttachments<'_> {
    pub fn preview(&self) -> &str {
        self.attachments.preview()
    }
    pub fn destination(&self) -> &Destination {
        self.attachments.destination()
    }
    pub fn message_id(&self) -> &MessageId {
        self.prompt.message_id()
    }
    pub fn message_sequence(&self) -> u64 {
        self.prompt.sequence()
    }
    pub fn digest(&self) -> [u8; 32] {
        self.digest
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
    pub(super) fn expected(&self) -> &ExpectedBinding {
        &self.prompt.expected
    }
}
/// Freeze the complete ordered outgoing payload, not just filenames or
/// content labels. The saved message is read from the canonical chat.
#[allow(clippy::too_many_arguments)]
pub async fn prepare<'a, A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    expected: &ExpectedBinding,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    id: &MessageId,
    sequence: u64,
    attachments: &[Attachment<'a, '_>],
    registry: &Registry,
    resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, ExportError>,
    check_read: impl FnMut(&TextRoute, &Prepared<'_>) -> Result<bool, ExportError>,
    nonce: [u8; 32],
    intent_expires: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<SavedAttachments<'a>, Error> {
    let prompt = prepare_saved_prompt_until(
        db,
        uid,
        expected,
        run,
        decoder,
        id,
        sequence,
        nonce,
        intent_expires,
        &mut clock,
    )
    .await?;
    let now = clock();
    if now >= prompt.expires_ms {
        return Err(Error::Binding);
    }
    let plan = CodexPlan::prepare(
        run,
        decoder,
        prompt.preview(),
        attachments,
        registry,
        resolve_destination,
        check_read,
        nonce,
        now,
    )
    .map_err(|_| Error::Binding)?;
    if plan.route() != &prompt.route || clock() >= prompt.expires_ms {
        return Err(Error::Binding);
    }
    let mut h = Sha256::new();
    h.update(b"rustollama/f01/f09/saved-attachments/v1");
    h.update(prompt.digest());
    h.update(plan.destination().endpoint);
    h.update(plan.destination().transport);
    h.update((plan.preview().len() as u64).to_le_bytes());
    h.update(plan.preview().as_bytes());
    // Bind ordering and provenance even if two distinct sources produce
    // identical reviewed plaintext. No opaque IPC path becomes authority.
    h.update((attachments.len() as u64).to_le_bytes());
    let mut source_review=String::new();
    use std::fmt::Write as _;
    fn hex(bytes:[u8;32])->String{bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
    for (index,a) in attachments.iter().enumerate() {
        let _=write!(source_review,"\nAttachment {}: original {} sha256={} / derivative {} sha256={} / provenance={} / revision={}",
            index+1,a.fragment.original().label.as_str().escape_default(),hex(a.fragment.original().hash),
            a.fragment.derivative().label.as_str().escape_default(),hex(a.fragment.derivative().hash),
            hex(a.fragment.provenance()),a.fragment.revision());
        for source in [a.fragment.original(), a.fragment.derivative()] {
            let label = source.label.as_str().as_bytes();
            h.update((label.len() as u64).to_le_bytes());
            h.update(label);
            h.update(source.hash);
        }
        h.update(a.fragment.provenance());
        h.update(a.fragment.revision().to_le_bytes());
    }
    let expires_ms = prompt.expires_ms;
    Ok(SavedAttachments {
        prompt,
        attachments: plan,
        source_review,
        digest: h.finalize().into(),
        expires_ms,
    })
}
/// Consume both the canonical text review and all F09 approvals. Re-read
/// the exact saved message and all attachments immediately before the
/// pinned send. Failure on one derivative cannot fall back to text-only.
#[allow(clippy::too_many_arguments)]
pub async fn send<A: Authority, S: AnchorStore>(
    db: &Instance,
    uid: u32,
    plan: SavedAttachments<'_>,
    confirmation: PromptConfirmation,
    run: &mut ActiveRun<'_, A, S>,
    decoder: &Decoder,
    registry: &Registry,
    current: &[Attachment<'_, '_>],
    policy: &Policy,
    resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, ExportError>,
    check_acl: impl FnMut(&TextRoute, &Prepared<'_>) -> Result<(bool, bool), ExportError>,
    timeout_ms: u64,
    mut clock: impl FnMut() -> u64,
) -> Result<Ticket, Error> {
    let now = clock();
    if !prompt_confirmation_valid(
        plan.digest,
        plan.prompt.created_ms,
        plan.expires_ms,
        now,
        &confirmation,
    ) {
        return Err(Error::Binding);
    }
    let usage = resolve(
        db,
        uid,
        &plan.prompt.expected,
        run,
        decoder,
        &mut clock,
        true,
    )
    .await?;
    if usage.route() != &plan.prompt.route || !prompt_allowed(&usage) {
        return Err(Error::Binding);
    }
    let chat = &plan.prompt.route.binding().selection().scope.conversation;
    let saved = db
        .read_selected_message(
            uid,
            chat,
            plan.prompt.sequence,
            pg::codex::wire_v2::requests::MAX_TEXT_BYTES,
        )
        .await?;
    if saved.id != plan.prompt.id
        || saved.role != MessageRole::User
        || saved.body != plan.prompt.body
    {
        return Err(Error::Binding);
    }
    let fresh = resolve(
        db,
        uid,
        &plan.prompt.expected,
        run,
        decoder,
        &mut clock,
        true,
    )
    .await?;
    let at = clock();
    if at < now
        || at >= plan.expires_ms
        || fresh.route() != &plan.prompt.route
        || !prompt_allowed(&fresh)
    {
        return Err(Error::Binding);
    }
    let review = plan
        .attachments
        .approve(policy, at, plan.expires_ms, true)
        .map_err(|_| Error::Binding)?;
    let expiry = review
        .expires_ms()
        .ok_or(Error::Binding)?
        .min(plan.expires_ms);
    let at = clock();
    if at >= expiry {
        return Err(Error::Binding);
    }
    let budget = timeout_ms.min(expiry - at);
    if budget == 0 {
        return Err(Error::Binding);
    }
    plan.attachments
        .send(
            review,
            run,
            decoder,
            registry,
            current,
            policy,
            resolve_destination,
            check_acl,
            budget,
            clock,
        )
        .await
        .map_err(|_| Error::ReconciliationRequired)
}

/// A distinct single-batch owner. The active runtime controller must not
/// concurrently serve this run: otherwise a text-only action could bypass
/// the user's explicit attachment intent. The caller retains its leases.
#[derive(Clone, PartialEq, Eq)]
pub struct BatchIntent {
    batch: JobId,
    session: SessionId,
    run: RunId,
    revision: u64,
    expires_ms: u64,
}
impl BatchIntent {
    pub fn batch(&self) -> &JobId {
        &self.batch
    }
    pub fn session(&self) -> &SessionId {
        &self.session
    }
    pub fn run(&self) -> &RunId {
        &self.run
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
pub trait Confirmation {
    /// Must show full composed plaintext, exact destination and sources to
    /// the human. The IPC metadata never authorizes external transfer.
    fn confirm(&mut self, intent: &BatchIntent, plan: &SavedAttachments<'_>, now: u64) -> bool;
}
pub struct Endpoint<'a> {
    uid: u32,
    batch: JobId,
    plan: Option<SavedAttachments<'a>>,
    revision: u64,
    last_now: u64,
    pending: Option<BatchIntent>,
}
impl<'a> Endpoint<'a> {
    /// Unique host-generated batch ID and revision. Only a previously
    /// prepared canonical plan can be offered; raw client files cannot.
    pub fn new(
        batch: JobId,
        plan: SavedAttachments<'a>,
        revision: u64,
        now: u64,
    ) -> Result<Self, Error> {
        if revision == 0
            || revision == u64::MAX
            || now < plan.prompt.created_ms
            || now >= plan.expires_ms
        {
            return Err(Error::Binding);
        }
        let uid = linux::local_uid().map_err(|_| Error::Scope)?;
        Ok(Self {
            uid,
            batch,
            plan: Some(plan),
            revision,
            last_now: now,
            pending: None,
        })
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now || self.plan.as_ref().is_none_or(|p| now >= p.expires_ms) {
            self.plan = None;
            self.pending = None;
            return Err(Error::Binding);
        }
        self.last_now = now;
        Ok(())
    }
    fn advance(&mut self) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Binding)?;
        Ok(())
    }
    pub fn pending(&self) -> Option<&BatchIntent> {
        self.pending.as_ref()
    }
    pub(super) fn high_water(&self) -> u64 {
        self.revision
    }
    pub(super) fn has_plan(&self) -> bool {
        self.plan.is_some()
    }
    /// Exact local review, not a wire response. The whole rendered payload,
    /// canonical message, provider route, destination and ordered sources
    /// are shown together; the digest is retained only by the owner.
    #[cfg(feature="canonical-provider-host")]
    pub(super) fn local_review(&self,intent:&BatchIntent,now:u64)->Result<(String,[u8;32]),Error>{
        if self.pending.as_ref()!=Some(intent)||now<self.last_now||now>=intent.expires_ms{return Err(Error::Binding);}
        let p=self.plan.as_ref().ok_or(Error::Binding)?;
        let route=&p.prompt.route;
        let selection=route.binding().selection();
        let d=p.destination();
        let hex=|bytes:[u8;32]|bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let text=format!(
            "Export reviewed attachment text through Codex subscription. Batch {} / revision {} / account {} epoch {} / session {} / run {} / model {} / conversation {} / saved message {} #{} / endpoint {} / transport {}.{}\nExact escaped outgoing text ({} bytes):\n{}",
            intent.batch.as_str().escape_default(),intent.revision,p.prompt.expected.account.id.escape_default(),
            p.prompt.expected.account.epoch,intent.session.as_str().escape_default(),intent.run.as_str().escape_default(),
            selection.model.as_str().escape_default(),selection.scope.conversation.as_str().escape_default(),
            p.message_id().as_str().escape_default(),p.message_sequence(),hex(d.endpoint),hex(d.transport),
            p.source_review,p.preview().len(),p.preview().escape_default());
        Ok((text,p.digest()))
    }
    /// Refusal/expiry consumes the exact reviewed batch. A withdrawal
    /// that already removed it is not permission to consume a new proposal.
    #[cfg(feature="canonical-provider-host")]
    pub(super) fn discard_pending(&mut self,intent:&BatchIntent)->Result<bool,Error>{
        if self.pending.as_ref()!=Some(intent){return Ok(false);}
        self.advance()?;self.pending=None;self.plan=None;Ok(true)
    }
    /// Before publishing status, recheck the canonical message and live
    /// route. Final F09 ACL/lease checks remain mandatory at dispatch.
    pub async fn revalidate<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), Error> {
        let now = clock();
        self.observe(now)?;
        let p = self.plan.as_ref().ok_or(Error::Binding)?;
        let result = async {
            let live = resolve(
                db,
                self.uid,
                &p.prompt.expected,
                run,
                decoder,
                &mut clock,
                true,
            )
            .await?;
            if live.route() != &p.prompt.route || !prompt_allowed(&live) {
                return Err(Error::Binding);
            }
            let saved = db
                .read_selected_message(
                    self.uid,
                    &p.prompt.route.binding().selection().scope.conversation,
                    p.prompt.sequence,
                    pg::codex::wire_v2::requests::MAX_TEXT_BYTES,
                )
                .await?;
            let at = clock();
            if saved.id != p.prompt.id
                || saved.role != MessageRole::User
                || saved.body != p.prompt.body
                || at < now
                || at >= p.expires_ms
                || run.review_text_route(at, decoder)? != p.prompt.route
            {
                return Err(Error::Binding);
            }
            Ok(at)
        }
        .await;
        match result {
            Ok(at) => {
                self.last_now = at;
                Ok(())
            }
            Err(e) => {
                self.plan = None;
                self.pending = None;
                Err(e)
            }
        }
    }
    fn request(&mut self, uid: u32, r: &wire::Request, now: u64) -> Result<wire::Reply, Error> {
        if uid != self.uid {
            return Err(Error::Scope);
        }
        let op = wire::validate_request(r).map_err(|_| Error::Binding)?;
        self.observe(now)?;
        let p = self.plan.as_ref().ok_or(Error::Binding)?;
        let expected = p.prompt.expected.clone();
        if r.session != expected.session.as_str() || r.run != expected.run.as_str() {
            return Err(Error::Scope);
        }
        let expires = p.expires_ms;
        let offer = wire::AttachmentOffer {
            batch: self.batch.as_str().into(),
            message_id: p.message_id().as_str().into(),
            message_sequence: p.message_sequence(),
            attachment_count: p.attachments.requests().count() as u32,
            outgoing_bytes: p.preview().len() as u32,
        };
        match op {
            wire::Operation::Status => {}
            wire::Operation::Propose
                if r.action == wire::Action::SendAttachments as i32
                    && r.revision == self.revision
                    && r.attachment_batch == offer.batch
                    && self.pending.is_none() =>
            {
                self.advance()?;
                self.pending = Some(BatchIntent {
                    batch: self.batch.clone(),
                    session: expected.session.clone(),
                    run: expected.run.clone(),
                    revision: self.revision,
                    expires_ms: expires,
                });
            }
            wire::Operation::Withdraw
                if r.action == wire::Action::SendAttachments as i32
                    && r.revision == self.revision
                    && r.attachment_batch == offer.batch
                    && self.pending.is_some() =>
            {
                self.advance()?;
                self.pending = None;
            }
            _ => return Err(Error::Binding),
        }
        Ok(wire::Reply {
            version: wire::VERSION,
            sequence: r.sequence,
            code: wire::Code::Ok as i32,
            session: r.session.clone(),
            run: r.run.clone(),
            account: expected.account.id,
            account_epoch: expected.account.epoch,
            revision: self.revision,
            snapshot: self.revision,
            phase: wire::Phase::AttachmentReview as i32,
            observed_ms: now,
            expires_ms: expires,
            allowed: if self.pending.is_none() {
                vec![wire::Action::SendAttachments as i32]
            } else {
                vec![]
            },
            pending: if self.pending.is_some() {
                wire::Action::SendAttachments as i32
            } else {
                0
            },
            attachment_offer: Some(offer),
            ..Default::default()
        })
    }
    pub fn dispatch(&mut self, uid: u32, r: wire::Request, now: u64) -> wire::Reply {
        match self.request(uid, &r, now) {
            Ok(reply) => reply,
            Err(_) => wire::Reply {
                version: wire::VERSION,
                sequence: r.sequence,
                code: wire::Code::Unavailable as i32,
                ..Default::default()
            },
        }
    }
    pub async fn serve_one(
        &mut self,
        listener: &Listener,
        mut clock: impl FnMut() -> u64,
    ) -> Result<(), ControlError> {
        let peer = listener.accept().await?;
        linux::provider_runtime_session(peer, |uid, r| self.dispatch(uid, r, clock())).await
    }
    #[allow(clippy::too_many_arguments)]
    pub async fn execute<A: Authority, S: AnchorStore>(
        &mut self,
        intent: &BatchIntent,
        confirm: &mut impl Confirmation,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        registry: &Registry,
        current: &[Attachment<'_, '_>],
        policy: &Policy,
        resolve_destination: impl FnOnce(&TextRoute) -> Result<Destination, ExportError>,
        check_acl: impl FnMut(&TextRoute, &Prepared<'_>) -> Result<(bool, bool), ExportError>,
        timeout_ms: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Ticket, Error> {
        let now = clock();
        self.observe(now)?;
        if self.pending.as_ref() != Some(intent) {
            return Err(Error::Binding);
        }
        let plan = self.plan.take().ok_or(Error::Binding)?;
        self.pending = None;
        self.advance()?;
        if !confirm.confirm(intent, &plan, now) {
            return Err(Error::Binding);
        }
        let at = clock();
        if at < now || at >= intent.expires_ms {
            return Err(Error::Binding);
        }
        let confirmation = PromptConfirmation {
            digest: plan.digest(),
            confirmed: true,
            reviewed_ms: at,
        };
        let budget = timeout_ms.min(intent.expires_ms - at);
        if budget == 0 {
            return Err(Error::Binding);
        }
        send(
            db,
            self.uid,
            plan,
            confirmation,
            run,
            decoder,
            registry,
            current,
            policy,
            resolve_destination,
            check_acl,
            budget,
            clock,
        )
        .await
    }
}
