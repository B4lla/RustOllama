//! Driver-owned per-turn physical lifecycle. A separate observer can read
//! the exact containment witness but cannot advance or close the session.
//! The external live policy reviewer remains mandatory; no fresh grant,
//! authentication, or billing claim is synthesized by this module.
use super::Error;
use crate::lifecycle::Digest;
use std::sync::{Arc,Mutex};

#[cfg(target_os="linux")]
type Witness=super::cgroup::Witness;
#[cfg(windows)]
type Witness=super::job::Witness;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Phase { Reserved, Launching, Active, Closing, Closed, Failed }
struct State{
    session:Digest, phase:Phase, last:u64, deadline:u64, startup_deadline:u64,
    fingerprint:Option<Digest>, witness:Option<Witness>,
}
pub(crate) struct Driver { state:Arc<Mutex<State>> }
pub(crate) struct Monitor { state:Arc<Mutex<State>> }
pub(crate) fn pair(session:Digest, now:u64, deadline:u64, startup_ms:u64)
    ->Result<(Driver,Monitor),Error>{
    if session==[0;32]||now>=deadline||startup_ms==0||startup_ms>60_000{return Err(Error::Review);}
    let state=Arc::new(Mutex::new(State{session,phase:Phase::Reserved,last:now,deadline,
        startup_deadline:deadline.min(now.saturating_add(startup_ms)),fingerprint:None,witness:None}));
    Ok((Driver{state:state.clone()},Monitor{state}))
}
fn time(s:&State,now:u64)->Result<(),Error>{
    if now<s.last||now>=s.deadline||matches!(s.phase,Phase::Failed)
        || (matches!(s.phase,Phase::Reserved|Phase::Launching)&&now>=s.startup_deadline){
        return Err(Error::Review);
    }
    Ok(())
}
fn physical(s:&mut State)->Result<(),Error>{
    if s.phase==Phase::Reserved{return Ok(());}
    let w=s.witness.as_mut().ok_or(Error::Review)?;
    if Some(w.fingerprint())!=s.fingerprint{return Err(Error::Review);}
    #[cfg(target_os="linux")]
    {
        let empty=w.empty()?;
        if (s.phase==Phase::Active&&empty)||(s.phase==Phase::Closed&&!empty){return Err(Error::Disconnected);}
    }
    #[cfg(windows)]
    {
        if (s.phase==Phase::Active&&!w.attached())||(s.phase==Phase::Closed&&!w.closed_empty()){
            return Err(Error::Disconnected);
        }
    }
    Ok(())
}
impl Driver{
    pub(crate) fn launching(&mut self,session:Digest,witness:Witness,now:u64)->Result<(),Error>{
        let mut s=self.state.lock().map_err(|_|Error::Review)?;
        time(&s,now)?;
        if s.session!=session||s.phase!=Phase::Reserved||witness.fingerprint()==[0;32]{return Err(Error::Review);}
        s.fingerprint=Some(witness.fingerprint());s.witness=Some(witness);s.phase=Phase::Launching;s.last=now;
        physical(&mut s)
    }
    fn transition(&mut self,from:Phase,to:Phase,now:u64)->Result<(),Error>{
        let mut s=self.state.lock().map_err(|_|Error::Review)?;
        time(&s,now)?;
        if s.phase!=from{return Err(Error::Review);}
        s.phase=to;s.last=now;
        if let Err(e)=physical(&mut s){s.phase=Phase::Failed;return Err(e);}
        Ok(())
    }
    pub(crate) fn active(&mut self,now:u64)->Result<(),Error>{self.transition(Phase::Launching,Phase::Active,now)}
    pub(crate) fn closing(&mut self,now:u64)->Result<(),Error>{self.transition(Phase::Active,Phase::Closing,now)}
    pub(crate) fn closed(&mut self,now:u64)->Result<(),Error>{self.transition(Phase::Closing,Phase::Closed,now)}
    pub(crate) fn check(&mut self,now:u64)->Result<(),Error>{
        let mut s=self.state.lock().map_err(|_|Error::Review)?;
        time(&s,now)?;
        if s.phase!=Phase::Active{return Err(Error::Review);}
        if let Err(e)=physical(&mut s){s.phase=Phase::Failed;return Err(e);}
        s.last=now;Ok(())
    }
}
impl Drop for Driver{
    fn drop(&mut self){
        if let Ok(mut s)=self.state.lock(){
            if s.phase!=Phase::Closed{s.phase=Phase::Failed;}
        }
    }
}
impl Monitor{
    /// Terminal acceptance requires positive observed physical closure.
    /// Pre-bootstrap checks authorize only the already reviewed profile;
    /// actual account/model verification is performed by the driver.
    pub(crate) fn review(&self,session:Digest,now:u64,terminal:bool)->Result<Phase,Error>{
        let mut s=self.state.lock().map_err(|_|Error::Review)?;
        time(&s,now)?;
        if s.session!=session||(terminal&&s.phase!=Phase::Closed){return Err(Error::Review);}
        if let Err(e)=physical(&mut s){s.phase=Phase::Failed;return Err(e);}
        Ok(s.phase)
    }
}
#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    #[test]
    fn reservation_is_not_terminal_and_drop_fences(){
        let (driver,monitor)=pair([1;32],10,100,20).unwrap();
        assert_eq!(monitor.review([1;32],11,false),Ok(Phase::Reserved));
        assert!(monitor.review([2;32],11,false).is_err());
        assert!(monitor.review([1;32],11,true).is_err());
        assert!(monitor.review([1;32],30,false).is_err());
        drop(driver);
        assert!(monitor.review([1;32],12,false).is_err());
    }
}
