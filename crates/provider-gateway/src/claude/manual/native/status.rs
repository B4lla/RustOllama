//! Diagnostic projection of official CLI auth status. This is intentionally
//! not an authorization source and cannot produce AccountObservation or Pin.
//! No process, token, identity string, output payload or file is retained.
use serde::{Deserialize,Deserializer,de::{self,Visitor}};
use std::fmt;
use std::path::{Path,PathBuf};

pub const MAX_REPORT_BYTES:usize=16*1024;
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Size,Malformed,Directory,Inconsistent}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Login{SignedOut,ReportedClaudeAi,OtherMethod,Unknown}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Plan{Free,Pro,Max,Ultra,Team,Enterprise,Unknown}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Report{
    pub login:Login,pub plan:Plan,pub identity_present:bool,pub expiry_present:bool,
}
/// Operator-only path projection. No credentials or login state.
pub struct ExternalPaths{pub home:PathBuf,pub config:PathBuf,pub temp:PathBuf}

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Raw<'a>{
    logged_in:bool,
    auth_method:&'a str,
    api_provider:Option<&'a str>,
    config_directory:PathBuf,
    subscription_type:Option<&'a str>,
    #[serde(default,deserialize_with="presence")]
    email:bool,
    #[serde(default,deserialize_with="presence")]
    org_id:bool,
    #[serde(default,deserialize_with="presence")]
    login_expires_at:bool,
}
/// Observe whether a nullable string contains text, including escaped
/// Unicode, without retaining its value in the decoded report or Raw.
/// Do not coerce numeric/array/object fields to identity evidence.
fn presence<'de,D:Deserializer<'de>>(deserializer:D)->Result<bool,D::Error>{
    struct Presence;
    impl<'de> Visitor<'de> for Presence{
        type Value=bool;
        fn expecting(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{
            f.write_str("a nullable string")
        }
        fn visit_none<E:de::Error>(self)->Result<bool,E>{Ok(false)}
        fn visit_unit<E:de::Error>(self)->Result<bool,E>{Ok(false)}
        fn visit_some<D:Deserializer<'de>>(self,d:D)->Result<bool,D::Error>{
            d.deserialize_str(self)
        }
        fn visit_str<E:de::Error>(self,value:&str)->Result<bool,E>{
            Ok(!value.trim().is_empty())
        }
    }
    deserializer.deserialize_option(Presence)
}
/// Accept only the same Windows drive-path spelling with or without the
/// extended-length prefix. The provider may print an ordinary DOS path
/// even though the reviewed path from std::fs::canonicalize is verbatim.
/// No case folding, relative paths, symlink resolution or UNC aliasing.
fn same_report_path(actual:&Path,expected:&Path)->bool{
    if actual==expected{return true;}
    #[cfg(windows)]
    {
        fn dos(path:&Path)->Option<&str>{
            let raw=path.to_str()?;
            Some(raw.strip_prefix(r"\\?\").unwrap_or(raw))
        }
        matches!((dos(actual),dos(expected)),(Some(a),Some(b)) if a==b)
    }
    #[cfg(not(windows))]
    {false}
}
/// Exact path spelling is required apart from the equivalent DOS prefix; alternate or missing directory evidence
/// must not be interpreted as the requested profile. The reported login is
/// only a local CLI claim, not proof of actual identity, validity or billing.
/// Unknown fields are ignored; duplicate known fields are rejected by serde.
pub fn decode(bytes:&[u8],exit_code:i32,expected:&Path)->Result<Report,Error>{
    if bytes.is_empty()||bytes.len()>MAX_REPORT_BYTES{return Err(Error::Size);}
    let raw:Raw<'_>=serde_json::from_slice(bytes).map_err(|_|Error::Malformed)?;
    if !super::path_shape(expected)||!super::path_shape(&raw.config_directory)||
        !same_report_path(&raw.config_directory,expected){return Err(Error::Directory);}
    let login=match (raw.logged_in,exit_code,raw.auth_method,raw.api_provider){
        (false,1,"none",_)=>Login::SignedOut,
        (true,0,"claude.ai",Some("firstParty"))=>Login::ReportedClaudeAi,
        (true,0,"none",_)=>return Err(Error::Inconsistent),
        (true,0,"api_key"|"api_key_helper"|"oauth_token"|"third_party",_)=>Login::OtherMethod,
        (true,0,_,_)=>Login::Unknown,
        _=>return Err(Error::Inconsistent),
    };
    let plan=if login==Login::ReportedClaudeAi{
        match raw.subscription_type{
            Some("free")=>Plan::Free,Some("pro")=>Plan::Pro,Some("max")=>Plan::Max,
            Some("ultra")=>Plan::Ultra,Some("team")=>Plan::Team,Some("enterprise")=>Plan::Enterprise,
            _=>Plan::Unknown,
        }
    }else{Plan::Unknown};
    Ok(Report{login,plan,
        identity_present:login==Login::ReportedClaudeAi&&raw.email&&raw.org_id,
        expiry_present:login==Login::ReportedClaudeAi&&raw.login_expires_at})
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    fn path()->PathBuf{
        #[cfg(windows)]{PathBuf::from(r"C:\profiles\first")}
        #[cfg(not(windows))]{PathBuf::from("/profiles/first")}
    }
    fn payload(logged:bool,method:&str,provider:&str,dir:&Path)->Vec<u8>{
        serde_json::to_vec(&serde_json::json!({"loggedIn":logged,"authMethod":method,
            "apiProvider":provider,"configDirectory":dir,"subscriptionType":"max",
            "email":"redacted@example.invalid","orgId":"example","loginExpiresAt":"2027-01-01",
            "futureField":{"ignored":true}})).unwrap()
    }
    #[test]
    fn exact_report_is_diagnostic_and_redacted(){
        let dir=path();
        let r=decode(&payload(true,"claude.ai","firstParty",&dir),0,&dir).unwrap();
        assert_eq!(r,Report{login:Login::ReportedClaudeAi,plan:Plan::Max,identity_present:true,expiry_present:true});
        assert!(!format!("{r:?}").contains("@"));
    }
    #[cfg(windows)]
    #[test]
    fn report_accepts_only_matching_dos_and_verbatim_spelling(){
        let canonical=PathBuf::from(r"\\?\C:\profiles\first");
        let dos=PathBuf::from(r"C:\profiles\first");
        assert!(decode(&payload(true,"claude.ai","firstParty",&dos),0,&canonical).is_ok());
        let other=PathBuf::from(r"C:\profiles\second");
        assert_eq!(decode(&payload(true,"claude.ai","firstParty",&other),0,&canonical),Err(Error::Directory));
    }
    #[test]
    fn other_methods_do_not_claim_subscription(){
        let dir=path();
        for method in ["api_key","api_key_helper","oauth_token","third_party"]{
            let r=decode(&payload(true,method,"firstParty",&dir),0,&dir).unwrap();
            assert_eq!(r.login,Login::OtherMethod);assert_eq!(r.plan,Plan::Unknown);
            assert!(!r.identity_present);
        }
        assert_eq!(decode(&payload(true,"claude.ai","other",&dir),0,&dir).unwrap().login,Login::Unknown);
    }
    #[test]
    fn nullable_and_escaped_identity_fields_project_without_retaining_text(){
        let dir=path();
        let base=String::from_utf8(payload(true,"claude.ai","firstParty",&dir)).unwrap();
        let escaped=base.replace("redacted@example.invalid",r"red\u0061cted@example.invalid")
            .replace("\"example\"",r#""org\u00e1""#);
        let report=decode(escaped.as_bytes(),0,&dir).unwrap();
        assert!(report.identity_present);
        assert!(report.expiry_present);
        assert!(!format!("{report:?}").contains("redacted"));
        let nullable=base.replace("\"redacted@example.invalid\"","null")
            .replace("\"2027-01-01\"","null");
        let report=decode(nullable.as_bytes(),0,&dir).unwrap();
        assert!(!report.identity_present);
        assert!(!report.expiry_present);
        let invalid=base.replace("\"redacted@example.invalid\"","42");
        assert_eq!(decode(invalid.as_bytes(),0,&dir),Err(Error::Malformed));
    }
    #[test]
    fn directory_exit_and_duplicate_fields_are_checked(){
        let dir=path();let other=dir.join("other");
        assert_eq!(decode(&payload(true,"claude.ai","firstParty",&other),0,&dir),Err(Error::Directory));
        assert_eq!(decode(&payload(true,"claude.ai","firstParty",&dir),1,&dir),Err(Error::Inconsistent));
        assert_eq!(decode(&payload(false,"none","firstParty",&dir),1,&dir).unwrap().login,Login::SignedOut);
        assert_eq!(decode(br#"{"loggedIn":true,"loggedIn":false}"#,1,&dir),Err(Error::Malformed));
        assert_eq!(decode(&vec![0;MAX_REPORT_BYTES+1],0,&dir),Err(Error::Size));
    }
}
