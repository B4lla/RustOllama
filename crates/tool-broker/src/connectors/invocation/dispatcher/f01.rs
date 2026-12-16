//! Adapter for the canonical F01 tool journal (migrations 0018,0031,0032).
//! This module does not open a second database, create a migration, or turn
//! a metadata reservation into authority. The F01 daemon must implement
//! Backend over its existing leased Instance and independently authenticate
//! the actor, live run/session, exact connector catalog and F18 stop fence.
//! Run on a dedicated blocking host thread; backend may call async F01 APIs
//! through its own serialized worker. Never hold a SQLite transaction across I/O.
use super::{Intent, Journal, JournalError, Output, Permissions, Scope, RunId};
use crate::{Action, Decision, connectors::Binding, connectors::invocation::Outcome};
use ai_domain::SessionId;
use sha2::{Digest,Sha256};

type Result<T> = std::result::Result<T, JournalError>;

/// F01 session IDs are NOT conversation IDs; installation and tool IDs
/// need not match connector/name. Resolve them from authoritative metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Projection {
    pub scope: Scope,
    pub run: RunId,
    pub session: SessionId,
    pub binding: Binding,
    pub installation_id: String,
    pub account_id: String,
    pub account_epoch: u64,
    pub catalog_no: u64,
    pub activation_version: u64,
    pub exposure_version: u64,
    pub tool_id: String,
    pub policy_hash: [u8;32],
    pub workspace_revision: Option<[u8;32]>,
    pub permission_revision: u64,
    pub actor_ref: String,
}

/// Complete identity of the durable F01 declaration. No raw args, tokens,
/// output values, endpoint, or grant. Fields are metadata, not capabilities.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reservation {
    pub intent: Intent,
    pub live: Projection,
    pub call_id: String,
    pub idempotency_key: String,
    pub approval_id: String,
    pub created_ms: u64,
    pub dispatch_ms: u64,
}
fn id(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 &&
        s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_'|b'-'))
}
fn nonzero(h: &[u8;32]) -> bool { *h != [0;32] }
fn hex(hash: [u8;32]) -> String {
    use std::fmt::Write;
    let mut s = String::with_capacity(64);
    for b in hash { let _ = write!(s, "{b:02x}"); }
    s
}
impl Reservation {
    fn new(intent: &Intent, binding: &Binding, live: Projection, args: &str, now: u64) -> Result<Self> {
        let r = &intent.review;
        if r.request.scope != intent.scope || live.scope != intent.scope || live.run != intent.run
            || &live.binding != binding || intent.scope.conversation.is_none()
            || binding.key.connector != intent.key.connector || binding.key.account != intent.key.account
            || binding.target_sha256 != intent.target_sha256
            || live.permission_revision != intent.permission_revision
            || binding.policy_revision == 0 || !nonzero(&binding.manifest_sha256)
            || [live.account_epoch,live.catalog_no,live.activation_version,live.exposure_version].contains(&0)
            || ![&live.installation_id,&live.account_id,&live.tool_id,&live.actor_ref].iter().all(|v|id(v))
            || ![&r.request.fingerprint,&r.schema_sha256,&r.arguments_sha256,&intent.target_sha256,&live.policy_hash].iter().all(|h|nonzero(h))
            || live.workspace_revision.as_ref().is_some_and(|h|!nonzero(h))
            || r.id == 0 || r.turn == 0 || args.is_empty() || args.len() > 64*1024
            || <[u8;32]>::from(Sha256::digest(args.as_bytes())) != r.arguments_sha256
            || intent.approval_issued_ms > now || now >= intent.approval_expires_ms
            || intent.approval_expires_ms > r.deadline_ms
            || intent.approval_expires_ms.saturating_sub(intent.approval_issued_ms) > 300_000
            || r.deadline_ms > i64::MAX as u64 {
            return Err(JournalError);
        }
        let fingerprint = hex(r.request.fingerprint);
        Ok(Self { intent:intent.clone(), live, call_id:format!("call_{fingerprint}"),
            idempotency_key:format!("mcp_{fingerprint}"), approval_id:format!("approval_{fingerprint}"),
            created_ms:intent.approval_issued_ms, dispatch_ms:now })
    }
}

