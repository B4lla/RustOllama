//! An exclusive retained-session owner may expose this controller on the
//! existing runtime socket INSTEAD OF the active-run controller. It owns
//! the already prepared manual plan; clients cannot choose a checkpoint,
//! create a maintenance run or supply a compaction approval.
use super::*;
use ai_ipc::{
    control::ControlError,
    linux::{self, Listener},
    provider_runtime as wire,
};
#[derive(Clone, PartialEq, Eq)]
pub struct Intent {
    session: SessionId,
    run: RunId,
    maintenance: RunId,
    revision: u64,
    expires_ms: u64,
}
impl Intent {
    pub fn session(&self) -> &SessionId {
        &self.session
    }
    pub fn previous_run(&self) -> &RunId {
        &self.run
    }
    pub fn maintenance_run(&self) -> &RunId {
        &self.maintenance
    }
    pub fn revision(&self) -> u64 {
        self.revision
    }
    pub fn expires_ms(&self) -> u64 {
        self.expires_ms
    }
}
pub trait Confirmation {
    /// Independent local human review of the actual retained plan.
    /// No client-provided approval, digest, or automatic compaction.
    fn confirm(&mut self, intent: &Intent, preview: &CompactPreview, now: u64) -> bool;
}
pub struct Endpoint {
    uid: u32,
    plan: Option<ManualCompactPlan>,
    preview: CompactPreview,
    revision: u64,
    last_now: u64,
    pending: Option<Intent>,
}
impl Endpoint {
    /// The caller already owns the F01 and retained-process leases.
    /// Initial revision must be unique for this local owner lifetime.
    pub async fn prepare<A: Authority, S: AnchorStore>(
        db: &Instance,
        expected: &ExpectedBinding,
        maintenance: RunId,
        run: &mut ActiveRun<'_, A, S>,
        decoder: &Decoder,
        nonce: [u8; 32],
        revision: u64,
        mut clock: impl FnMut() -> u64,
    ) -> Result<Self, Error> {
        if revision == 0 || revision == u64::MAX {
            return Err(Error::Binding);
        }
        let uid = linux::local_uid().map_err(|_| Error::Scope)?;
        let (plan, preview) = prepare_manual_compact(
            db,
            uid,
            expected,
            maintenance,
            run,
            decoder,
            nonce,
            &mut clock,
        )
        .await?;
        let now = clock();
        if now >= plan.expires_ms() {
            return Err(Error::Binding);
        }
        Ok(Self {
            uid,
            plan: Some(plan),
            preview,
            revision,
            last_now: now,
            pending: None,
        })
    }
    fn advance(&mut self) -> Result<(), Error> {
        self.revision = self.revision.checked_add(1).ok_or(Error::Binding)?;
        Ok(())
    }
    fn observe(&mut self, now: u64) -> Result<(), Error> {
        if now < self.last_now || self.plan.as_ref().is_none_or(|p| now >= p.expires_ms()) {
            self.plan = None;
            self.pending = None;
            return Err(Error::Binding);
        }
        self.last_now = now;
        Ok(())
    }
    pub fn pending(&self) -> Option<&Intent> {
        self.pending.as_ref()
    }

