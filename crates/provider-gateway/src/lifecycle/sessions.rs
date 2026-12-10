//! F12b hybrid conversation segments over the existing lifecycle Pool.
//! Host-owned metadata, no credentials, provider transport, persistence,
//! transcript copying or permission inheritance. A reference is not a grant.
use super::{Pool,Error,Admission,AccessReview,Digest,nonzero,WorkerId,State};
use crate::{AccountSnapshot,Negotiated,ThreadBinding,ThreadOrigin,ThreadId,Scope,Billing};
use ai_domain::{EvidenceId,RunId,Support};
use std::collections::{BTreeMap,BTreeSet};

const MAX_CHATS:usize=4096;
const MAX_SEGMENTS:usize=8192;
const MAX_REFS:usize=32;
const MAX_BYTES:u64=256*1024;
const MAX_TTL:u64=60_000;
fn key(s:&Scope)->(String,String,String,String){
    (s.owner.as_str().into(),s.workspace.as_str().into(),
        s.project.as_ref().map_or("",|p|p.as_str()).into(),s.conversation.as_str().into())
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Segment{
    pub thread:ThreadBinding,pub workspace_revision:Digest,pub policy_revision:Digest,
    pub history:Digest,pub generation:u64,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Kind{Switch,Fork,Move}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ContextRef{
    pub source:ThreadId,pub history:Digest,pub digest:Digest,pub bytes:u64,
    pub evidence:EvidenceId,
    /// Host independently reviewed this exact sanitized fragment.
    pub redacted:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Handoff{
    pub source:Segment,pub target:Segment,pub kind:Kind,pub selected:Vec<ContextRef>,
    pub evidence:EvidenceId,pub expires_ms:u64,
    pub confirmed:bool,pub cloud_transfer_confirmed:bool,pub cross_project_confirmed:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Transfer{
    pub source:ThreadId,pub target:ThreadId,pub history:Digest,pub selected:Vec<ContextRef>,
    pub expires_ms:u64,pub evidence:EvidenceId,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Imported{
    pub transfer:Transfer,pub materialized_history:Digest,pub evidence:EvidenceId,
    pub exact_fragments_verified:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct NativeRef{
    pub thread:ThreadId,pub native:Digest,pub profile:Digest,pub identity:Digest,
    pub checkpoint:Digest,pub history:Digest,pub evidence:EvidenceId,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ResumeReview{
    pub segment:Segment,pub native:NativeRef,pub evidence:EvidenceId,pub expires_ms:u64,
    pub official_ownership_verified:bool,pub no_unresolved_effects:bool,pub confirmed:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ChatView{
    pub current:Segment,pub visible:bool,pub awaiting_context:bool,
}
struct Chat{current:Segment,visible:bool}
pub struct Book{
    epoch:Digest,now:u64,chats:BTreeMap<(String,String,String,String),Chat>,
    segments:BTreeMap<String,Segment>,pending:BTreeMap<String,Transfer>,
    native:BTreeMap<String,NativeRef>,evidence:BTreeSet<String>,
}
impl Book{
    pub fn new(epoch:Digest,now:u64)->Result<Self,Error>{
        if !nonzero(epoch){return Err(Error::Invalid);}
        Ok(Self{epoch,now,chats:BTreeMap::new(),segments:BTreeMap::new(),pending:BTreeMap::new(),
            native:BTreeMap::new(),evidence:BTreeSet::new()})
    }
    fn clock(&mut self,p:&mut Pool,now:u64)->Result<(),Error>{
        if p.epoch!=self.epoch{return Err(Error::Stale);}
        if now<self.now{return Err(Error::Clock);}
        p.advance(now)?;self.now=now;Ok(())
    }
    fn fresh(&self,e:&EvidenceId)->Result<(),Error>{
        if self.evidence.contains(e.as_str()){return Err(Error::Evidence);}
        if self.evidence.len()>=32768{return Err(Error::Limit);}Ok(())
    }
    fn remember(&mut self,e:EvidenceId){self.evidence.insert(e.as_str().into());}
    fn scope(s:&Segment)->&Scope{&s.thread.binding().selection().scope}
    fn valid(s:&Segment)->bool{
        s.generation>0&&[s.workspace_revision,s.policy_revision,s.history].into_iter().all(nonzero)
    }
    fn current(&self,s:&Segment)->bool{
        self.chats.get(&key(Self::scope(s))).is_some_and(|c|&c.current==s)
    }
    fn quiet(p:&Pool,s:&Scope)->bool{
        !p.workers.values().any(|w|&w.thread.binding().selection().scope==s)
            && !p.retired.values().any(|r|r.reconciliation.is_none()&&&r.thread.binding().selection().scope==s)
    }
    fn available(&self,s:&Segment)->Result<(),Error>{
        if !Self::valid(s)||self.segments.contains_key(s.thread.id().as_str()){return Err(Error::Stale);}
        if self.segments.len()>=MAX_SEGMENTS{return Err(Error::Limit);}Ok(())
    }
    /// Historical chats are metadata only; opening one never starts a worker.
    pub fn register(&mut self,p:&mut Pool,now:u64,s:Segment,evidence:EvidenceId,confirmed:bool)->Result<(),Error>{
        self.clock(p,now)?;self.fresh(&evidence)?;
        if !confirmed||!matches!(s.thread.origin(),ThreadOrigin::New)||s.generation!=1{return Err(Error::Denied);}
        self.available(&s)?;
        let k=key(Self::scope(&s));
        if self.chats.contains_key(&k)||!Self::quiet(p,Self::scope(&s)){return Err(Error::State);}
        if self.chats.len()>=MAX_CHATS{return Err(Error::Limit);}
        self.segments.insert(s.thread.id().as_str().into(),s.clone());
        self.chats.insert(k,Chat{current:s,visible:false});self.remember(evidence);Ok(())
    }
    pub fn visible(&mut self,scope:&Scope,visible:bool)->Result<(),Error>{
        self.chats.get_mut(&key(scope)).ok_or(Error::Stale)?.visible=visible;Ok(())
    }
    pub fn view(&self,scope:&Scope)->Option<ChatView>{
        let c=self.chats.get(&key(scope))?;
        Some(ChatView{current:c.current.clone(),visible:c.visible,awaiting_context:self.pending.contains_key(c.current.thread.id().as_str())})
    }
    /// Explicit segment change. Source history remains immutable and is
    /// not implicitly sent to the destination. Move is a new segment in
    /// another scope, not an in-place reparenting of provider state.
    pub fn handoff(&mut self,p:&mut Pool,now:u64,r:Handoff)->Result<Option<Transfer>,Error>{
        self.clock(p,now)?;self.fresh(&r.evidence)?;
        if !r.confirmed||now>=r.expires_ms||r.expires_ms-now>MAX_TTL{return Err(Error::Denied);}
        if !self.current(&r.source)||self.pending.contains_key(r.source.thread.id().as_str())
            ||!Self::quiet(p,Self::scope(&r.source)){return Err(Error::State);}
        self.available(&r.target)?;
        let src=Self::scope(&r.source);let dst=Self::scope(&r.target);
        if src.owner!=dst.owner{return Err(Error::Denied);}
        if (src.workspace!=dst.workspace||src.project!=dst.project)&&!r.cross_project_confirmed{return Err(Error::Denied);}
        if !matches!(r.target.thread.origin(),ThreadOrigin::Handoff{previous,review}
            if previous==r.source.thread.id()&&review==&r.evidence){return Err(Error::Stale);}
        if !Self::quiet(p,dst){return Err(Error::State);}
        match r.kind{
            Kind::Switch if src==dst&&r.target.generation==r.source.generation.checked_add(1).ok_or(Error::Overflow)?=>{},
            Kind::Fork|Kind::Move if src!=dst&&r.target.generation==1&&!self.chats.contains_key(&key(dst))=>{
                if self.chats.len()>=MAX_CHATS{return Err(Error::Limit);}
            },
            _=>return Err(Error::Invalid),
        }
        if r.selected.len()>MAX_REFS{return Err(Error::Limit);}
        if !r.selected.is_empty()&&r.target.thread.binding().billing()!=Billing::Local&&!r.cloud_transfer_confirmed{return Err(Error::Denied);}
        let mut bytes=0u64;let mut unique=BTreeSet::new();
        for f in &r.selected{
            if &f.source!=r.source.thread.id()||f.history!=r.source.history||!nonzero(f.digest)
                ||!f.redacted||f.bytes==0||!unique.insert(f.digest){return Err(Error::Evidence);}
            bytes=bytes.checked_add(f.bytes).ok_or(Error::Limit)?;
        }
        if bytes>MAX_BYTES{return Err(Error::Limit);}
        let transfer=(!r.selected.is_empty()).then(||Transfer{source:r.source.thread.id().clone(),target:r.target.thread.id().clone(),
            history:r.target.history,selected:r.selected.clone(),expires_ms:r.expires_ms,evidence:r.evidence.clone()});
        let k=key(dst);let visible=self.chats.get(&k).is_some_and(|c|c.visible);
        if r.kind==Kind::Move{self.chats.remove(&key(src));}
        if let Some(t)=&transfer{self.pending.insert(t.target.as_str().into(),t.clone());}
        self.segments.insert(r.target.thread.id().as_str().into(),r.target.clone());
        self.chats.insert(k,Chat{current:r.target,visible});self.remember(r.evidence);Ok(transfer)
    }
    /// No prompt may be sent until selected fragments were materialized
    /// exactly in the new segment. No automatic replay after expiration.
    pub fn imported(&mut self,p:&mut Pool,now:u64,r:Imported)->Result<(),Error>{
        self.clock(p,now)?;self.fresh(&r.evidence)?;
        if self.pending.get(r.transfer.target.as_str())!=Some(&r.transfer)||now>=r.transfer.expires_ms{
            return Err(Error::Stale);
        }
        if !r.exact_fragments_verified||r.materialized_history!=r.transfer.history{return Err(Error::Evidence);}
        self.pending.remove(r.transfer.target.as_str());self.remember(r.evidence);Ok(())
    }
    /// Explicitly discard an unmaterialized/expired transfer, never claim
    /// the target contains it. Create a different history checkpoint.
    pub fn discard_transfer(&mut self,p:&mut Pool,now:u64,s:&Segment,new_history:Digest,evidence:EvidenceId,confirmed:bool)->Result<Segment,Error>{
        self.clock(p,now)?;self.fresh(&evidence)?;
        if !confirmed||!nonzero(new_history)||new_history==s.history||!self.current(s)
            ||!self.pending.contains_key(s.thread.id().as_str())||!Self::quiet(p,Self::scope(s)){return Err(Error::Denied);}
        let mut updated=s.clone();updated.history=new_history;
        self.pending.remove(s.thread.id().as_str());self.segments.insert(s.thread.id().as_str().into(),updated.clone());
        self.chats.get_mut(&key(Self::scope(s))).ok_or(Error::State)?.current=updated.clone();
        self.remember(evidence);Ok(updated)
    }
    /// Bind host-observed native session only to its exact running worker.
    /// No native ID string or account secret is retained.
    pub fn bind_native(&mut self,p:&mut Pool,now:u64,s:&Segment,worker:WorkerId,n:NativeRef)->Result<(),Error>{
        self.clock(p,now)?;self.fresh(&n.evidence)?;
        if !self.current(s)||&n.thread!=s.thread.id()||n.history!=s.history
            ||![n.native,n.profile,n.identity,n.checkpoint].into_iter().all(nonzero){return Err(Error::Stale);}
        let w=p.worker(worker)?;
        if w.thread!=s.thread||!matches!(w.state,State::Running(_))||w.uncertain
            ||w.review.profile_root!=n.profile||w.review.native_identity!=n.identity{return Err(Error::Isolation);}
        if self.native.values().any(|old|old.thread!=n.thread&&old.native==n.native){return Err(Error::Isolation);}
        if self.native.get(n.thread.as_str()).is_some_and(|old|old.native!=n.native||old.profile!=n.profile||old.identity!=n.identity){
            return Err(Error::Isolation);
        }
        self.remember(n.evidence.clone());self.native.insert(n.thread.as_str().into(),n);Ok(())
    }
    /// Admission uses the existing Pool and requires explicit exact native
    /// ownership/checkpoint review before reopening a known native thread.
    pub fn admit(&mut self,p:&mut Pool,now:u64,s:&Segment,run:RunId,review:AccessReview,
        account:&AccountSnapshot,negotiated:&Negotiated,resume:Option<ResumeReview>,confirmed:bool)->Result<Admission,Error>{
        self.clock(p,now)?;
        if !self.current(s)||self.pending.contains_key(s.thread.id().as_str())||review.policy_revision!=s.policy_revision
            ||&review.binding!=s.thread.binding(){return Err(Error::Stale);}
        match (self.native.get(s.thread.id().as_str()),&resume){
            (Some(n),Some(r))=>{
                self.fresh(&r.evidence)?;
                if &r.segment!=s||&r.native!=n||n.profile!=review.profile_root||n.identity!=review.native_identity
                    ||n.history!=s.history||now>=r.expires_ms||r.expires_ms-now>MAX_TTL
                    ||!r.confirmed||!r.official_ownership_verified||!r.no_unresolved_effects
                    ||s.thread.binding().capabilities().resume!=Support::Supported{return Err(Error::Denied);}
            },
            (None,None)=>{
                // After any prior native run, absence of a verified native
                // mapping is uncertainty, not permission to start fresh.
                if s.thread.binding().billing()!=Billing::Local&&p.threads.contains_key(s.thread.id().as_str()){
                    return Err(Error::State);
                }
            },
            _=>return Err(Error::Stale),
        }
        let admission=p.admit(now,run,s.thread.clone(),review,account,negotiated,confirmed)?;
        if let Some(r)=resume{self.remember(r.evidence);}
        Ok(admission)
    }
}
