//! Native ID projection for one reviewed Codex connection/turn. Stable
//! thread references are scoped to the exact account/profile; reuse of
//! the same raw thread in another local chat must not produce an alias.
//! Turn references are additionally scoped to local thread/connection/run.
//! Raw turn identifiers remain in memory. A verified raw thread reference
//! may be persisted only inside the private anchored checkpoint journal,
//! never in UI/logs/IPC or credential material.
//! Mapping is not authentication. Thread ownership and configuration must
//! still be independently verified by the inner host and transport.
use super::{Host,Method,checked_id,Error,NativeThreadRef,NativeTurnRef,approvals,auto_compact,
    events,file_changes,history_text,threads,auth_events::{ActiveReview,Fault},journal_host};
use crate::{ThreadBinding,codex::{ConnectionId,profile_journal::{SelectionReview,ParkReview,ParkExitReview,Error as JournalError}},
    lifecycle::{Digest,Lease,AccessReview,View,sessions::Segment,dispatch::transport::approval::Challenge}};
#[cfg(any(windows,target_os="linux"))]
use crate::lifecycle::process::{self,admission,retirement,reuse::Retention};
use ai_domain::{EvidenceId,RunId};
use sha2::{Digest as _,Sha256};

fn hash(domain:&[u8],fields:&[&[u8]])->Digest{
    let mut h=Sha256::new();h.update(domain);
    for f in fields{h.update((f.len() as u64).to_le_bytes());h.update(f);}
    h.finalize().into()
}
fn hex(d:Digest)->String{d.iter().map(|b|format!("{b:02x}")).collect()}
/// Decode the canonical projected identifier to the native mapping digest.
/// This is not a proof of ownership; use only with verified thread evidence.
pub fn mapping_digest(id:&NativeThreadRef)->Result<Digest,Error>{
    let s=id.as_str().strip_prefix("ct-").ok_or(Error::Correlation)?;
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){
        return Err(Error::Correlation);
    }
    let mut digest=[0;32];
    for (i,b) in digest.iter_mut().enumerate(){
        *b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_|Error::Correlation)?;
    }
    if digest==[0;32]{return Err(Error::Correlation);}
    Ok(digest)
}
pub struct Projection{
    thread_scope:Digest,turn_scope:Digest,
    thread:Option<(String,NativeThreadRef)>,turn:Option<(String,NativeTurnRef)>,
    expected:Option<NativeThreadRef>,verified:bool,blocked:bool,
    binding:ThreadBinding,connection:ConnectionId,run:RunId,
    profile:Digest,identity:Digest,release:Digest,policy:Digest,
}
impl Projection{
    pub fn new(selection:&SelectionReview,binding:&ThreadBinding,connection:ConnectionId,
        expected:Option<NativeThreadRef>)->Result<Self,Error>{
        let b=binding.binding().selection();
        if b.scope!=selection.scope||b.account!=selection.snapshot.key
            ||selection.scope.owner!=selection.snapshot.key.owner||selection.generation==0
            ||[selection.profile,selection.identity,selection.release,selection.policy].contains(&[0;32]){
            return Err(Error::Correlation);
        }
        let thread_scope=crate::codex::checkpoint::projected_thread_scope(
            b.scope.owner.as_str(),b.account.provider.as_str(),b.account.account.as_str(),
            selection.profile,selection.identity);
        let turn_scope=hash(b"rust-ai/codex-turn-projection/v1",&[&thread_scope,
            binding.id().as_str().as_bytes(),connection.as_str().as_bytes(),
            selection.run.as_str().as_bytes(),&selection.generation.to_le_bytes()]);
        Ok(Self{thread_scope,turn_scope,thread:None,turn:None,expected,verified:false,blocked:false,
            binding:binding.clone(),connection,run:selection.run.clone(),profile:selection.profile,
            identity:selection.identity,release:selection.release,policy:selection.policy})
    }
    fn healthy(&self)->Result<(),Error>{if self.blocked{Err(Error::Correlation)}else{Ok(())}}
    fn reject<T>(&mut self)->Result<T,Error>{self.blocked=true;Err(Error::Correlation)}
    pub fn thread(&mut self,raw:&str)->Result<NativeThreadRef,Error>{
        self.healthy()?;checked_id(raw)?;
        if let Some((saved,id))=&self.thread{
            return if saved==raw{Ok(id.clone())}else{self.reject()};
        }
        let digest=crate::codex::checkpoint::projected_thread_digest(self.thread_scope,raw).ok_or(Error::Decode)?;
        let id=NativeThreadRef::parse(&format!("ct-{}",hex(digest)))
            .map_err(|_|Error::Decode)?;
        if self.expected.as_ref().is_some_and(|e|e!=&id){return self.reject();}
        self.thread=Some((raw.into(),id.clone()));Ok(id)
    }
    pub fn verify_thread(&mut self,review:&threads::Review,raw:&str)->Result<NativeThreadRef,Error>{
        self.healthy()?;
        if review.binding!=self.binding||review.connection!=self.connection||review.lease.run!=self.run
            ||review.release!=self.release||review.native_identity!=self.identity||review.policy_revision!=self.policy
            ||review.resume.as_ref().map(|(id,_)|id)!=self.expected.as_ref()
            ||review.resume.as_ref().is_some_and(|(_,wire)|wire!=raw){
            return self.reject();
        }
        let id=self.thread(raw)?;
        self.verified=true;Ok(id)
    }
    pub fn turn(&mut self,raw:&str)->Result<NativeTurnRef,Error>{
        self.healthy()?;checked_id(raw)?;
        if !self.verified{return self.reject();}
        if let Some((saved,id))=&self.turn{return if saved==raw{Ok(id.clone())}else{self.reject()};}
        let id=NativeTurnRef::parse(&format!("cv-{}",hex(hash(b"turn",&[&self.turn_scope,raw.as_bytes()]))))
            .map_err(|_|Error::Decode)?;
        self.turn=Some((raw.into(),id.clone()));Ok(id)
    }
    pub fn wire_turn(&self,id:&NativeTurnRef)->Result<String,Error>{
        self.healthy()?;
        self.turn.as_ref().filter(|(_,r)|r==id).map(|(raw,_)|raw.clone()).ok_or(Error::Correlation)
    }
    pub fn wire_thread(&self,id:&NativeThreadRef)->Result<String,Error>{
        self.healthy()?;
        if !self.verified{return Err(Error::Correlation);}
        self.thread.as_ref().filter(|(_,r)|r==id).map(|(raw,_)|raw.clone()).ok_or(Error::Correlation)
    }
    fn pair(&self,thread:&NativeThreadRef,turn:&NativeTurnRef)->Result<(),Error>{
        self.wire_thread(thread)?;self.wire_turn(turn)?;Ok(())
    }
    fn active(&self,r:&ActiveReview<'_>)->Result<(),Error>{
        self.healthy()?;
        if r.lease.run!=self.run||r.connection!=&self.connection||r.thread!=&self.binding
            ||r.profile!=self.profile||r.identity!=self.identity||r.release!=self.release||r.policy!=self.policy{
            return Err(Error::Correlation);
        }
        Ok(())
    }
}
/// Concrete mapping adapter; the inner authority continues to provide
/// independently reviewed configuration, effect, quota and exit evidence.
/// Mapping never replaces durable evidence persistence.
pub struct Projected<'a,A>{inner:&'a mut A,projection:Projection}
impl<'a,A> Projected<'a,A>{
    pub fn new(inner:&'a mut A,projection:Projection)->Self{Self{inner,projection}}
}
impl<A:Host> Host for Projected<'_,A>{
    fn review_active_authentication(&mut self,r:&ActiveReview<'_>)->Result<(),Error>{
        self.projection.active(r)?;self.inner.review_active_authentication(r)
    }
    fn fence_active_authentication(&mut self,r:&ActiveReview<'_>,fault:Fault)->Result<(),Error>{
        // Failure in mapping must not suppress central interruption.
        self.projection.blocked=true;self.inner.fence_active_authentication(r,fault)
    }
    fn thread(&mut self,raw:&str)->Result<NativeThreadRef,Error>{self.projection.thread(raw)}
    fn turn(&mut self,raw:&str)->Result<NativeTurnRef,Error>{self.projection.turn(raw)}
    fn delta(&mut self,method:Method,thread:&NativeThreadRef,turn:&NativeTurnRef,item:&str,text:&str)->Result<EvidenceId,Error>{
        self.projection.pair(thread,turn)?;self.inner.delta(method,thread,turn,item,text)
    }
    fn telemetry_evidence(&mut self,method:Method)->Result<EvidenceId,Error>{
        self.projection.healthy()?;self.inner.telemetry_evidence(method)
    }
    fn quota_identity_verified(&mut self,identity:Digest,wire_account:Option<&str>)->bool{
        self.projection.healthy().is_ok()&&identity==self.projection.identity&&self.inner.quota_identity_verified(identity,wire_account)
    }
    fn quota_read_evidence(&mut self)->Result<EvidenceId,Error>{self.projection.healthy()?;self.inner.quota_read_evidence()}
    fn observe_auto_compaction(&mut self,r:&auto_compact::Review,e:auto_compact::Expected,n:&NativeThreadRef,wire:&str,now:u64)->Result<auto_compact::Effective,Error>{
        if self.projection.wire_thread(n)?!=wire{return Err(Error::Correlation);}
        self.inner.observe_auto_compaction(r,e,n,wire,now)
    }
    fn review_history_message(&mut self,r:&history_text::Review,v:history_text::MessageView<'_>)->Result<Option<String>,Error>{
        self.projection.healthy()?;self.inner.review_history_message(r,v)
    }
    fn review_approval(&mut self,v:approvals::View<'_>)->Result<approvals::EffectReview,Error>{
        self.projection.healthy()?;self.inner.review_approval(v)
    }
    fn revalidate_approval(&mut self,c:&Challenge,now:u64)->Result<(),Error>{
        self.projection.healthy()?;self.inner.revalidate_approval(c,now)
    }
    fn turn_diff(&mut self,t:&NativeThreadRef,u:&NativeTurnRef,d:&str)->Result<EvidenceId,Error>{
        self.projection.pair(t,u)?;self.inner.turn_diff(t,u,d)
    }
    fn verify_thread(&mut self,r:&threads::Review,v:threads::View<'_>)->Result<EvidenceId,Error>{
        let raw=v.wire_id.to_owned();
        let proof=self.inner.verify_thread(r,v)?;
        self.projection.verify_thread(r,&raw)?;Ok(proof)
    }
    fn verify_write_profile(&mut self,r:&threads::WriteReview,v:threads::WriteView<'_>)->Result<EvidenceId,Error>{
        self.projection.healthy()?;self.inner.verify_write_profile(r,v)
    }
    fn file_change(&mut self,t:&NativeThreadRef,u:&NativeTurnRef,v:file_changes::View<'_>)->Result<EvidenceId,Error>{
        self.projection.pair(t,u)?;self.inner.file_change(t,u,v)
    }
    fn wire_turn(&mut self,t:&NativeTurnRef)->Result<String,Error>{self.projection.wire_turn(t)}
    fn item(&mut self,t:&NativeThreadRef,u:&NativeTurnRef,v:events::ItemView<'_>)->Result<EvidenceId,Error>{
        self.projection.pair(t,u)?;self.inner.item(t,u,v)
    }
}
#[cfg(any(windows,target_os="linux"))]
impl<A:admission::Authority> admission::Authority for Projected<'_,A>{
    fn revalidate(&mut self,s:&SelectionReview,g:&Segment,a:&AccessReview,now:u64)->Result<(),process::Error>{
        if s.run!=self.projection.run||g.thread!=self.projection.binding||s.profile!=self.projection.profile
            ||s.identity!=self.projection.identity||s.policy!=self.projection.policy||s.release!=self.projection.release{
            return Err(process::Error::Review);
        }
        self.inner.revalidate(s,g,a,now)
    }
}
#[cfg(any(windows,target_os="linux"))]
impl<A:journal_host::Authority> journal_host::Authority for Projected<'_,A>{
    fn projected_native_digest(&mut self,thread:&NativeThreadRef)->Result<Option<Digest>,Error>{
        self.projection.wire_thread(thread)?;
        Ok(Some(mapping_digest(thread)?))
    }
    fn projected_wire_thread(&mut self)->Result<Option<String>,Error>{
        let id=self.projection.thread.as_ref().ok_or(Error::Correlation)?.1.clone();
        Ok(Some(self.projection.wire_thread(&id)?))
    }
    fn review_park(&mut self,r:&Retention,g:u64,now:u64)->Result<ParkReview,Error>{
        self.projection.healthy()?;self.inner.review_park(r,g,now)
    }
    fn review_successor(&mut self,_:&Retention,_:&Lease,_:u64,_:u64)->Result<(SelectionReview,ParkReview),Error>{
        // A successor needs a new broker grant and a new connection/turn
        // projection. Do not silently inherit this run's mapping.
        Err(Error::Unsupported)
    }
    fn interruption_evidence(&mut self,r:&ActiveReview<'_>,f:Fault)->Result<EvidenceId,Error>{
        self.inner.interruption_evidence(r,f)
    }
}
#[cfg(any(windows,target_os="linux"))]
impl<A:retirement::Host> retirement::Host for Projected<'_,A>{
    fn verify_revocation(&mut self,r:&retirement::RevocationReview,now:u64)->Result<(),process::Error>{
        self.inner.verify_revocation(r,now)
    }
    fn fence_evidence(&mut self,w:&View,now:u64)->Result<EvidenceId,process::Error>{self.inner.fence_evidence(w,now)}
    fn review_exit(&mut self,s:&process::ExitScope,d:process::DirectExit,now:u64)->Result<process::ExitReview,process::Error>{
        self.inner.review_exit(s,d,now)
    }
}
#[cfg(any(windows,target_os="linux"))]
impl<A:retirement::RetainedExitAuthority> retirement::RetainedExitAuthority for Projected<'_,A>{
    fn review_retained_exit(&mut self,r:&Retention,g:u64,d:process::DirectExit,p:&EvidenceId,now:u64)->Result<ParkExitReview,JournalError>{
        self.inner.review_retained_exit(r,g,d,p,now)
    }
}

