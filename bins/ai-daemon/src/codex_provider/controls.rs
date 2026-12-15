//! Host-owned, single-run control queue. An IPC request can propose an
//! inert action only; the supervisor must confirm and revalidate it.
use super::*;
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_runtime as wire,
};

const TTL: u64 = 15_000;
#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    route: TextRoute,
    turn: Option<pg::codex::NativeTurnRef>,
    phase: wire::Phase,
    outcome: wire::Outcome,
    allowed: Vec<wire::Action>,
}
impl Stamp {
    fn from_live(live: &LiveUsage) -> Self {
        let phase = if live.receipt().is_some_and(|r| r.terminal().is_some()) {
            wire::Phase::Terminal
        } else if live.phase == Phase::Running {
            wire::Phase::Running
        } else {
            wire::Phase::Ready
        };
        let mut allowed = Vec::new();
        if phase == wire::Phase::Ready && live.refresh_available {
            allowed.push(wire::Action::RefreshQuota);
        }
        if phase == wire::Phase::Running && live.interrupt_available {
            allowed.push(wire::Action::Interrupt);
        }
        if phase == wire::Phase::Ready && prompt_allowed(live) {
            allowed.push(wire::Action::SendSavedText);
        }
        let outcome = match live.receipt().and_then(|r| r.terminal()).map(|(o, _)| o) {
            Some(pg::codex::Outcome::Completed) => wire::Outcome::Completed,
            Some(pg::codex::Outcome::Interrupted) => wire::Outcome::Interrupted,
            Some(pg::codex::Outcome::Failed) => wire::Outcome::Failed,
            Some(pg::codex::Outcome::Unknown) => wire::Outcome::Uncertain,
            None => wire::Outcome::Unknown,
        };
        Self {
            route: live.route().clone(),
            turn: live.native_turn().cloned(),
            phase,
            outcome,
            allowed,
        }
    }
}
#[derive(Clone, PartialEq, Eq)]
pub struct Intent {
    revision: u64,
    action: wire::Action,
    expires_ms: u64,
    session: SessionId,
    run: RunId,
    message: Option<(MessageId, u64)>,
}
impl Intent {
    pub fn action(&self) -> wire::Action {
        self.action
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
    pub fn message(&self) -> Option<(&MessageId, u64)> {
        self.message.as_ref().map(|(id, seq)| (id, *seq))
    }
}
pub trait Confirmation {
    /// Independent local human review of this exact intent. Never infer
    /// confirmation from the presence of the request or from peer UID.
    fn confirm(&mut self, intent: &Intent, now: u64) -> bool;
    /// A separate trusted review of the exact full plaintext and destination.
    /// Default deny; the wire never carries a confirmation or a digest.
    fn confirm_text(&mut self, _: &Intent, _: &SavedPrompt, _: u64) -> bool {
        false
    }
}
#[derive(PartialEq, Eq)]
struct Payload {
    tokens: Option<wire::TokenPage>,
    quota_observed: Option<u64>,
    quota_expires: Option<u64>,
    ordinary: Option<bool>,
    windows: Vec<wire::Window>,
    model: String,
    messages: Vec<PublicMessage>,
    omitted: u32,
}
fn wire_count(c: Count) -> wire::Count {
    let (state, value) = match c {
        Count::Reported(n) => (wire::CountState::Reported, Some(n)),
        Count::Unknown => (wire::CountState::Unknown, None),
        Count::NotApplicable => (wire::CountState::NotApplicable, None),
    };
    wire::Count {
        state: state as i32,
        value,
    }
}
impl Payload {
    fn from_live(view: &UsageView, live: &LiveUsage) -> Result<Self, Error> {
        let tokens = view.tokens.as_ref().map(|t| wire::TokenPage {
            observed_ms: t.observed_ms,
            counts: [
                t.thread_total.input,
                t.thread_total.output,
                t.thread_total.total,
                t.last_reported.input,
                t.last_reported.output,
                t.last_reported.total,
                t.thread_cached_input,
                t.thread_reasoning_output,
                t.model_context_window,
            ]
            .into_iter()
            .map(wire_count)
            .collect(),
        });
        let windows = view.quota.as_ref().map_or_else(Vec::new, |q| {
            q.windows
                .iter()
                .map(|w| wire::Window {
                    bucket: w.bucket.clone(),
                    counts: [w.used_percent, w.duration_minutes, w.reset_unix_ms]
                        .into_iter()
                        .map(wire_count)
                        .collect(),
                })
                .collect()
        });
        let messages = public_messages(live);
        if windows.len() > wire::MAX_WINDOWS as usize
            || messages.len() > wire::MAX_PUBLIC_MESSAGES as usize
        {
            return Err(Error::Binding);
        }
        Ok(Self {
            tokens,
            quota_observed: view.quota.as_ref().map(|q| q.observed_ms),
            quota_expires: view.quota.as_ref().map(|q| q.expires_ms),
            ordinary: view.quota.as_ref().and_then(|q| q.ordinary_usage_allowed),
            windows,
            model: view.model.clone(),
            messages,
            omitted: u32::try_from(live.omitted_public_text()).map_err(|_| Error::Binding)?,
        })
    }
    fn usage(&self, index: u32) -> Result<wire::UsagePage, Error> {
        if index as usize >= self.windows.len().max(1) {
            return Err(Error::Binding);
        }
        Ok(wire::UsagePage {
            index,
            tokens: self.tokens.clone(),
            quota_observed_ms: self.quota_observed,
            quota_expires_ms: self.quota_expires,
            ordinary_usage_allowed: self.ordinary,
            window: self.windows.get(index as usize).cloned(),
            model: self.model.clone(),
        })
    }
    fn response(&self, index: u32, offset: u32) -> Result<wire::ResponseChunk, Error> {
        let m = self.messages.get(index as usize).ok_or(Error::Binding)?;
        let text = chunk(&m.text, offset as usize)?;
        Ok(wire::ResponseChunk {
            index,
            id: m.id.clone(),
            offset,
            total_bytes: u32::try_from(m.text.len()).map_err(|_| Error::Binding)?,
            text,
            complete: m.complete,
        })
    }
}
fn chunk(body: &str, start: usize) -> Result<String, Error> {
    if start > body.len() || !body.is_char_boundary(start) {
        return Err(Error::Binding);
    }
    let mut end = start.saturating_add(wire::MAX_TEXT_CHUNK).min(body.len());
    while !body.is_char_boundary(end) {
        end -= 1;
    }
    Ok(body[start..end].to_owned())
}
struct Sample {
    stamp: Stamp,
    payload: Payload,
    observed: u64,
    expires: u64,
}
pub struct Endpoint {
    expected: ExpectedBinding,
    uid: u32,
    revision: u64,
    last_now: u64,
    sample: Option<Sample>,
    pending: Option<Intent>,
    snapshot: u64,
}
impl Endpoint {
    /// Called only by the owner that already holds the run and F01 lease.
    pub fn new(expected: ExpectedBinding, now: u64) -> Result<Self, Error> {
        Self::new_seeded(expected, now, 1)
    }
    pub(super) fn new_seeded(
        expected: ExpectedBinding,
        now: u64,
        seed: u64,
    ) -> Result<Self, Error> {
        if seed == 0 || seed == u64::MAX {
            return Err(Error::Binding);
        }
        let uid = linux::local_uid().map_err(|_| Error::Scope)?;
        Ok(Self {
            expected,
            uid,
            revision: seed,
            last_now: now,
            sample: None,
            pending: None,
            snapshot: seed,
        })
    }
    pub(super) fn high_water(&self) -> u64 {
        self.revision.max(self.snapshot)
    }
    fn advance(&mut self) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Binding)?;
        Ok(())
    }
    fn clock(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now {
            return Err(Error::Binding);
        }
        self.last_now = now;
        Ok(())
    }
    pub(super) fn invalidate(&mut self) -> Result<(), Error> {
        self.sample = None;
        self.pending = None;
        self.snapshot = self.snapshot.checked_add(1).ok_or(Error::Binding)?;
        self.advance()
    }
    /// The host explicitly refreshes status from the live owner. No native
    /// RPC, and any pending intent is invalidated if its scope changes.
    pub async fn sample<A: Authority, S: AnchorStore>(
        &mut self,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        mut clock: impl FnMut() -> u64,
    ) -> Result<UsageView, Error> {
        let live = match resolve(db, self.uid, &self.expected, run, decoder, &mut clock, true).await
        {
            Ok(l) => l,
            Err(e) => {
                self.invalidate()?;
                return Err(e);
            }
        };
        // Do not publish response data until the exact native turn receipt
        // has been written/read back in F01. A failure invalidates the cache.
        if live.receipt().is_some() {
            if persist_receipt(
                db,
                self.uid,
                &self.expected,
                run,
                decoder,
                &live,
                &mut clock,
            )
            .await
            .is_err()
            {
                self.invalidate()?;
                return Err(Error::ReconciliationRequired);
            }
        } else if !live.public_text().is_empty() {
            self.invalidate()?;
            return Err(Error::ReconciliationRequired);
        }
        let live = match resolve(db, self.uid, &self.expected, run, decoder, &mut clock, true).await
        {
            Ok(l) => l,
            Err(e) => {
                self.invalidate()?;
                return Err(e);
            }
        };
        let now = clock();
        self.clock(now)?;
        let stamp = Stamp::from_live(&live);
        let view = project(&live, &self.expected);
        let payload = match Payload::from_live(&view, &live) {
            Ok(p) => p,
            Err(e) => {
                self.invalidate()?;
                return Err(e);
            }
        };
        let expires = now
            .checked_add(TTL)
            .ok_or(Error::Binding)?
            .min(stamp.route.lease().deadline_ms)
            .min(stamp.route.account().valid_until_ms)
            .min(stamp.route.negotiated().valid_until_ms)
            .min(payload.quota_expires.unwrap_or(u64::MAX));
        if now >= expires {
            self.invalidate()?;
            return Err(Error::Binding);
        }
        if self
            .sample
            .as_ref()
            .is_none_or(|s| s.stamp != stamp || now >= s.expires)
        {
            self.invalidate()?;
        } else if self.sample.as_ref().is_some_and(|s| s.payload != payload) {
            self.snapshot = self.snapshot.checked_add(1).ok_or(Error::Binding)?;
        }
        self.sample = Some(Sample {
            stamp,
            payload,
            observed: now,
            expires,
        });
        Ok(view)
    }
    pub fn pending(&self) -> Option<&Intent> {
        self.pending.as_ref()
    }
    /// Reject only the exact pending action, without a provider effect.
    /// A later intent or a withdrawn proposal is never consumed here.
    pub(super) fn reject(&mut self, intent: &Intent) -> Result<bool, Error> {
        if self.pending.as_ref()!=Some(intent) {return Ok(false);}
        self.pending=None;
        self.advance()?;
        Ok(true)
    }
    fn request(&mut self, uid: u32, r: &wire::Request, now: u64) -> Result<wire::Reply, Error> {
        if uid != self.uid
            || r.session != self.expected.session.as_str()
            || r.run != self.expected.run.as_str()
        {
            return Err(Error::Scope);
        }
        let op = wire::validate_request(r).map_err(|_| Error::Binding)?;
        self.clock(now)?;
        if self.sample.as_ref().is_none_or(|s| now >= s.expires) {
            self.invalidate()?;
            return Err(Error::Binding);
        }
        if self.pending.as_ref().is_some_and(|p| now >= p.expires_ms) {
            self.pending = None;
            self.advance()?;
        }
        if matches!(op, wire::Operation::Propose | wire::Operation::Withdraw) {
            if r.revision != self.revision {
                return Err(Error::Binding);
            }
            let action = wire::Action::try_from(r.action).map_err(|_| Error::Binding)?;
            match op {
                wire::Operation::Propose
                    if self.pending.is_none()
                        && self
                            .sample
                            .as_ref()
                            .is_some_and(|s| s.stamp.allowed.contains(&action)) =>
                {
                    let expires = self.sample.as_ref().ok_or(Error::Binding)?.expires;
                    let message = if action == wire::Action::SendSavedText {
                        Some((
                            MessageId::parse(&r.message_id).map_err(|_| Error::Binding)?,
                            r.message_sequence,
                        ))
                    } else {
                        None
                    };
                    self.advance()?;
                    self.pending = Some(Intent {
                        revision: self.revision,
                        action,
                        expires_ms: expires,
                        session: self.expected.session.clone(),
                        run: self.expected.run.clone(),
                        message,
                    });
                }
                wire::Operation::Withdraw
                    if self.pending.as_ref().is_some_and(|p| p.action == action) =>
                {
                    self.pending = None;
                    self.advance()?;
                }
                _ => return Err(Error::Binding),
            }
        }
        let s = self.sample.as_ref().ok_or(Error::Binding)?;
        let (usage, response) = match op {
            wire::Operation::ReadUsage if r.snapshot == self.snapshot => {
                (Some(s.payload.usage(r.index)?), None)
            }
            wire::Operation::ReadResponse if r.snapshot == self.snapshot => {
                (None, Some(s.payload.response(r.index, r.offset)?))
            }
            wire::Operation::ReadUsage | wire::Operation::ReadResponse => {
                return Err(Error::Binding);
            }
            _ => (None, None),
        };
        Ok(wire::Reply {
            version: wire::VERSION,
            sequence: r.sequence,
            code: wire::Code::Ok as i32,
            session: r.session.clone(),
            run: r.run.clone(),
            revision: self.revision,
            phase: s.stamp.phase as i32,
            allowed: if self.pending.is_none() {
                s.stamp.allowed.iter().map(|a| *a as i32).collect()
            } else {
                vec![]
            },
            pending: self.pending.as_ref().map_or(0, |p| p.action as i32),
            account: self.expected.account.id.clone(),
            account_epoch: self.expected.account.epoch,
            observed_ms: s.observed,
            expires_ms: s.expires,
            snapshot: self.snapshot,
            message_count: s.payload.messages.len() as u32,
            omitted_completed: s.payload.omitted,
            window_count: s.payload.windows.len() as u32,
            usage,
            response,
            pending_message_id: self
                .pending
                .as_ref()
                .and_then(Intent::message)
                .map_or_else(String::new, |(id, _)| id.as_str().into()),
            pending_message_sequence: self
                .pending
                .as_ref()
                .and_then(Intent::message)
                .map_or(0, |(_, n)| n),
            outcome: s.stamp.outcome as i32,
            maintenance_run: String::new(),
            attachment_offer: None,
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
    /// Consume the intent before any await. The exact native turn and
    /// physical route must still match; a failed write cannot replay it.
    pub async fn execute<A: Authority, S: AnchorStore>(
        &mut self,
        intent: &Intent,
        confirm: &mut impl Confirmation,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        timeout: u64,
        nonce: [u8; 32],
        mut clock: impl FnMut() -> u64,
    ) -> Result<Ticket, Error> {
        let now = clock();
        self.clock(now)?;
        if self.pending.as_ref() != Some(intent) || now >= intent.expires_ms {
            return Err(Error::Binding);
        }
        let sample = self.sample.take().ok_or(Error::Binding)?;
        self.pending = None;
        self.advance()?;
        if now >= sample.expires || !confirm.confirm(intent, now) {
            return Err(Error::Binding);
        }
        let fresh = resolve(db, self.uid, &self.expected, run, decoder, &mut clock, true).await?;
        let at = clock();
        if at < now
            || at >= intent.expires_ms
            || Stamp::from_live(&fresh) != sample.stamp
            || !sample.stamp.allowed.contains(&intent.action)
        {
            return Err(Error::Binding);
        }
        let budget = timeout.min(intent.expires_ms - at);
        if budget == 0 {
            return Err(Error::Binding);
        }
        if intent.action == wire::Action::SendSavedText {
            let (id, seq) = intent.message().ok_or(Error::Binding)?;
            // Nonce comes from the trusted owner, not the wire. The action
            // explicitly sends only this persisted text, never attachments.
            let plan = prepare_saved_prompt_until(
                db,
                self.uid,
                &self.expected,
                run,
                decoder,
                id,
                seq,
                nonce,
                intent.expires_ms,
                &mut clock,
            )
            .await?;
            let reviewed = clock();
            if reviewed < at
                || reviewed >= plan.expires_ms()
                || !confirm.confirm_text(intent, &plan, reviewed)
            {
                return Err(Error::Binding);
            }
            let confirmation = PromptConfirmation {
                digest: plan.digest(),
                confirmed: true,
                reviewed_ms: reviewed,
            };
            let after = clock();
            if after < reviewed || after >= intent.expires_ms {
                return Err(Error::Binding);
            }
            return send_saved_prompt(
                db,
                self.uid,
                plan,
                confirmation,
                run,
                decoder,
                budget,
                &mut clock,
            )
            .await;
        }
        match intent.action {
            wire::Action::RefreshQuota => {
                run.refresh_reviewed_quota(fresh.route(), decoder, budget, clock)
                    .await
            }
            wire::Action::Interrupt => run.interrupt(decoder, budget, clock).await,
            wire::Action::Unknown
            | wire::Action::SendSavedText
            | wire::Action::Compact
            | wire::Action::SendAttachments => return Err(Error::Binding),
        }
        .map_err(|_| Error::ReconciliationRequired)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chunks_do_not_split_utf8_or_truncate() {
        let body = format!("{}é終", "x".repeat(1023));
        assert_eq!(chunk(&body, 0).ok().as_deref(), Some(&body[..1023]));
        assert_eq!(chunk(&body, 1023).ok().as_deref(), Some("é終"));
        assert!(chunk(&body, 1024).is_err());
        assert!(chunk(&body, body.len() + 1).is_err());
        assert_eq!(chunk(&body, body.len()).ok().as_deref(), Some(""));
    }
    #[test]
    fn wire_count_preserves_reported_zero() {
        assert_eq!(wire_count(Count::Reported(0)).value, Some(0));
        assert_eq!(wire_count(Count::Unknown).value, None);
        assert_ne!(
            wire_count(Count::Unknown).state,
            wire_count(Count::NotApplicable).state
        );
    }
}
