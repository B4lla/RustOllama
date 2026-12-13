//! One listener and one exclusive Codex controller mode for an owning
//! principal. The actual ActiveRun/F01/attachment leases stay with that
//! principal; this is not a process launcher or multi-run dispatcher.
use super::*;
use ai_ipc::{linux::{self,Listener},control::ControlError,provider_runtime as wire};
use std::time::Duration;
#[derive(Debug)]
pub enum HostError{Runtime(Error),Control(ControlError)}
impl From<Error> for HostError{fn from(e:Error)->Self{Self::Runtime(e)}}
impl From<ControlError> for HostError{fn from(e:ControlError)->Self{Self::Control(e)}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Mode{Active,Maintenance,Attachments}
enum Controller<'a>{
    Active(controls::Endpoint),
    Maintenance(maintenance::Endpoint),
    #[cfg(feature="codex-attachment-service")]
    Attachments(attachments::Endpoint<'a>),
    // Keep lifetime even in the feature-minimal build.
    #[cfg(not(feature="codex-attachment-service"))]
    Marker(std::marker::PhantomData<&'a ()>),
}
impl Controller<'_>{
    fn high_water(&self)->u64{match self{
        Self::Active(e)=>e.high_water(),Self::Maintenance(e)=>e.high_water(),
        #[cfg(feature="codex-attachment-service")]
        Self::Attachments(e)=>e.high_water(),
        #[cfg(not(feature="codex-attachment-service"))]
        Self::Marker(_)=>u64::MAX,
    }}
    fn pending(&self)->bool{match self{
        Self::Active(e)=>e.pending().is_some(),Self::Maintenance(e)=>e.pending().is_some(),
        #[cfg(feature="codex-attachment-service")]
        Self::Attachments(e)=>e.pending().is_some(),
        #[cfg(not(feature="codex-attachment-service"))]
        Self::Marker(_)=>true,
    }}
    fn dispatch(&mut self,uid:u32,r:wire::Request,now:u64)->wire::Reply{match self{
        Self::Active(e)=>e.dispatch(uid,r,now),Self::Maintenance(e)=>e.dispatch(uid,r,now),
        #[cfg(feature="codex-attachment-service")]
        Self::Attachments(e)=>e.dispatch(uid,r,now),
        #[cfg(not(feature="codex-attachment-service"))]
        Self::Marker(_)=>wire::Reply{version:wire::VERSION,sequence:r.sequence,code:wire::Code::Unavailable as i32,..Default::default()},
    }}
}
fn next_revision(high:u64)->Result<u64,Error>{
    high.checked_add(1).filter(|n|*n<u64::MAX).ok_or(Error::Binding)
}
pub struct HostedRuntime<'a>{
    listener:Listener,controller:Controller<'a>,expected:ExpectedBinding,
}
impl<'a> HostedRuntime<'a>{
    /// Bind under the existing instance lease, not an arbitrary supplied
    /// directory. A random nonzero initial revision fences a previous
    /// local endpoint lifetime; subsequent transitions never reset it.
    pub fn bind(db:&Instance,expected:ExpectedBinding,now:u64)->Result<Self,HostError>{
        let mut bytes=[0u8;8];getrandom::fill(&mut bytes).map_err(|_|Error::Binding)?;
        let seed=(u64::from_le_bytes(bytes)>>1).max(1);
        let controller=Controller::Active(controls::Endpoint::new_seeded(expected.clone(),now,seed)?);
        let listener=Listener::bind_provider_runtime(db.instance_directory())?;
        Ok(Self{listener,controller,expected})
    }
    pub fn mode(&self)->Mode{match &self.controller{
        Controller::Active(_)=>Mode::Active,Controller::Maintenance(_)=>Mode::Maintenance,
        #[cfg(feature="codex-attachment-service")]
        Controller::Attachments(_)=>Mode::Attachments,
        #[cfg(not(feature="codex-attachment-service"))]
        Controller::Marker(_)=>Mode::Active,
    }}
    /// The typed mutable accessor never exposes another mode. It is for
    /// the trusted owner executing existing typed operations; no IPC code
    /// can change the enum or create a new listener through this API.
    pub fn active(&mut self)->Option<&mut controls::Endpoint>{
        if let Controller::Active(e)=&mut self.controller{Some(e)}else{None}
    }
    pub fn maintenance(&mut self)->Option<&mut maintenance::Endpoint>{
        if let Controller::Maintenance(e)=&mut self.controller{Some(e)}else{None}
    }
    #[cfg(feature="codex-attachment-service")]
    pub fn attachments(&mut self)->Option<&mut attachments::Endpoint<'a>>{
        if let Controller::Attachments(e)=&mut self.controller{Some(e)}else{None}
    }
    pub async fn enter_maintenance<A:Authority,S:AnchorStore>(&mut self,db:&Instance,
        maintenance_run:RunId,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,nonce:[u8;32],
        clock:impl FnMut()->u64)->Result<(),HostError>{
        if self.mode()!=Mode::Active||self.controller.pending(){return Err(Error::Busy.into());}
        let seed=next_revision(self.controller.high_water())?;
        let next=maintenance::Endpoint::prepare(db,&self.expected,maintenance_run,run,decoder,nonce,seed,clock).await?;
        self.controller=Controller::Maintenance(next);Ok(())
    }
    #[cfg(feature="codex-attachment-service")]
    pub fn enter_attachments(&mut self,batch:ai_domain::JobId,plan:attachments::SavedAttachments<'a>,
        now:u64)->Result<(),HostError>{
        if self.mode()!=Mode::Active||self.controller.pending()||plan.expected()!=&self.expected{
            return Err(Error::Binding.into());
        }
        let seed=next_revision(self.controller.high_water())?;
        self.controller=Controller::Attachments(attachments::Endpoint::new(batch,plan,seed,now)?);
        Ok(())
    }
    /// Explicit local transition only, never automatic fallback after an
    /// attachment/compaction failure. An outstanding plan requires explicit
    /// discard. A fresh exact ActiveRun is revalidated before publication.
    pub async fn enter_active<A:Authority,S:AnchorStore>(&mut self,db:&mut Instance,
        expected:ExpectedBinding,run:&mut ActiveRun<'_,A,S>,decoder:&Decoder,discard_confirmed:bool,
        mut clock:impl FnMut()->u64)->Result<(),HostError>{
        if self.controller.pending()||expected.session!=self.expected.session||expected.account!=self.expected.account{
            return Err(Error::Binding.into());
        }
        let has_plan=match &self.controller{
            Controller::Maintenance(e)=>e.has_plan(),
            #[cfg(feature="codex-attachment-service")]
            Controller::Attachments(e)=>e.has_plan(),
            _=>false,
        };
        if has_plan&&!discard_confirmed{return Err(Error::Binding.into());}
        let seed=next_revision(self.controller.high_water())?;
        let mut next=controls::Endpoint::new_seeded(expected.clone(),clock(),seed)?;
        next.sample(db,run,decoder,&mut clock).await?;
        self.controller=Controller::Active(next);self.expected=expected;Ok(())
    }
    /// Bounded exchange. The caller must sample/revalidate the selected
    /// mode and drive physical polling between calls; no effect in IPC.
    pub async fn serve_one(&mut self,wait_ms:u64,mut clock:impl FnMut()->u64)->Result<bool,HostError>{
        if wait_ms==0||wait_ms>20{return Err(Error::Binding.into());}
        let peer=match tokio::time::timeout(Duration::from_millis(wait_ms),self.listener.accept()).await{
            Err(_)=>return Ok(false),Ok(Ok(p))=>p,Ok(Err(e))=>return Err(e.into())};
        let controller=&mut self.controller;
        match tokio::time::timeout(Duration::from_millis(20),
            linux::provider_runtime_session(peer,|uid,r|controller.dispatch(uid,r,clock()))).await{
            Ok(Ok(()))=>Ok(true),Ok(Err(e))=>Err(e.into()),Err(_)=>Ok(false),
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn transition_revisions_are_monotonic_and_never_wrap(){
        assert_eq!(next_revision(42).ok(),Some(43));
        assert!(next_revision(u64::MAX-1).is_err());
        assert!(next_revision(u64::MAX).is_err());
    }
}
