//! Explicit local launch approval, distinct from worker identity or product
//! authorization. Cooperative scheduler-root lock required for all operations.
//! The holder of the approval key and a hostile local writer remain trusted.
use super::{Result,Path,PathBuf,Scope,Root,File,Read,directory,private_file,digest,output};
use super::sealed_result::{self,KeySpec};
use chacha20poly1305::{XChaCha20Poly1305,XNonce,aead::{Aead,KeyInit,Payload}};
use serde::{Deserialize,Serialize};
use sha2::{Sha256,Digest};
use std::{fs,io::{self,Write}};
const POLICY:&str="launch-approval.v1";
const MAX:u64=32768;
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy{version:u32,root:PathBuf,owner:String,workspace:String,project:Option<String>,conversation:Option<String>,key_sha256:String}
fn policy(root:&Root,s:&Scope,sha:&str)->Policy{
    Policy{version:1,root:root.path.clone(),owner:s.owner.as_str().into(),workspace:s.workspace.as_str().into(),
        project:s.project.as_ref().map(|p|p.as_str().into()),conversation:s.conversation.as_ref().map(|p|p.as_str().into()),key_sha256:sha.into()}
}
#[derive(Debug,Clone,PartialEq,Eq,Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Body{policy:Policy,config_sha256:String,job_binding:String,messages:PathBuf,results:PathBuf,expires_ms:u64,max_runs:u32}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Ticket{body:Body,nonce:[u8;24],tag:[u8;16]}
fn hash(raw:&[u8])->String{format!("{:x}",Sha256::digest(raw))}
fn read(p:&Path)->Result<Option<Vec<u8>>>{
    let m=match fs::symlink_metadata(p){
        Ok(_)=>private_file(p)?,
        Err(e) if e.kind()==io::ErrorKind::NotFound=>return Ok(None),
        Err(e)=>return Err(e.into())
    };
    if m.len()==0||m.len()>MAX{return Err("approval record size".into());}
    let mut raw=Vec::new();File::open(p)?.take(MAX+1).read_to_end(&mut raw)?;
    if raw.len() as u64!=m.len()||raw.len() as u64>MAX{return Err("approval record changed".into());}Ok(Some(raw))
}
fn write(p:&Path,raw:&[u8])->Result<()>{
    if raw.is_empty()||raw.len() as u64>MAX{return Err("approval record size".into());}
    let parent=p.parent().ok_or("approval path invalid")?;
    let mut t=tempfile::NamedTempFile::new_in(parent)?;
    t.write_all(raw)?;t.as_file().sync_all()?;
    t.persist_noclobber(p).map_err(|_|"approval exists or publication failed")?;
    #[cfg(unix)] File::open(parent)?.sync_all()?;
    Ok(())
}
fn paths(root:&Root,sha:&str)->Result<(PathBuf,PathBuf)>{
    digest(sha)?;Ok((root.path.join(format!("launch-{sha}.json")),root.path.join(format!("launch-{sha}.closed"))))
}
fn aad(body:&Body)->Result<Vec<u8>>{Ok(serde_json::to_vec(&("rustollama-local-launch-v1",body))?)}
fn tag(body:&Body,key:&[u8;32],nonce:&[u8;24])->Result<[u8;16]>{
    let cipher=XChaCha20Poly1305::new_from_slice(key).map_err(|_|"approval key invalid")?;
    let ct=cipher.encrypt(XNonce::from_slice(nonce),Payload{msg:&[],aad:&aad(body)?}).map_err(|_|"approval signing failed")?;
    ct.try_into().map_err(|_|"approval tag size".into())
}
fn verify(t:&Ticket,body:&Body,key:&[u8;32])->Result<()>{
    if &t.body!=body{return Err("approval context mismatch".into());}
    let cipher=XChaCha20Poly1305::new_from_slice(key).map_err(|_|"approval key invalid")?;
    let plain=cipher.decrypt(XNonce::from_slice(&t.nonce),Payload{msg:&t.tag,aad:&aad(body)?})
        .map_err(|_|"approval authentication failed")?;
    if !plain.is_empty(){return Err("approval payload invalid".into());}Ok(())
}
fn load_policy(root:&Root)->Result<Option<Policy>>{
    read(&root.path.join(POLICY))?.map(|raw|serde_json::from_slice(&raw).map_err(|_|"invalid launch policy".into())).transpose()
}
pub(super) fn init(root:&Root,s:&Scope,spec:&KeySpec)->Result<()>{
    let _k=sealed_result::key(spec,&[root.path.as_path()])?;
    write(&root.path.join(POLICY),&serde_json::to_vec(&policy(root,s,&spec.sha256))?)?;
    output(&serde_json::json!({"required":true,"key_sha256":spec.sha256,"product_authority":false}))
}
fn body(root:&Root,s:&Scope,spec:&KeySpec,sha:&str,binding:&str,messages:&Path,results:&Path,expires:u64,max_runs:u32)->Result<Body>{
    digest(sha)?;digest(binding)?;
    let p=load_policy(root)?.ok_or("launch approval policy not initialized")?;
    if p!=policy(root,s,&spec.sha256){return Err("launch policy scope/key mismatch".into());}
    let messages=directory(messages)?;let results=directory(results)?;
    let dirs=[root.path.as_path(),messages.as_path(),results.as_path()];
    for (i,a) in dirs.iter().enumerate(){for b in &dirs[i+1..]{if a.starts_with(b)||b.starts_with(a){return Err("overlapping approval roots".into());}}}
    if !(1..=32).contains(&max_runs){return Err("launch run bound".into());}
    Ok(Body{policy:p,config_sha256:sha.into(),job_binding:binding.into(),messages,results,expires_ms:expires,max_runs})
}
fn count(root:&Root)->Result<()>{
    let mut n=0;for entry in fs::read_dir(&root.path)?{let e=entry?;
        if e.file_name().to_str().is_some_and(|s|s.starts_with("launch-")&&s.ends_with(".json")){
            private_file(&e.path())?;n+=1;if n>=512{return Err("launch approval capacity".into());}
        }
    }Ok(())
}
pub(super) fn issue(root:&Root,s:&Scope,spec:&KeySpec,sha:&str,binding:&str,messages:&Path,results:&Path,expires:u64,max_runs:u32,now:u64)->Result<()>{
    if expires<=now||expires-now>86_400_000{return Err("approval expiry".into());}
    let body=body(root,s,spec,sha,binding,messages,results,expires,max_runs)?;
    let (p,closed)=paths(root,sha)?;
    if read(&closed)?.is_some(){return Err("approval closed".into());}
    count(root)?;
    let key=sealed_result::key(spec,&[root.path.as_path(),body.messages.as_path(),body.results.as_path()])?;
    let mut nonce=[0_u8;24];getrandom::fill(&mut nonce).map_err(|_|"OS randomness unavailable")?;
    let tag=tag(&body,&key,&nonce)?;
    let t=Ticket{body,nonce,tag};
    write(&p,&serde_json::to_vec(&t)?)?;
    output(&serde_json::json!({"config_sha256":sha,"expires_ms":expires,"max_runs":max_runs,"issued":true,"single_launch":true}))
}
/// Check without consuming if consume=false; consume before Restore or effects.
/// A crash after consumption intentionally loses the approval, not its safety.
pub(super) fn authorize(root:&Root,s:&Scope,spec:Option<&KeySpec>,sha:&str,binding:&str,messages:&Path,results:&Path,expires:u64,max_runs:u32,now:u64,consume:bool)->Result<()>{
    match (load_policy(root)?,spec){
        (None,None)=>return Ok(()),
        (Some(_),Some(_))=>{},
        _=>return Err("launch approval policy/key required; no fallback".into())
    }
    let spec=spec.ok_or("approval key required")?;
    if expires<=now||expires-now>86_400_000{return Err("approval expired".into());}
    let b=body(root,s,spec,sha,binding,messages,results,expires,max_runs)?;
    let (p,closed)=paths(root,sha)?;
    if read(&closed)?.is_some(){return Err("launch approval already closed".into());}
    let raw=read(&p)?.ok_or("launch approval missing")?;
    let t:Ticket=serde_json::from_slice(&raw).map_err(|_|"invalid launch approval")?;
    let k=sealed_result::key(spec,&[root.path.as_path(),b.messages.as_path(),b.results.as_path()])?;
    verify(&t,&b,&k)?;
    if consume{
        write(&closed,&serde_json::to_vec(&("consumed",hash(&raw)))?)?;
    }
    Ok(())
}
pub(super) fn status(root:&Root,s:&Scope,sha:&str,revoke:bool)->Result<()>{
    let p=load_policy(root)?.ok_or("launch policy missing")?;
    if p!=policy(root,s,&p.key_sha256){return Err("launch policy scope mismatch".into());}
    let (ticket,closed)=paths(root,sha)?;
    let raw=read(&ticket)?.ok_or("approval missing")?;
    let t:Ticket=serde_json::from_slice(&raw).map_err(|_|"invalid approval record")?;
    if t.body.policy!=p||t.body.config_sha256!=sha{return Err("approval mismatch".into());}
    let fingerprint=hash(&raw);
    let status=match read(&closed)?{
        Some(raw)=>{
            let (state,h):(String,String)=serde_json::from_slice(&raw).map_err(|_|"invalid approval closure")?;
            if h!=fingerprint||!matches!(state.as_str(),"consumed"|"revoked"){return Err("approval closure mismatch".into());}
            if revoke{return Err("approval already closed".into());}
            state
        },
        None if revoke=>{write(&closed,&serde_json::to_vec(&("revoked",fingerprint))?)?;"revoked".into()},
        None=>"issued".into()
    };
    output(&serde_json::json!({"config_sha256":sha,"state":status,"expires_ms":t.body.expires_ms,"tag_verified":false,"live_worker_authenticated":false}))
}
#[cfg(test)]
mod tests{
    use super::*;
    fn body()->Body{
        Body{policy:Policy{version:1,root:"root".into(),owner:"o".into(),workspace:"w".into(),project:None,conversation:None,key_sha256:"a".repeat(64)},
        config_sha256:"b".repeat(64),job_binding:"c".repeat(64),messages:"m".into(),results:"r".into(),expires_ms:100,max_runs:1}
    }
    #[test]
    fn ticket_binds_every_field_and_key()->Result<()>{
        let b=body();let key=[7;32];let nonce=[5;24];
        let mut t=Ticket{tag:tag(&b,&key,&nonce)?,body:b.clone(),nonce};
        verify(&t,&b,&key)?;
        assert!(verify(&t,&b,&[9;32]).is_err());
        let mut changed=b.clone();changed.results="other".into();assert!(verify(&t,&changed,&key).is_err());
        changed=b.clone();changed.max_runs=2;assert!(verify(&t,&changed,&key).is_err());
        t.body=changed.clone();assert!(verify(&t,&changed,&key).is_err());
        t.body=b.clone();t.tag[0]^=1;assert!(verify(&t,&b,&key).is_err());Ok(())
    }
    #[test]
    fn immutable_closure_never_overwrites()->Result<()>{
        let d=tempfile::tempdir()?;
        let p=d.path().join("closed");
        write(&p,b"consumed")?;assert!(write(&p,b"revoked").is_err());
        assert_eq!(fs::read(p)?,b"consumed");Ok(())
    }
}