/// The implementation must use the single F01 authoritative journal:
/// - resolve through local owner/run_session, current_connector_call_spec,
///   evaluated tool policy and authenticated actor, never model-provided IDs;
/// - reserve through record_connector_tool_intent/decision and
///   reserve_connector_dispatch (reject existing identity; partial commit
///   stays blocked); validate args against actual immutable CAS schema;
/// - check live F01 policy/catalog/run plus F18 credential/stop authority;
/// - append exact Unknown or terminal event with independent host evidence.
/// A successful reserve is necessary but NOT sufficient for network/OS I/O.
pub trait Backend {
    fn permissions(&self, scope: &Scope) -> Result<Permissions>;
    fn replace_permissions(&mut self, expected: u64, next: &Permissions) -> Result<()>;
    /// Across runs of the exact conversation, including abandoned reservations.
    fn clear(&self, scope: &Scope) -> Result<bool>;
    fn resolve(&mut self, intent: &Intent, binding: &Binding, now: u64) -> Result<Projection>;
    fn reserve(&mut self, reservation: &Reservation, canonical_args: &str) -> Result<()>;
    fn active(&self, reservation: &Reservation, now: u64) -> Result<()>;
    /// May be called after partial writes, or after a terminal-write error.
    /// Must never overwrite a verified terminal event or invent a dispatch.
    fn unknown(&mut self, reservation: &Reservation, now: u64) -> Result<()>;
    fn terminal(&mut self, reservation: &Reservation, output: &Output, now: u64) -> Result<()>;
    /// Ambiguous is not a successful/failed/cancelled classification. F01
    /// lacks that terminal enum; independent reconciliation must classify or
    /// leave Unknown retained. No inferred terminal classification here.
    fn reconcile(&mut self, reservation: &Reservation, output: &Output, now: u64) -> Result<()>;
    fn deliver(&self, scope: &Scope, run: &RunId, fingerprint: [u8;32], now: u64) -> Result<()>;
}

pub struct F01Journal<B> {
    scope: Scope,
    backend: B,
    active: Option<Reservation>,
}
impl<B: Backend> F01Journal<B> {
    pub fn new(scope: Scope, backend: B) -> Result<Self> {
        if scope.conversation.is_none() { return Err(JournalError); }
        let permissions = backend.permissions(&scope)?;
        if permissions.anchor().owner != scope.owner || permissions.anchor().workspace != scope.workspace {
            return Err(JournalError);
        }
        Ok(Self { scope, backend, active:None })
    }
    fn check(&self, scope: &Scope) -> Result<()> {
        if scope != &self.scope { return Err(JournalError); }
        Ok(())
    }
    fn exact(&self, intent: &Intent) -> Result<&Reservation> {
        self.check(&intent.scope)?;
        self.active.as_ref().filter(|r|&r.intent==intent).ok_or(JournalError)
    }
}
impl<B: Backend> Journal for F01Journal<B> {
    fn load_permissions(&self, scope: &Scope) -> Result<Permissions> {
        self.check(scope)?;
        let p = self.backend.permissions(scope)?;
        if p.anchor().owner != scope.owner || p.anchor().workspace != scope.workspace { return Err(JournalError); }
        Ok(p)
    }
    fn save_permissions(&mut self, expected: u64, next: &Permissions) -> Result<()> {
        if next.anchor().owner != self.scope.owner || next.anchor().workspace != self.scope.workspace
            || expected.checked_add(1) != Some(next.revision()) { return Err(JournalError); }
        self.backend.replace_permissions(expected,next)
    }
    fn is_clear(&self, scope: &Scope) -> Result<bool> {
        self.check(scope)?;
        Ok(self.active.is_none() && self.backend.clear(scope)?)
    }
    // Fail closed on old metadata-only entrypoints: no canonical args/time.
    fn begin(&mut self, _: &Intent) -> Result<()> { Err(JournalError) }
    fn complete(&mut self, _: &Intent, _: &Output) -> Result<()> { Err(JournalError) }
    fn reserve(&mut self, intent: &Intent, binding: &Binding, args: &str, now: u64) -> Result<()> {
        self.check(&intent.scope)?;
        if !self.is_clear(&intent.scope)? { return Err(JournalError); }
        let p = self.load_permissions(&intent.scope)?;
        if p.revision()!=intent.permission_revision
            || p.decide(&intent.scope,&intent.key,intent.review.request.action)==Decision::Deny {
            return Err(JournalError);
        }
        let live = self.backend.resolve(intent,binding,now)?;
        let reservation = Reservation::new(intent,binding,live,args,now)?;
        // Retain exact metadata before durable call so uncertain partial
        // writes cannot be silently retried by this process.
        self.active = Some(reservation.clone());
        self.backend.reserve(&reservation,args)?;
        self.backend.active(&reservation,now)
    }
    fn check_active(&self, intent: &Intent, now: u64) -> Result<()> {
        let r = self.exact(intent)?;
        if now < r.dispatch_ms || now >= intent.approval_expires_ms
            || now >= intent.review.deadline_ms { return Err(JournalError); }
        self.backend.active(r,now)
    }
    fn mark_unknown(&mut self, intent: &Intent, now: u64) -> Result<()> {
        let Some(r) = self.active.as_ref() else { return Err(JournalError); };
        if &r.intent != intent || now < r.dispatch_ms { return Err(JournalError); }
        self.backend.unknown(r,now)
    }
    fn complete_at(&mut self, intent: &Intent, output: &Output, now: u64) -> Result<()> {
        let r = self.exact(intent)?.clone();
        if output.call != intent.review.id || output.fingerprint != intent.review.request.fingerprint
            || output.output_bytes > super::super::MAX_OUTPUT_BYTES || now < r.dispatch_ms {
            return Err(JournalError);
        }
        if output.outcome == Outcome::Ambiguous {
            self.backend.reconcile(&r,output,now)?;
        } else {
            self.check_active(intent,now)?;
            self.backend.terminal(&r,output,now)?;
        }
        self.active = None;
        Ok(())
    }
    fn check_delivery(&self, scope: &Scope, run: &RunId, fingerprint: [u8;32], now: u64) -> Result<()> {
        self.check(scope)?;
        if self.active.is_some() || !nonzero(&fingerprint) { return Err(JournalError); }
        self.backend.deliver(scope,run,fingerprint,now)
    }
}

