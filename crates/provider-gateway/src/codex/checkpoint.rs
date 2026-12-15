//! Durable checkpoint metadata for the existing Codex profile journal.
//! Optional raw thread reference is private journal metadata only; never
//! exported in CheckpointView, IPC, logs or credentials. Restoring it does
//! not restore permission, lease or authentication. Registry, authoritative
//! history, process exit and independent anchor are still mandatory.
use crate::{Billing, Mode, ThreadOrigin, ThreadId, lifecycle::{Digest, sessions::{Segment, NativeRef}}};
use ai_domain::{EvidenceId, RunId};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor { pub sequence: u64, pub tail: Digest }

fn field(h:&mut Sha256,b:&[u8]) {h.update((b.len() as u64).to_le_bytes());h.update(b);}
fn nonzero(d:Digest)->bool{d!=[0;32]}
/// Keep the same canonical projection in journal replay and wire handling.
pub(crate) fn projected_thread_scope(owner:&str,provider:&str,account:&str,profile:Digest,identity:Digest)->Digest{
    let mut h=Sha256::new();h.update(b"rust-ai/codex-thread-projection/v1");
    for b in [owner.as_bytes(),provider.as_bytes(),account.as_bytes(),&profile,&identity]{field(&mut h,b);}
    h.finalize().into()
}
pub(crate) fn projected_thread_digest(scope:Digest,raw:&str)->Option<Digest>{
    if raw.is_empty()||raw.len()>256||raw.chars().any(char::is_control){return None;}
    let mut h=Sha256::new();h.update(b"thread");field(&mut h,&scope);field(&mut h,raw.as_bytes());
    Some(h.finalize().into())
}
fn valid_id(s:&str)->bool{!s.is_empty()&&s.len()<=128&&s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'||b==b'_')}

/// Stable selection identity across a new negotiation and process epoch.
/// Excludes time-limited authorization and negotiated capabilities.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Stamp {
    pub thread:String,pub selection:Digest,pub generation:u64,
    pub workspace:Digest,pub policy:Digest,pub history:Digest,
}
impl Stamp {
    pub(crate) fn from_segment(s:&Segment)->Option<Self>{
        let b=s.thread.binding();let v=b.selection();
        if b.billing()!=Billing::Subscription||v.mode!=Mode::NativeAgent||v.account.provider.as_str()!="codex"||v.account.owner!=v.scope.owner{return None;}
        let mut h=Sha256::new();
        for bytes in [b"rust-ai/codex-checkpoint-selection/v1".as_slice(),v.scope.owner.as_str().as_bytes(),
            v.scope.workspace.as_str().as_bytes(),v.scope.project.as_ref().map_or("",|x|x.as_str()).as_bytes(),
            v.scope.conversation.as_str().as_bytes(),v.account.provider.as_str().as_bytes(),
            v.account.account.as_str().as_bytes(),v.model.as_str().as_bytes(),v.effort.as_ref().map_or("",|x|x.as_str()).as_bytes(),
            s.thread.id().as_str().as_bytes()] {field(&mut h,bytes);}
        match s.thread.origin(){
            ThreadOrigin::New=>field(&mut h,b"new"),
            ThreadOrigin::Handoff{previous,review}=>{field(&mut h,b"handoff");field(&mut h,previous.as_str().as_bytes());field(&mut h,review.as_str().as_bytes());}
        }
        let stamp=Self{thread:s.thread.id().as_str().into(),selection:h.finalize().into(),generation:s.generation,
            workspace:s.workspace_revision,policy:s.policy_revision,history:s.history};
        stamp.valid().then_some(stamp)
    }
    pub(crate) fn valid(&self)->bool{valid_id(&self.thread)&&self.generation>0&&[self.selection,self.workspace,self.policy,self.history].into_iter().all(nonzero)}
    pub(crate) fn same_segment(&self,next:&Self)->bool{self.thread==next.thread&&self.selection==next.selection&&self.generation==next.generation&&self.policy==next.policy}
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Claim {pub stamp:Stamp,pub previous:Option<Digest>}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Saved {
    pub stamp:Stamp,pub profile_generation:u64,pub profile:Digest,pub identity:Digest,
    pub release:Digest,pub native:Digest,pub checkpoint:Digest,pub run:String,
    pub mapping_evidence:String,pub terminal_evidence:String,pub checkpoint_evidence:String,
    // Preserve canonical bytes of old records on replay. The field is
    // present only for newly verified projected threads.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub(crate) wire_thread:Option<String>,
    /// Optional commitment to the intended F01 publication. No message
    /// contents or extra identifiers are written into the journal.
    #[serde(default,skip_serializing_if="Option::is_none")]
    pub(crate) local_transcript:Option<Digest>,
}
impl Saved {
    pub(crate) fn valid(&self)->bool{
        self.stamp.valid()&&self.profile_generation>0&&[self.profile,self.identity,self.release,self.native,self.checkpoint].into_iter().all(nonzero)
            &&self.local_transcript.is_none_or(|d|nonzero(d)&&self.wire_thread.is_some())
            &&valid_id(&self.run)&&[&self.mapping_evidence,&self.terminal_evidence,&self.checkpoint_evidence].into_iter().all(|s|valid_id(s))
            &&self.mapping_evidence!=self.terminal_evidence&&self.mapping_evidence!=self.checkpoint_evidence&&self.terminal_evidence!=self.checkpoint_evidence
    }
    pub(crate) fn wire_matches(&self,owner:&str,provider:&str,account:&str)->bool{
        self.wire_thread.as_ref().is_none_or(|raw| {
            let scope=projected_thread_scope(owner,provider,account,self.profile,self.identity);
            projected_thread_digest(scope,raw)==Some(self.native)
        })
    }
    pub(crate) fn mapping(&self)->Option<NativeRef>{
        Some(NativeRef{thread:ThreadId::parse(&self.stamp.thread).ok()?,native:self.native,profile:self.profile,identity:self.identity,
            checkpoint:self.checkpoint,history:self.stamp.history,evidence:EvidenceId::parse(&self.mapping_evidence).ok()?})
    }
}
/// Read-only metadata; never a grant or raw provider identifier.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct CheckpointView {
    pub thread:ThreadId,pub segment_generation:u64,pub profile_generation:u64,
    pub workspace_revision:Digest,pub policy_revision:Digest,pub history:Digest,
    pub profile:Digest,pub identity:Digest,pub release:Digest,pub native:Digest,pub checkpoint:Digest,pub last_run:RunId,
    /// Principal-local only. Never expose in account pickers or IPC.
    pub local_transcript:Option<Digest>,
}
impl Saved {
    pub(crate) fn view(&self)->Option<CheckpointView>{Some(CheckpointView{
        thread:ThreadId::parse(&self.stamp.thread).ok()?,segment_generation:self.stamp.generation,profile_generation:self.profile_generation,
        workspace_revision:self.stamp.workspace,policy_revision:self.stamp.policy,history:self.stamp.history,profile:self.profile,
        identity:self.identity,release:self.release,native:self.native,checkpoint:self.checkpoint,last_run:RunId::parse(&self.run).ok()?,local_transcript:self.local_transcript,
    })}
}
/// Fresh principal observation, not an incoming provider/IPC assertion.
/// The anchor must come from an independent monotonic authority, not the
/// same file being reopened. A mismatch blocks recovery, not rollback.
pub struct RestoreReview {
    pub anchor:Anchor,pub generation:u64,pub profile:Digest,pub identity:Digest,pub release:Digest,
    pub last_run:RunId,pub checkpoint:Digest,pub evidence:EvidenceId,pub observed_ms:u64,pub expires_ms:u64,
    pub confirmed:bool,pub ownership_verified:bool,pub history_verified:bool,
    pub no_unresolved_effects:bool,pub no_live_workers:bool,pub registry_verified:bool,
    pub current_segment_verified:bool,pub local_session_live:bool,pub read_only_profile_verified:bool,
}
