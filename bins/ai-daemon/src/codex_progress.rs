//! Local-only progress for an authenticated foreground Codex request.
//! No serialized native IDs, credentials, command output or reasoning.
//! Bounded nonblocking text channel: on overflow the UI must reload the
//! authoritative transcript after commit. A slow UI cannot stall inference.
use ai_domain::{EvidenceId,RunId,OwnerId,ConversationId};
use ai_provider_gateway::{Negotiated,codex::{self,wire_v2::{self,startup}},
    lifecycle::{self,Lease,Start,sessions::Segment,dispatch::{NativeLink,
        transport::{Error as WireError,approval::Challenge}},process::{self,turn_driver as driver}},
    telemetry::TokenSnapshot};
use tokio::sync::{mpsc,watch};

#[derive(Clone,Copy,PartialEq,Eq)]
pub enum Phase{Pending,Running,Committed,Uncertain}
#[derive(Clone)]
pub struct State{
    pub phase:Phase,
    pub stream_gap:bool,
    pub usage:Option<driver::UsageView>,
    pub outcome:Option<codex::Outcome>,
}
/// Local assistant text only. No Debug or Serialize by design.
pub struct TextUpdate{
    pub run:RunId,
    pub sequence:u64,
    pub item:wire_v2::events::Key,
    pub kind:wire_v2::chat_stream::Kind,
    pub text:String,
}
pub struct Reader{
    pub state:watch::Receiver<State>,
    pub text:mpsc::Receiver<TextUpdate>,
    cancel:watch::Sender<bool>,
}
impl Reader{
    pub fn cancel(&self){self.cancel.send_replace(true);}
}
pub struct Writer{
    owner:OwnerId,chat:ConversationId,run:RunId,
    state:watch::Sender<State>,text:mpsc::Sender<TextUpdate>,
    cancel:watch::Receiver<bool>,seq:u64,terminal:bool,quota:bool,
}
pub fn channel(owner:OwnerId,chat:ConversationId,run:RunId,quota:bool)->(Writer,Reader){
    let (state,rx)=watch::channel(State{phase:Phase::Pending,stream_gap:false,usage:None,outcome:None});
    let (text,tx)=mpsc::channel(32);
    let (cancel,stop)=watch::channel(false);
    (Writer{owner,chat,run,state,text,cancel:stop,seq:0,terminal:false,quota},
        Reader{state:rx,text:tx,cancel})
}
impl Writer{
    pub(crate) fn matches(&self,owner:&OwnerId,chat:&ConversationId,run:&RunId)->bool{
        &self.owner==owner&&&self.chat==chat&&&self.run==run&&!self.terminal
    }
    pub(crate) fn start(&mut self)->watch::Receiver<bool>{
        self.state.send_modify(|s|s.phase=Phase::Running);
        self.cancel.clone()
    }
    fn text(&mut self,update:&wire_v2::chat_stream::Update){
        if self.state.borrow().stream_gap{return;}
        let Some(seq)=self.seq.checked_add(1) else{
            self.state.send_modify(|s|s.stream_gap=true);return;
        };
        let message=TextUpdate{run:self.run.clone(),sequence:seq,item:update.item,kind:update.kind,text:update.text.clone()};
        if self.text.try_send(message).is_err(){
            self.state.send_modify(|s|s.stream_gap=true);
        }else{self.seq=seq;}
    }
    pub(crate) fn committed(&mut self,report:&driver::Report){
        self.terminal=true;
        self.state.send_modify(|s|{
            s.phase=Phase::Committed;s.outcome=Some(report.outcome);
            s.usage=Some(driver::UsageView{tokens:report.usage.clone(),quota:report.quota.clone()});
        });
    }
}
impl Drop for Writer{
    fn drop(&mut self){
        if !self.terminal{
            self.state.send_modify(|s|{
                s.phase=Phase::Uncertain;s.stream_gap=true;s.outcome=None;s.usage=None;
            });
        }
    }
}

/// All authorization/evidence callbacks are delegated unchanged to the
/// trusted host. Progress never authorizes or determines completion.
pub(crate) struct Host<'a,H>{pub inner:&'a mut H,pub progress:&'a mut Writer,
    pub prior:Option<ai_persistence::ProviderTranscript>}