/// F01 action enum mapping for the daemon adapter. Never accept an action
/// string selected by a model in place of the reviewed action.
pub fn action_code(action: Action) -> &'static str {
    match action {
        Action::Read=>"read", Action::Write=>"write", Action::Execute=>"execute",
        Action::Network=>"network", Action::Credential=>"credential", Action::Delete=>"delete",
        Action::GitMutation=>"git_mutation", Action::Install=>"install",
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{Request,toolset::ToolKey,connectors::{AccountKey,Environment,invocation::Review}};
    use ai_domain::{OwnerId,WorkspaceId,ConversationId};
    fn fixture() -> (Intent,Binding,Projection) {
        let scope=Scope{owner:OwnerId::parse("owner").unwrap(),workspace:WorkspaceId::parse("workspace").unwrap(),
            project:None,conversation:Some(ConversationId::parse("chat").unwrap())};
        let run=RunId::parse("run").unwrap();
        let binding=Binding{key:AccountKey{connector:"stripe".into(),account:"a".into()},
            manifest_sha256:[1;32],target_sha256:[2;32],environment:Environment::Test,policy_revision:1};
        let review=Review{id:1,turn:1,request:Request{scope:scope.clone(),action:Action::Read,fingerprint:[3;32]},
            deadline_ms:200,schema_sha256:[4;32],arguments_sha256:Sha256::digest(b"{}").into()};
        let intent=Intent{scope:scope.clone(),run:run.clone(),key:ToolKey{connector:"stripe".into(),account:"a".into(),
            name:"read".into(),version:"v1".into()},review,target_sha256:[2;32],permission_revision:1,
            approval_issued_ms:100,approval_expires_ms:180};
        let live=Projection{scope,run,session:SessionId::parse("session").unwrap(),binding:binding.clone(),
            installation_id:"install".into(),account_id:"account".into(),account_epoch:1,catalog_no:1,
            activation_version:1,exposure_version:1,tool_id:"read".into(),policy_hash:[5;32],
            workspace_revision:None,permission_revision:1,actor_ref:"local".into()};
        (intent,binding,live)
    }
    #[test]
    fn exact_f01_projection_and_arguments() {
        let (i,b,p)=fixture();
        let r=Reservation::new(&i,&b,p.clone(),"{}",120).unwrap();
        assert_eq!(r.live.session.as_str(),"session");
        assert!(r.call_id.starts_with("call_") && r.call_id.len()==69);
        assert!(Reservation::new(&i,&b,p.clone(),"{ }",120).is_err());
        assert!(Reservation::new(&i,&b,p.clone(),"{}",180).is_err());
        let mut other=p.clone();other.binding.key.account="b".into();
        assert!(Reservation::new(&i,&b,other,"{}",120).is_err());
        let mut other=p;other.account_epoch=0;
        assert!(Reservation::new(&i,&b,other,"{}",120).is_err());
    }
}
