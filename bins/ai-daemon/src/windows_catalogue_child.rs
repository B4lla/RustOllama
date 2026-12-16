//! Internal one-shot worker. stdout is a bounded rendezvous record, never
//! human output or a general control channel. Product lease is retained
//! from credential reopen through the authenticated catalogue exchange.
use ai_daemon::windows_product_credentials::WindowsProductCredentials;
use ai_provider_gateway::claude::manual::{ProcessRef,os_identity::WindowsRetained,native::catalog::windows::principal::Principal};
use std::{ffi::OsString,io::{self,Write},path::Path};

fn invalid()->io::Error{io::Error::other("Windows product catalogue unavailable")}
fn number<T:std::str::FromStr>(s:&OsString)->io::Result<T>{
    let s=s.to_str().filter(|s|!s.is_empty()&&s.len()<=20&&s.bytes().all(|b|b.is_ascii_digit())).ok_or_else(invalid)?;
    s.parse().map_err(|_|invalid())
}
fn hash(s:&OsString)->io::Result<[u8;32]>{
    let s=s.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).ok_or_else(invalid)?;
    let mut result=[0;32];
    for (i,b) in result.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_|invalid())?;}
    if result==[0;32]{return Err(invalid());}Ok(result)
}
pub(super) async fn run(args:&[OsString])->io::Result<()>{
    let [cmd,root,installation,pid,start,ui,confirm]=args else{return Err(invalid());};
    if cmd!="lab-win-product-catalogue-child"||confirm!="--confirm-independent-backup-boundary-v1"{return Err(invalid());}
    let root=Path::new(root);let ui=Path::new(ui);
    if !root.is_absolute()||!ui.is_absolute(){return Err(invalid());}
    let expected=ProcessRef{pid:number(pid)?,start_identity:number(start)?};
    if expected.pid==std::process::id(){return Err(invalid());}
    let principal=Principal::current().map_err(|_|invalid())?;
    let retained=WindowsRetained::open(&expected,Some(ui)).map_err(|_|invalid())?;
    let token=principal.pin_process(&expected).map_err(|_|invalid())?;
    let mut host=WindowsProductCredentials::reopen(root,hash(installation)?,true).await.map_err(|_|invalid())?;
    principal.recheck_peer(&token).map_err(|_|invalid())?;
    retained.require_alive(Some(ui)).map_err(|_|invalid())?;
    let listener=host.arm_credential_catalogue(&expected,ui).map_err(|_|invalid())?;
    let name=listener.name().as_str().as_bytes();
    if name.is_empty()||name.len()>128{return Err(invalid());}
    {
        let mut out=io::stdout().lock();
        out.write_all(&(name.len() as u32).to_be_bytes())?;
        out.write_all(name)?;
        out.flush()?;
    }
    host.serve_credential_catalogue(listener).await.map_err(|_|invalid())
}