#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    use crate::{AccountId,AccountKey,AccountSnapshot,AccountState,Billing,Binding,Capabilities,
        Mode,ModelId,Negotiated,NegotiationId,ProviderId,Scope,Selection,ThreadId,ThreadOrigin};
    use ai_domain::{ConversationId,OwnerId,Version,WorkspaceId,Support};
    fn fixture(chat:&str,account:&str,connection:&str,run:&str)->(Projection,threads::Review){
        let owner=OwnerId::parse("owner").unwrap();
        let scope=Scope{owner:owner.clone(),workspace:WorkspaceId::parse("ws").unwrap(),
            project:None,conversation:ConversationId::parse(chat).unwrap()};
        let key=AccountKey{owner,provider:ProviderId::parse("codex").unwrap(),account:AccountId::parse(account).unwrap()};
        let model=ModelId::parse("model").unwrap();
        let snapshot=AccountSnapshot{key:key.clone(),scope:scope.clone(),state:AccountState::Active,
            billing:Billing::Subscription,valid_until_ms:1000};
        let n=Negotiated{account:key.clone(),model:model.clone(),revision:NegotiationId::parse("rev").unwrap(),
            contract:Version::V1,valid_until_ms:1000,
            capabilities:Capabilities{agent:Support::Supported,..Capabilities::default()},efforts:vec![]};
        let binding=ThreadBinding::new(ThreadId::parse(chat).unwrap(),
            Binding::admit(Selection{scope:scope.clone(),account:key,model,mode:Mode::NativeAgent,effort:None},&snapshot,&n,1).unwrap(),
            ThreadOrigin::New).unwrap();
        let run=RunId::parse(run).unwrap();let connection=ConnectionId::parse(connection).unwrap();
        let s=SelectionReview{snapshot,scope,generation:1,profile:[1;32],identity:[2;32],release:[3;32],policy:[4;32],
            run:run.clone(),observed_ms:1,expires_ms:100,evidence:EvidenceId::parse("selection").unwrap(),
            confirmed:true,registry_verified:true,official_route_verified:true,zero_additional_api_cost:true};
        let r=threads::Review{lease:Lease{worker:crate::lifecycle::WorkerId{epoch:[1;32],id:1},run,deadline_ms:100},
            connection:connection.clone(),binding:binding.clone(),release:s.release,native_identity:s.identity,
            policy_revision:s.policy,evidence:EvidenceId::parse("thread-review").unwrap(),expires_ms:90,model:"model".into(),
            cwd:"workspace".into(),reasoning_effort:None,resume:None,configuration_verified:true,
            ordinary_subscription_verified:true,history_verified:false};
        (Projection::new(&s,&binding,connection,None).unwrap(),r)
    }
    #[test]
    fn stable_native_identity_no_chat_alias_and_turn_incarnation(){
        let (mut a,ar)=fixture("chat-a","account","conn-a","run-a");
        let (mut b,br)=fixture("chat-b","account","conn-b","run-b");
        let (mut c,cr)=fixture("chat-c","other","conn-c","run-c");
        let x=a.thread("raw-thread").unwrap();
        assert!(a.wire_thread(&x).is_err());
        assert_eq!(a.verify_thread(&ar,"raw-thread").unwrap(),x);
        assert_eq!(b.verify_thread(&br,"raw-thread").unwrap(),x);
        assert_ne!(c.verify_thread(&cr,"raw-thread").unwrap(),x);
        assert_ne!(mapping_digest(&x).unwrap(),[0;32]);
        let ta=a.turn("raw-turn").unwrap();
        assert_ne!(b.turn("raw-turn").unwrap(),ta);
        assert_eq!(a.wire_turn(&ta).unwrap(),"raw-turn");
        assert!(a.turn("different-turn").is_err());
        assert!(a.wire_turn(&ta).is_err());
    }
    #[test]
    fn early_candidate_cannot_be_substituted_and_unverified_turn_fails(){
        let (mut a,r)=fixture("chat","account","conn","run");
        a.thread("early").unwrap();
        assert!(a.verify_thread(&r,"other").is_err());
        assert!(a.thread("early").is_err());
        let (mut b,_)=fixture("chat","account","conn","run");
        assert!(b.turn("turn").is_err());
    }
}
