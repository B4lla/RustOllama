//! Opt-in HTTPS range acquisition. One bounded range per explicit broker
//! authorization, no credentials, redirects, proxy, fallback or auto retry.
use crate::download::{Range,Session,Progress,MAX_RANGE};
use ai_tool_broker::{Scope,Request,Action,Authorized,Approval,Policy,Decision,web_policy::RemotePolicy};
use sha2::{Digest,Sha256};
use std::{future::Future,net::{IpAddr,Ipv4Addr},time::Duration};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Denied,Stale,Transport,Capacity,Cancelled,Integrity,Store}
pub struct Dns{request:Request,domain:String}
impl Dns{pub fn request(&self)->&Request{&self.request}}
pub fn dns(policy:&RemotePolicy,scope:&Scope,r:&Range,owner_verified:bool)->Result<Dns,Error>{
    if !owner_verified||r.is_upstream(){return Err(Error::Denied);}
    let target=policy.check_target(scope,r.url(),0).map_err(|_|Error::Denied)?;
    let request=policy.dns_request(scope,r.url(),0).map_err(|_|Error::Denied)?;
    Ok(Dns{request,domain:target.domain().to_owned()})
}
pub async fn resolve<C:Future<Output=()>>(d:Dns,a:Authorized,now:u64,cancel:C)->Result<Vec<IpAddr>,Error>{
    if !a.matches(&d.request,now){return Err(Error::Denied);}
    let lookup=tokio::time::timeout(Duration::from_secs(10),tokio::net::lookup_host((d.domain.as_str(),443)));
    let answers=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=lookup=>r.map_err(|_|Error::Transport)?.map_err(|_|Error::Transport)?};
    let mut ips=Vec::new();for a in answers{if !ips.contains(&a.ip()){if ips.len()==32{return Err(Error::Capacity);}ips.push(a.ip());}}
    if ips.is_empty(){return Err(Error::Transport);}Ok(ips)
}
pub fn request(remote:&RemotePolicy,scope:&Scope,r:&Range,answers:&[IpAddr],selected:Ipv4Addr,owner_verified:bool)->Result<Request,Error>{
    if !owner_verified||r.is_upstream()||r.bytes()>MAX_RANGE{return Err(Error::Denied);}
    let hop=remote.plan_hop(scope,r.url(),0,answers,selected).map_err(|_|Error::Denied)?;
    let mut h=Sha256::new();h.update(b"f17-download-range-get-v1");h.update(hop.request().fingerprint);h.update(r.fingerprint());
    Ok(Request{scope:scope.clone(),action:Action::Network,fingerprint:h.finalize().into()})
}
pub async fn fetch<C:Future<Output=()>>(remote:&RemotePolicy,scope:&Scope,session:&mut Session<'_>,r:Range,answers:&[IpAddr],selected:Ipv4Addr,
    policy:&Policy,approval:Approval,verified_owner:[u8;32],mut current:impl FnMut()->Option<u64>,cancel:C)->Result<Progress,Error>{
    if verified_owner!=session.owner(){return Err(Error::Denied);}
    let now=current().ok_or(Error::Denied)?;
    session.validate_range(&r).map_err(|_|Error::Stale)?;
    let req=request(remote,scope,&r,answers,selected,true)?;
    if policy.decide(&req)!=Decision::Ask||!policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?.matches(&req,now){return Err(Error::Denied);}
    let hop=remote.plan_hop(scope,r.url(),0,answers,selected).map_err(|_|Error::Denied)?;
    let receive=async{
        let client=reqwest::Client::builder().use_rustls_tls().https_only(true).no_proxy().redirect(reqwest::redirect::Policy::none())
            .referer(false).http1_only().no_gzip().no_brotli().no_deflate().no_zstd()
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(120)).resolve(hop.target().domain(),hop.peer()).build().map_err(|_|Error::Transport)?;
        let mut builder=client.get(r.url()).header("Accept-Encoding","identity").header("Range",format!("bytes={}-{}",r.start(),r.end()));
        if let Some(e)=r.etag(){builder=builder.header("If-Range",e);}
        let mut response=builder.send().await.map_err(|_|Error::Transport)?;
        hop.check_peer(response.remote_addr().ok_or(Error::Transport)?).map_err(|_|Error::Denied)?;
        if response.url().as_str()!=r.url()||response.status().as_u16()!=206{return Err(Error::Integrity);}
        if response.headers().get("content-encoding").is_some_and(|v|v.as_bytes()!=b"identity"){return Err(Error::Integrity);}
        fn one(headers:&reqwest::header::HeaderMap,name:&str)->Result<String,Error>{
            let mut values=headers.get_all(name).iter();let v=values.next().ok_or(Error::Integrity)?.to_str().map_err(|_|Error::Integrity)?.to_owned();
            if values.next().is_some(){return Err(Error::Integrity);}Ok(v)
        }
        let content_range=one(response.headers(),"content-range")?;let etag=one(response.headers(),"etag")?;
        if response.content_length().is_some_and(|n|n!=r.bytes()){return Err(Error::Integrity);}
        let mut budget=remote.body_budget();let mut bytes=Vec::new();
        while let Some(chunk)=response.chunk().await.map_err(|_|Error::Transport)?{
            let n=chunk.len() as u64;budget.charge(n,n).map_err(|_|Error::Capacity)?;
            if (bytes.len() as u64).checked_add(n).is_none_or(|n|n>r.bytes()){return Err(Error::Capacity);}
            bytes.extend_from_slice(&chunk);
        }Ok((content_range,etag,bytes))
    };
    let (cr,etag,body)=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=receive=>r?};
    drop(hop);
    current().filter(|n|*n>=now).ok_or(Error::Denied)?;
    session.append(r,206,&cr,&etag,&body,true,true).map_err(|_|Error::Store)
}