impl<H:driver::Host> startup::Host for Host<'_,H>{
    fn verify_initialize(&mut self,server:&startup::InitializeResponse,release:lifecycle::Digest)->bool{
        self.inner.verify_initialize(server,release)
    }
    fn verify_account(&mut self,account:startup::AccountView<'_>)->Result<startup::AccountVerification,process::Error>{
        self.inner.verify_account(account)
    }
    fn selected_wire_model(&mut self,expected:&Negotiated)->Result<(String,String),process::Error>{
        self.inner.selected_wire_model(expected)
    }
    fn verify_model(&mut self,model:startup::ModelView<'_>,expected:&Negotiated)->Result<startup::ModelVerification,process::Error>{
        self.inner.verify_model(model,expected)
    }
}
impl<H:driver::Host> driver::Host for Host<'_,H>{
    fn prepare_launch(&mut self,start:&Start,now:u64)->Result<driver::Launch,driver::Error>{self.inner.prepare_launch(start,now)}
    fn thread_plan(&mut self,lease:&Lease,segment:&Segment,connection:&codex::ConnectionId,now:u64)
        ->Result<driver::ThreadPlan,driver::Error>{self.inner.thread_plan(lease,segment,connection,now)}
    fn thread_plan_resume(&mut self,lease:&Lease,segment:&Segment,connection:&codex::ConnectionId,
        expected:&NativeLink,raw:&str,now:u64)->Result<driver::ThreadPlan,driver::Error>{
        self.inner.thread_plan_resume(lease,segment,connection,expected,raw,now)
    }
    fn prior_transcript(&self)->Option<&[[u8;32]]>{
        self.prior.as_ref().map(|p|p.fingerprints.as_slice())
    }
    fn review_resumed_history(&mut self,segment:&Segment,lease:&Lease,expected:&NativeLink,
        observed:&wire_v2::history::Snapshot,now:u64)->Result<(),driver::Error>{
        self.inner.review_resumed_history(segment,lease,expected,observed,now)
    }
    fn native_link(&mut self,segment:&Segment,lease:&Lease,native:&codex::NativeThreadRef,evidence:&EvidenceId,now:u64)
        ->Result<NativeLink,driver::Error>{self.inner.native_link(segment,lease,native,evidence,now)}
    fn persist_event(&mut self,evidence:EvidenceId)->Result<(),WireError>{self.inner.persist_event(evidence)}
    fn publish_chat_update(&mut self,update:&wire_v2::chat_stream::Update)->Result<(),WireError>{
        self.inner.publish_chat_update(update)?;
        self.progress.text(update);Ok(())
    }
    fn wants_quota(&self)->bool{self.progress.quota||self.inner.wants_quota()}
    fn publish_usage(&mut self,usage:&driver::UsageView)->Result<(),WireError>{
        self.inner.publish_usage(usage)?;
        self.progress.state.send_modify(|s|s.usage=Some(usage.clone()));Ok(())
    }
    async fn approval<'a>(&'a mut self,challenge:&'a Challenge,now:u64)->Result<driver::ApprovalAnswer,driver::Error>{
        self.inner.approval(challenge,now).await
    }
    fn completion(&mut self,segment:&Segment,lease:&Lease,outcome:codex::Outcome,usage:Option<&TokenSnapshot>,now:u64)
        ->Result<driver::CompletionReview,driver::Error>{self.inner.completion(segment,lease,outcome,usage,now)}
    fn completion_observed(&mut self,segment:&Segment,lease:&Lease,
        fact:&ai_provider_gateway::lifecycle::dispatch::transport::TerminalFact,
        usage:Option<&TokenSnapshot>,now:u64)->Result<driver::CompletionReview,driver::Error>{
        self.inner.completion_observed(segment,lease,fact,usage,now)
    }
    fn review_exit(&mut self,scope:&process::ExitScope,direct:process::DirectExit,now:u64)
        ->Result<process::ExitReview,process::Error>{self.inner.review_exit(scope,direct,now)}
}
#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn cancellation_and_dropped_writer_are_not_success(){
        let (mut w,r)=channel(OwnerId::parse("owner").unwrap(),ConversationId::parse("chat").unwrap(),RunId::parse("run").unwrap(),false);
        let cancel=w.start();assert!(r.state.borrow().phase==Phase::Running);
        r.cancel();assert!(*cancel.borrow());
        drop(w);assert!(r.state.borrow().phase==Phase::Uncertain);assert!(r.state.borrow().outcome.is_none());
    }
}