    /// The local operator reviews the immutable retained plan, not fields
    /// provided by the proposing peer. Unknown occupancy remains unknown.
    pub(super) fn local_review(&self,intent:&Intent,now:u64)->Result<(String,[u8;32]),Error>{
        let plan=self.plan.as_ref().ok_or(Error::Binding)?;
        if self.pending.as_ref()!=Some(intent)||now<self.last_now
            ||now>=intent.expires_ms()||now>=plan.expires_ms(){
            return Err(Error::Binding);
        }
        let preview=&self.preview;
        let digest=plan.digest();
        let occupancy=preview.occupied_context_tokens.map_or_else(||"unknown".to_owned(),|n|n.to_string());
        Ok((format!("Compact retained Codex conversation context (no new prompt)\nAccount: {} epoch {}\nSession: {}\nPrevious run: {}\nMaintenance run: {}\nModel: {}\nObserved occupied context tokens: {}\nRevision: {}\nExpires: {}\nExact plan digest: {:02x?}",
            preview.account.escape_default(),plan.expected.account.epoch,
            preview.session.escape_default(),intent.previous_run().as_str().escape_default(),
            preview.maintenance_run.escape_default(),preview.model.escape_default(),
            occupancy,intent.revision(),intent.expires_ms(),digest),digest))
    }
    /// Declining a local challenge must not consume a replacement intent.
    pub(super) fn reject(&mut self,intent:&Intent)->Result<(),Error>{
        if self.pending.as_ref()==Some(intent){
            self.advance()?;
            self.pending=None;
        }
        Ok(())
    }
    pub(super) fn high_water(&self) -> u64 {
        self.revision
    }
    pub(super) fn has_plan(&self) -> bool {
        self.plan.is_some()
    }
    /// Host must call before advertising the retained plan again, and
    /// invalidate it if external native authority, checkpoint or F01 drift.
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
            let route = run.review_retained_route(now, decoder)?;
            if route != p.route {
                return Err(Error::Binding);
            }
            retained_binding(db, self.uid, &p.expected, &route, &p.maintenance, now).await?;
            let at = clock();
            if at < now || at >= p.expires_ms || run.review_retained_route(at, decoder)? != route {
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
        if r.session != p.expected.session.as_str() || r.run != p.expected.run.as_str() {
            return Err(Error::Scope);
        }
        let expires = p.expires_ms;
        let session = p.expected.session.clone();
        let run = p.expected.run.clone();
        let maintenance = p.maintenance.clone();
        let account = p.expected.account.clone();
        match op {
            wire::Operation::Status => {}
            wire::Operation::Propose
                if r.revision == self.revision
                    && r.action == wire::Action::Compact as i32
                    && self.pending.is_none() =>
            {
                self.advance()?;
                self.pending = Some(Intent {
                    session,
                    run,
                    maintenance: maintenance.clone(),
                    revision: self.revision,
                    expires_ms: expires,
                });
            }
            wire::Operation::Withdraw
                if r.revision == self.revision
                    && r.action == wire::Action::Compact as i32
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
            revision: self.revision,
            phase: wire::Phase::Retained as i32,
            allowed: if self.pending.is_none() {
                vec![wire::Action::Compact as i32]
            } else {
                vec![]
            },
            pending: if self.pending.is_some() {
                wire::Action::Compact as i32
            } else {
                0
            },
            account: account.id,
            account_epoch: account.epoch,
            observed_ms: now,
            expires_ms: expires,
            snapshot: self.revision,
            maintenance_run: maintenance.as_str().into(),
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
    /// Consume both intent and plan before any await. The existing
    /// compact_saved checks the exact physical/canonical binding again.
    /// The owner, not IPC, supplies all fresh maintenance authority.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute<A: Authority + pg::lifecycle::process::compact::Host, S: AnchorStore>(
        &mut self,
        intent: &Intent,
        confirm: &mut impl Confirmation,
        db: &Instance,
        run: &mut ActiveRun<'_, A, S>,
        gate: &mut pg::compaction::Gate,
        access: pg::lifecycle::AccessReview,
        resume: pg::lifecycle::sessions::ResumeReview,
        decoder: &Decoder,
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
    ) -> Result<CompactResult, Error> {
        let now = clock();
        self.observe(now)?;
        if self.pending.as_ref() != Some(intent) {
            return Err(Error::Binding);
        }
        let plan = self.plan.take().ok_or(Error::Binding)?;
        self.pending = None;
        self.advance()?;
        if !confirm.confirm(intent, &self.preview, now) {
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
        compact_saved(
            db,
            self.uid,
            plan,
            confirmation,
            run,
            gate,
            access,
            resume,
            decoder,
            budget,
            clock,
            review,
        )
        .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn intent(revision:u64)->Intent {
        Intent{session:SessionId::parse("session").unwrap(),run:RunId::parse("previous").unwrap(),
            maintenance:RunId::parse("maintenance").unwrap(),revision,expires_ms:100}
    }
    #[test]
    fn declining_old_review_preserves_replacement_intent(){
        let old=intent(3);
        let current=intent(5);
        let mut endpoint=Endpoint{uid:1,plan:None,preview:CompactPreview{
            account:"account".into(),session:"session".into(),model:"model".into(),
            maintenance_run:"maintenance".into(),expires_ms:100,occupied_context_tokens:None,
        },revision:5,last_now:10,pending:Some(current.clone())};
        endpoint.reject(&old).unwrap();
        assert!(endpoint.pending()==Some(&current));
        assert_eq!(endpoint.high_water(),5);
        endpoint.reject(&current).unwrap();
        assert!(endpoint.pending().is_none());
        assert_eq!(endpoint.high_water(),6);
        endpoint.reject(&current).unwrap();
        assert_eq!(endpoint.high_water(),6);
    }
}
