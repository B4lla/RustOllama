//! D30: bounded retry policy for one checkpoint. A retry is a new network
//! intent, never a replay of a previous approval or local write.
use crate::download::Progress;
use sha2::{Digest,Sha256};
pub type Hash=[u8;32];
pub const MAX_RETRIES:u8=3;
const MAX_WAIT_MS:u64=120_000;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Failure{Timeout,TransientStatus{status:u16,retry_after_ms:Option<u64>},Other}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Stop{Denied,Stale,Busy,TooEarly,Terminal,Invalid}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum State{Ready,InFlight{attempt:u8},Waiting{retry:u8,not_before_ms:u64},Stopped,Complete}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Attempt{pub(crate) id:Hash,pub(crate) number:u8}
impl Attempt{pub fn number(self)->u8{self.number}}
pub(crate) fn transient_status(status:u16)->bool{matches!(status,408|429|502|503|504)}
/// A delta-seconds Retry-After is accepted only if bounded. Unknown dates,
/// duplicates, malformed values and longer waits must stop for manual review.
pub fn retry_after_ms(raw:&str)->Result<u64,Stop>{
    if raw.is_empty()||raw.len()>6||!raw.bytes().all(|b|b.is_ascii_digit()){return Err(Stop::Invalid);}
    raw.parse::<u64>().ok().and_then(|n|n.checked_mul(1000)).filter(|n|*n<=MAX_WAIT_MS).ok_or(Stop::Invalid)
}
pub(crate) struct Gate{
    checkpoint:Option<Progress>,observed:u64,state:State,attempt:Option<Attempt>,nonces:Vec<Hash>,
}
impl Default for Gate{fn default()->Self{Self{checkpoint:None,observed:0,state:State::Ready,attempt:None,nonces:Vec::new()}}}
impl Gate{
    pub(crate) fn state(&self)->State{self.state}
    pub(crate) fn begin(&mut self,progress:Progress,now:u64,nonce:Hash)->Result<Attempt,Stop>{
        if nonce==[0;32]||now==0||now<self.observed||progress.received>=progress.total{return Err(Stop::Invalid);}
        if self.checkpoint.is_some_and(|p|p!=progress){return Err(Stop::Stale);}
        let number=match self.state{
            State::Ready=>0,
            State::Waiting{retry,not_before_ms} if now>=not_before_ms=>retry,
            State::Waiting{..}=>return Err(Stop::TooEarly),
            State::InFlight{..}=>return Err(Stop::Busy),
            State::Stopped|State::Complete=>return Err(Stop::Terminal),
        };
        if number>MAX_RETRIES||self.nonces.contains(&nonce){return Err(Stop::Invalid);}
        let mut h=Sha256::new();h.update(b"f17-download-retry-attempt-v1");h.update(nonce);
        h.update(progress.checkpoint);h.update(progress.received.to_le_bytes());h.update(progress.total.to_le_bytes());
        h.update(now.to_le_bytes());h.update([number]);
        let a=Attempt{id:h.finalize().into(),number};
        self.checkpoint=Some(progress);self.nonces.push(nonce);self.observed=now;
        self.attempt=Some(a);self.state=State::InFlight{attempt:number};Ok(a)
    }
    pub(crate) fn check(&self,a:Attempt,progress:Progress,now:u64)->Result<(),Stop>{
        if self.attempt!=Some(a)||self.checkpoint!=Some(progress)||now<self.observed
            ||self.state!=(State::InFlight{attempt:a.number}){return Err(Stop::Stale);}Ok(())
    }
    pub(crate) fn fail(&mut self,a:Attempt,progress:Progress,now:u64,failure:Failure)->Result<State,Stop>{
        self.check(a,progress,now)?;
        self.observed=now;self.attempt=None;
        let server_wait=match failure{
            Failure::Timeout=>Some(0),
            Failure::TransientStatus{status,retry_after_ms} if transient_status(status)=>Some(retry_after_ms.unwrap_or(0)),
            _=>None,
        };
        self.state=if let Some(wait)=server_wait.filter(|w|*w<=MAX_WAIT_MS){
            if a.number>=MAX_RETRIES{State::Stopped}else{
                // 500/1000/2000 ms + up to 249 ms deterministic jitter
                // derived from fresh host nonce. No process RNG dependency.
                let base=500u64<<a.number;
                let jitter=u64::from(u16::from_le_bytes([a.id[0],a.id[1]]))%250;
                match now.checked_add((base+jitter).max(wait)){
                    Some(t)=>State::Waiting{retry:a.number+1,not_before_ms:t},
                    None=>State::Stopped,
                }
            }
        }else{State::Stopped};
        Ok(self.state)
    }
    pub(crate) fn committed(&mut self,a:Attempt,before:Progress,after:Progress,now:u64)->Result<(),Stop>{
        self.check(a,before,now)?;
        if after.total!=before.total||after.received<=before.received||after.received>after.total{
            self.state=State::Stopped;self.attempt=None;return Err(Stop::Invalid);
        }
        self.observed=now;self.attempt=None;self.checkpoint=Some(after);self.nonces.clear();
        self.state=if after.received==after.total{State::Complete}else{State::Ready};Ok(())
    }
    /// Only after an explicitly reviewed restart; no automatic deletion.
    pub(crate) fn reset(&mut self,now:u64){*self=Self{observed:now,..Self::default()};}
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    fn p()->Progress{Progress{received:64,total:256,checkpoint:[1;32]}}
    #[test]
    fn three_retries_only_with_delay_and_new_intent(){
        let mut g=Gate::default();let mut now=10;
        let mut a=g.begin(p(),now,[1;32]).unwrap();
        for n in 1..=MAX_RETRIES{
            let State::Waiting{retry,not_before_ms}=g.fail(a,p(),now,Failure::Timeout).unwrap()else{panic!("missing wait")};
            assert_eq!(retry,n);assert!(not_before_ms>=now+(500u64<<(n-1)));
            assert_eq!(g.begin(p(),not_before_ms-1,[n+1;32]),Err(Stop::TooEarly));
            now=not_before_ms;
            assert_eq!(g.begin(p(),now,[1;32]),Err(Stop::Invalid));
            let next=g.begin(p(),now,[n+1;32]).unwrap();assert_ne!(a,next);a=next;
        }
        assert_eq!(g.fail(a,p(),now,Failure::Timeout),Ok(State::Stopped));
        assert_eq!(g.begin(p(),now+1000,[8;32]),Err(Stop::Terminal));
    }
    #[test]
    fn server_delay_and_nontransient_fail_closed(){
        let mut g=Gate::default();let a=g.begin(p(),10,[1;32]).unwrap();
        assert_eq!(g.fail(a,p(),11,Failure::TransientStatus{status:429,retry_after_ms:Some(10_000)}),
            Ok(State::Waiting{retry:1,not_before_ms:10011}));
        let a=g.begin(p(),10011,[2;32]).unwrap();
        assert_eq!(g.fail(a,p(),10012,Failure::TransientStatus{status:403,retry_after_ms:None}),Ok(State::Stopped));
        assert_eq!(retry_after_ms("120"),Ok(120000));assert!(retry_after_ms("121").is_err());
        assert!(retry_after_ms("Wed, 21 Oct 2015 07:28:00 GMT").is_err());
    }
    #[test]
    fn stale_attempt_and_checkpoint_cannot_advance_gate(){
        let mut g=Gate::default();let a=g.begin(p(),10,[1;32]).unwrap();
        assert_eq!(g.begin(p(),11,[2;32]),Err(Stop::Busy));
        let next=Progress{received:128,total:256,checkpoint:[2;32]};
        assert_eq!(g.check(a,next,11),Err(Stop::Stale));
        g.committed(a,p(),next,11).unwrap();
        assert_eq!(g.check(a,p(),12),Err(Stop::Stale));
        let b=g.begin(next,12,[2;32]).unwrap();assert_eq!(b.number(),0);
    }
    #[test]
    fn cancellation_and_overflow_never_retry(){
        let mut g=Gate::default();let a=g.begin(p(),10,[1;32]).unwrap();
        assert_eq!(g.fail(a,p(),11,Failure::Other),Ok(State::Stopped));
        g.reset(20);assert_eq!(g.begin(p(),19,[2;32]),Err(Stop::Invalid));
        let a=g.begin(p(),u64::MAX-5,[3;32]).unwrap();
        assert_eq!(g.fail(a,p(),u64::MAX-4,Failure::Timeout),Ok(State::Stopped));
    }
}
