//! Native Windows access-token observation through pinned WinSafe advapi.
//! Not a DACL, installer, credential sandbox, pipe peer or consent proof.
use super::{Error,OwnerId};
use crate::claude::manual::ProcessRef;
use sha2::{Digest,Sha256};
use winsafe::{self as w,co,prelude::*};

type Luid=(u32,i32);
type Statistics=(Luid,Luid,Luid);
#[derive(Clone,PartialEq,Eq)]
struct Token{
    sid:String,session:u32,authentication:Luid,token:Luid,modified:Luid,
}
fn canonical_sid(sid:&str)->bool{
    let Some(rest)=sid.strip_prefix("S-1-") else{return false;};
    let mut parts=rest.split('-');
    let Some(authority)=parts.next() else{return false;};
    fn decimal(value:&str)->bool{
        !value.is_empty()&&value.bytes().all(|b|b.is_ascii_digit())&&
            (value=="0"||!value.starts_with('0'))
    }
    if !decimal(authority)||authority.parse::<u64>().map_or(true,|n|n>0xffff_ffff_ffff){return false;}
    let rest=parts.collect::<Vec<_>>();
    !rest.is_empty()&&rest.len()<=15&&rest.iter().all(|x|decimal(x)&&x.parse::<u32>().is_ok())
}
fn owner_for(sid:&str)->Result<OwnerId,Error>{
    if !canonical_sid(sid){return Err(Error::Identity);}
    let mut h=Sha256::new();h.update(b"rustollama-windows-owner-sid-v1\0");h.update(sid.as_bytes());
    let hex=h.finalize().iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
    OwnerId::parse(&format!("win-{hex}")).map_err(|_|Error::Identity)
}
fn statistics(token:&w::HACCESSTOKEN)->Result<Statistics,Error>{
    let w::TokenInfo::Statistics(s)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::Statistics)
        .map_err(|_|Error::Identity)? else{return Err(Error::Identity);};
    let pair=|v:&w::LUID|(v.low_part(),v.high_part());
    Ok((pair(&s.AuthenticationId),pair(&s.TokenId),pair(&s.ModifiedId)))
}
fn sample(token:&w::HACCESSTOKEN)->Result<Token,Error>{
    let before=statistics(token)?;
    let w::TokenInfo::User(user)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::User)
        .map_err(|_|Error::Identity)? else{return Err(Error::Identity);};
    let sid=w::ConvertSidToStringSid(user.User.Sid().ok_or(Error::Identity)?).map_err(|_|Error::Identity)?;
    let w::TokenInfo::SessionId(session)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::SessionId)
        .map_err(|_|Error::Identity)? else{return Err(Error::Identity);};
    if !canonical_sid(&sid)||*session==0||matches!(sid.as_str(),"S-1-5-18"|"S-1-5-19"|"S-1-5-20")||
        before!=statistics(token)?{return Err(Error::Identity);}
    Ok(Token{sid,session:*session,authentication:before.0,token:before.1,modified:before.2})
}
fn process_token()->Result<Token,Error>{
    // Refuse impersonation even if its SID happens to equal the process's.
    match w::HTHREAD::GetCurrentThread().OpenThreadToken(co::TOKEN::QUERY,true){
        Err(e) if e==co::ERROR::NO_TOKEN=>{},
        _=>return Err(Error::Identity),
    }
    let handle=w::HPROCESS::GetCurrentProcess().OpenProcessToken(co::TOKEN::QUERY)
        .map_err(|_|Error::Identity)?;
    let token=sample(&handle)?;
    let effective=sample(&w::HACCESSTOKEN::GetCurrentThreadEffectiveToken())?;
    if token!=effective{return Err(Error::Identity);}
    Ok(token)
}
/// Stable owner from actual local SID; live session and token generation
/// remain pinned. This is a metadata identifier, not a bearer grant.
pub struct Principal{token:Token,owner:OwnerId}
impl Principal{
    pub fn current()->Result<Self,Error>{
        let token=process_token()?;
        let owner=owner_for(&token.sid)?;
        Ok(Self{token,owner})
    }
    pub fn owner(&self)->&OwnerId{&self.owner}
    pub fn session(&self)->u32{self.token.session}
    #[cfg(feature="claude-windows-acl-lab")]
    pub(super) fn sid(&self)->&str{&self.token.sid}
    /// Default owner may be Administrators on an elevated token. Used
    /// solely to verify the owner of a newly created empty object, not
    /// to accept existing files or another user's account.
    #[cfg(feature="claude-windows-acl-lab")]
    pub(super) fn default_owner_sid(&self)->Result<String,Error>{
        self.recheck()?;
        let token=w::HPROCESS::GetCurrentProcess().OpenProcessToken(co::TOKEN::QUERY)
            .map_err(|_|Error::Identity)?;
        let w::TokenInfo::Owner(owner)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::Owner)
            .map_err(|_|Error::Identity)? else{return Err(Error::Identity);};
        let sid=w::ConvertSidToStringSid(owner.Owner().ok_or(Error::Identity)?)
            .map_err(|_|Error::Identity)?;
        if !canonical_sid(&sid){return Err(Error::Identity);}
        self.recheck()?;Ok(sid)
    }
    pub fn recheck(&self)->Result<(),Error>{
        if process_token()?!=self.token{return Err(Error::Identity);}
        Ok(())
    }
    /// Validate the OS token of a separately authenticated process reference
    /// (not a caller-supplied PID or discovery of a pipe peer).
    pub fn verify_process(&self,expected:&ProcessRef)->Result<(),Error>{
        self.pin_process(expected).map(|_|())
    }
    /// Capture the exact peer token generation on admission. The native
    /// pipe adapter still independently verifies the OS-reported peer PID.
    pub fn pin_process(&self,expected:&ProcessRef)->Result<PeerPin,Error>{
        self.recheck()?;
        if expected.pid==0||expected.start_identity==0{return Err(Error::Identity);}
        let process=w::HPROCESS::OpenProcess(co::PROCESS::QUERY_LIMITED_INFORMATION|co::PROCESS::SYNCHRONIZE,
            false,expected.pid).map_err(|_|Error::Identity)?;
        let identity=||->Result<(),Error>{
            if process.GetProcessId().map_err(|_|Error::Identity)?!=expected.pid||
                u64::from(process.GetProcessTimes().map_err(|_|Error::Identity)?.0)!=expected.start_identity||
                process.WaitForSingleObject(Some(0)).map_err(|_|Error::Identity)?!=co::WAIT::TIMEOUT{
                return Err(Error::Identity);
            }
            Ok(())
        };
        identity()?;
        let token=process.OpenProcessToken(co::TOKEN::QUERY).map_err(|_|Error::Identity)?;
        let peer=sample(&token)?;
        if peer.sid!=self.token.sid||peer.session!=self.token.session||
            peer.authentication!=self.token.authentication{return Err(Error::Identity);}
        identity()?;
        self.recheck()?;
        Ok(PeerPin{process:expected.clone(),token:peer})
    }
    pub fn recheck_peer(&self,pin:&PeerPin)->Result<(),Error>{
        let fresh=self.pin_process(&pin.process)?;
        if fresh.token!=pin.token{return Err(Error::Identity);}
        Ok(())
    }
}
/// Private token snapshot tied to an already authenticated ProcessRef.
/// No raw SID, logon LUID or token handle leaves the identity gate.
pub struct PeerPin{process:ProcessRef,token:Token}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn sid_owner_is_stable_and_distinct(){
        let a=owner_for("S-1-5-21-1-2-3-1001").unwrap();
        assert_eq!(a,owner_for("S-1-5-21-1-2-3-1001").unwrap());
        assert_ne!(a,owner_for("S-1-5-21-1-2-3-1002").unwrap());
        for malformed in ["","user","S-1-5","S-1-05-21","S-1-5-4294967296","S-1-5-1-"]{
            assert!(owner_for(malformed).is_err());
        }
    }
    #[test]
    fn native_principal_rechecks_on_interactive_windows(){
        let token=w::HPROCESS::GetCurrentProcess().OpenProcessToken(co::TOKEN::QUERY).unwrap();
        let w::TokenInfo::SessionId(session)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::SessionId).unwrap()
            else{panic!("unexpected token kind");};
        if *session==0{assert!(Principal::current().is_err());}
        else if let Ok(p)=Principal::current(){
            assert!(p.recheck().is_ok());
            let expected=crate::claude::manual::os_identity::sample(std::process::id()).unwrap().process;
            let peer=p.pin_process(&expected).unwrap();
            assert!(p.recheck_peer(&peer).is_ok());
            let mut foreign=expected;foreign.start_identity^=1;
            assert!(p.pin_process(&foreign).is_err());
        }
    }
}
