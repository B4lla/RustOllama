//! Desktop lifecycle for the real local IPC clients. It owns the transport;
//! an interrupted native exchange cannot be reused or reported as successful.
//! No reconnect, auto-confirm, login, raw keys or provider output API.
use super::{ConnectionBinding,Operation,Snapshot};
use std::future::Future;

/// Consuming local transport; dropping an exchange future must close its
/// physical connection. Linux and Windows implement this on their Session.
/// This adapter only controls UI state; it is not an authority.
pub trait Transport:Sized{
    type Error;
    fn binding(&self)->&ConnectionBinding;
    fn snapshot(&self)->Option<&Snapshot>;
    fn can_request(&self,op:Operation)->bool;
    fn exchange(self,op:Operation)->impl Future<Output=Result<Self,Self::Error>>;
}

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum State{
    Connected,Pending(Operation),OutcomeUnknown,Detached,
}
#[derive(Debug)]
pub enum Error<E>{Unavailable,Correlation,Transport(E)}
/// Renderable metadata only. Even a Detached state is not a native
/// process release receipt. No button should bypass the server's review.
pub struct View<'a>{
    pub binding:&'a ConnectionBinding,pub state:State,
    pub snapshot:Option<&'a Snapshot>,
    pub refresh:bool,pub open:bool,pub confirm:bool,pub resume:bool,pub stop:bool,
}
pub struct Desktop<T:Transport>{
    binding:ConnectionBinding,transport:Option<T>,state:State,
}
struct InFlight<'a>{state:&'a mut State,complete:bool}
impl InFlight<'_>{
    fn finish(mut self,state:State){*self.state=state;self.complete=true;}
}
impl Drop for InFlight<'_>{
    fn drop(&mut self){
        if !self.complete{*self.state=State::OutcomeUnknown;}
    }
}
impl<T:Transport> Desktop<T>{
    pub fn new(transport:T)->Self{
        Self{binding:transport.binding().clone(),transport:Some(transport),state:State::Connected}
    }
    pub fn binding(&self)->&ConnectionBinding{&self.binding}
    pub fn state(&self)->State{self.state}
    pub fn can_request(&self,op:Operation)->bool{
        self.state==State::Connected&&self.transport.as_ref().is_some_and(|t|
            t.binding()==&self.binding&&t.can_request(op))
    }
    pub fn view(&self)->View<'_>{
        let snapshot=if self.state==State::Connected{
            self.transport.as_ref().filter(|t|t.binding()==&self.binding).and_then(Transport::snapshot)
        }else{None};
        View{binding:&self.binding,state:self.state,snapshot,
            refresh:self.can_request(Operation::Status),open:self.can_request(Operation::Open),
            confirm:self.can_request(Operation::Confirm),resume:self.can_request(Operation::Resume),
            stop:self.can_request(Operation::Stop)}
    }
    /// The caller invokes this once for a local control. In-flight ownership
    /// leaves self before the await; cancelling the future drops transport,
    /// clears all actionable state, and latches OutcomeUnknown.
    /// No operation can subsequently retry against this Desktop instance.
    pub async fn execute(&mut self,op:Operation)->Result<(),Error<T::Error>>{
        if !self.can_request(op){return Err(Error::Unavailable);}
        let transport=self.transport.take().ok_or(Error::Unavailable)?;
        self.state=State::Pending(op);
        let pending=InFlight{state:&mut self.state,complete:false};
        match transport.exchange(op).await{
            Ok(next) if next.binding()==&self.binding&&next.snapshot().is_some()=>{
                self.transport=Some(next);pending.finish(State::Connected);Ok(())
            }
            Ok(_)=>{pending.finish(State::OutcomeUnknown);Err(Error::Correlation)}
            Err(e)=>{pending.finish(State::OutcomeUnknown);Err(Error::Transport(e))}
        }
    }
    /// Called on tab/account close. Drop the socket, never send an implicit
    /// stop/retry. The daemon owns independent cleanup and switch gating.
    pub fn detach(&mut self){
        self.transport.take();
        if self.state!=State::OutcomeUnknown{self.state=State::Detached;}
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    use crate::{AccountId,claude::manual::{EpochId,dispatch::control::Stage}};
    use ai_domain::OwnerId;
    use std::{cell::Cell,rc::Rc,task::{Context,Poll,Waker}};
    fn binding(account:&str)->ConnectionBinding{
        ConnectionBinding::new(OwnerId::parse("owner").unwrap(),AccountId::parse(account).unwrap(),
            EpochId::parse("epoch").unwrap())
    }
    fn idle()->Snapshot{
        Snapshot{session:None,stage:Stage::Idle,sampled_at_ms:1,preview_expires_at_ms:None,
            human_input_observed:false,can_confirm:false,can_resume:false,can_stop:false,disconnected:false}
    }
    struct Fixture{binding:ConnectionBinding,snapshot:Option<Snapshot>,stall:bool,
        fail:bool,foreign:bool,dropped:Rc<Cell<usize>>}
    impl Drop for Fixture{
        fn drop(&mut self){self.dropped.set(self.dropped.get()+1);}
    }
    impl Transport for Fixture{
        type Error=();
        fn binding(&self)->&ConnectionBinding{&self.binding}
        fn snapshot(&self)->Option<&Snapshot>{self.snapshot.as_ref()}
        fn can_request(&self,op:Operation)->bool{op==Operation::Status||self.snapshot.is_some()&&op==Operation::Open}
        async fn exchange(mut self,_:Operation)->Result<Self,Self::Error>{
            if self.stall{std::future::pending::<()>().await;}
            if self.fail{return Err(());}
            if self.foreign{self.binding=binding("other");}
            self.snapshot=Some(idle());Ok(self)
        }
    }
    fn fixture()->Fixture{
        Fixture{binding:binding("first"),snapshot:None,stall:false,fail:false,foreign:false,
            dropped:Rc::new(Cell::new(0))}
    }
    #[tokio::test(flavor="current_thread")]
    async fn first_status_enables_controls_and_detach_invalidates(){
        let f=fixture();let dropped=f.dropped.clone();let mut d=Desktop::new(f);
        assert!(d.view().refresh);assert!(!d.view().open);
        assert!(matches!(d.execute(Operation::Open).await,Err(Error::Unavailable)));
        assert_eq!(d.state(),State::Connected);
        d.execute(Operation::Status).await.unwrap();
        assert!(d.view().open);assert_eq!(d.view().snapshot.unwrap().stage,Stage::Idle);
        d.detach();assert_eq!(d.state(),State::Detached);assert_eq!(dropped.get(),1);
        assert!(d.view().snapshot.is_none());assert!(!d.view().refresh);
    }
    #[tokio::test(flavor="current_thread")]
    async fn transport_error_or_wrong_binding_cannot_reconnect(){
        for foreign in [false,true]{
            let mut f=fixture();f.foreign=foreign;f.fail=!foreign;
            let mut d=Desktop::new(f);
            let result=d.execute(Operation::Status).await;
            if foreign{assert!(matches!(result,Err(Error::Correlation)));}
            else{assert!(matches!(result,Err(Error::Transport(()))));}
            assert_eq!(d.state(),State::OutcomeUnknown);
            assert!(!d.view().refresh);assert!(d.view().snapshot.is_none());
            d.detach();assert_eq!(d.state(),State::OutcomeUnknown);
        }
    }
    #[test]
    fn cancelled_exchange_drops_transport_and_latches_unknown(){
        let mut f=fixture();f.stall=true;let dropped=f.dropped.clone();
        let mut d=Desktop::new(f);
        let mut future=Box::pin(d.execute(Operation::Status));
        let mut cx=Context::from_waker(Waker::noop());
        assert!(matches!(future.as_mut().poll(&mut cx),Poll::Pending));
        drop(future);
        assert_eq!(dropped.get(),1);assert_eq!(d.state(),State::OutcomeUnknown);
        assert!(d.view().snapshot.is_none());assert!(!d.view().open);
    }
}
