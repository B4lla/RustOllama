//! Explicit opt-in metadata GET only, using existing RemotePolicy.
use crate::upstream::{Plan,Snapshot,CAP};
use ai_tool_broker::{Scope,Request,Action,Policy,Decision,Approval,Authorized,web_policy::RemotePolicy};
use sha2::{Digest,Sha256};
use std::{future::Future,net::{IpAddr,Ipv4Addr},time::Duration};
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Denied,Stale,Transport,Capacity,Cancelled,Invalid,Unsupported}
pub struct Dns{request:Request,domain:String}
impl Dns{pub fn request(&self)->&Request{&self.request}}
pub fn dns(remote:&RemotePolicy,scope:&Scope,plan:&Plan,owner:[u8;32],now:u64)->Result<Dns,Error>{
    plan.live(owner,now).map_err(|_|Error::Denied)?;
    let target=remote.check_target(scope,plan.url(),0).map_err(|_|Error::Denied)?;
    let base=remote.dns_request(scope,plan.url(),0).map_err(|_|Error::Denied)?;
    let mut h=Sha256::new();h.update(b"f17-upstream-dns-v1");h.update(base.fingerprint);h.update(plan.fingerprint());
    Ok(Dns{request:Request{scope:scope.clone(),action:Action::Network,fingerprint:h.finalize().into()},domain:target.domain().to_owned()})
}
pub async fn resolve<C:Future<Output=()>>(d:Dns,a:Authorized,now:u64,cancel:C)->Result<Vec<IpAddr>,Error>{
    if !a.matches(&d.request,now){return Err(Error::Denied);}
    let lookup=tokio::time::timeout(Duration::from_secs(10),tokio::net::lookup_host((d.domain.as_str(),443)));
    let answers=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=lookup=>r.map_err(|_|Error::Transport)?.map_err(|_|Error::Transport)?};
    let mut ips=Vec::new();for a in answers{if !ips.contains(&a.ip()){if ips.len()==32{return Err(Error::Capacity);}ips.push(a.ip());}}
    if ips.is_empty(){return Err(Error::Transport);}Ok(ips)
}
pub fn request(remote:&RemotePolicy,scope:&Scope,plan:&Plan,owner:[u8;32],now:u64,answers:&[IpAddr],selected:Ipv4Addr)->Result<Request,Error>{
    plan.live(owner,now).map_err(|_|Error::Denied)?;
    let hop=remote.plan_hop(scope,plan.url(),0,answers,selected).map_err(|_|Error::Denied)?;
    let mut h=Sha256::new();h.update(b"f17-upstream-get-v1");h.update(plan.fingerprint());h.update(hop.request().fingerprint);
    Ok(Request{scope:scope.clone(),action:Action::Network,fingerprint:h.finalize().into()})
}
pub async fn fetch<C:Future<Output=()>>(remote:&RemotePolicy,scope:&Scope,plan:Plan,prior:Option<&Snapshot>,owner:[u8;32],
    answers:&[IpAddr],selected:Ipv4Addr,policy:&Policy,approval:Approval,mut current:impl FnMut()->Option<u64>,cancel:C)->Result<Snapshot,Error>{
    let now=current().ok_or(Error::Denied)?;
    let req=request(remote,scope,&plan,owner,now,answers,selected)?;
    if policy.decide(&req)!=Decision::Ask||!policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?.matches(&req,now){return Err(Error::Denied);}
    let hop=remote.plan_hop(scope,plan.url(),0,answers,selected).map_err(|_|Error::Denied)?;
    let receive=async{
        let client=reqwest::Client::builder().use_rustls_tls().https_only(true).no_proxy().redirect(reqwest::redirect::Policy::none())
            .referer(false).http1_only().no_gzip().no_brotli().no_deflate().no_zstd()
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(30)).resolve(hop.target().domain(),hop.peer()).build().map_err(|_|Error::Transport)?;
        let mut builder=client.get(plan.url()).header("Accept",plan.accept_header()).header("Accept-Encoding","identity");
        if let Some(e)=plan.etag(){builder=builder.header("If-None-Match",e);}
        let mut response=builder.send().await.map_err(|_|Error::Transport)?;
        hop.check_peer(response.remote_addr().ok_or(Error::Transport)?).map_err(|_|Error::Denied)?;
        if response.url().as_str()!=plan.url(){return Err(Error::Stale);}
        let status=response.status().as_u16();if !matches!(status,200|304){return Err(Error::Unsupported);}
        if response.headers().get("content-encoding").is_some_and(|v|v.as_bytes()!=b"identity"){return Err(Error::Unsupported);}
        if status==200{
            let media=response.headers().get("content-type").and_then(|v|v.to_str().ok()).and_then(|v|v.split(';').next()).map(str::trim);
            if !matches!(media,Some("application/json"|"application/vnd.docker.distribution.manifest.v2+json")){return Err(Error::Unsupported);}
        }
        let mut headers=response.headers().get_all("etag").iter();
        let etag=headers.next().map(|v|v.to_str().map(str::to_owned).map_err(|_|Error::Invalid)).transpose()?;
        if headers.next().is_some(){return Err(Error::Invalid);}
        if status==200&&response.content_length().is_some_and(|n|n>CAP as u64){return Err(Error::Capacity);}
        let mut budget=remote.body_budget();let mut bytes=Vec::new();
        while let Some(chunk)=response.chunk().await.map_err(|_|Error::Transport)?{
            let n=chunk.len() as u64;budget.charge(n,n).map_err(|_|Error::Capacity)?;
            if bytes.len().checked_add(chunk.len()).is_none_or(|n|n>CAP||(status==304&&n!=0)){return Err(Error::Capacity);}
            bytes.extend_from_slice(&chunk);
        }Ok((status,etag,bytes))
    };
    let(status,etag,body)=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=receive=>r?};
    drop(hop);
    let next=current().filter(|n|*n>=now).ok_or(Error::Denied)?;
    plan.accept(status,etag.as_deref(),&body,prior,next,true).map_err(|_|Error::Invalid)
}
