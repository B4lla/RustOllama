//! One explicit HTTPS hop per approval. Signed CDN URLs remain in memory,
//! never in checkpoints, logs, Debug or return values to an untrusted model.
//! Host must redact reqwest errors and keep chain objects private.
use crate::download::{Range,Session,Progress,MAX_RANGE};
use ai_tool_broker::{Scope,Request,Action,Policy,Decision,Approval,Authorized,web_policy::RemotePolicy};
use sha2::{Sha256,Digest};
use std::{future::Future,net::{IpAddr,Ipv4Addr},time::Duration};
const MAX_HOPS:u8=3;
const HOP_MS:u64=120_000;
pub type Hash=[u8;32];
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Error{Denied,Expired,Stale,Invalid,Transport,Capacity,Cancelled,Store}
fn hash(b:&[u8])->Hash{Sha256::digest(b).into()}
fn target(url:&str)->Result<reqwest::Url,Error>{
    if url.len()>4096||!url.starts_with("https://")||url.contains('#')||url.contains('\\'){return Err(Error::Invalid);}
    let u=reqwest::Url::parse(url).map_err(|_|Error::Invalid)?;
    if u.as_str()!=url||u.scheme()!="https"||!u.username().is_empty()||u.password().is_some()
        ||u.port().is_some()||u.host_str().is_none()||u.path()=="/"{return Err(Error::Invalid);}
    Ok(u)
}
/// Linear hop state bound to an immutable range and owner. No Clone/Debug.
pub struct Hop{range:Range,url:String,seen:Vec<Hash>,count:u8,owner:Hash,issued:u64,expires:u64}
impl Hop{
    pub fn start(session:&Session<'_>,range:Range,owner:Hash,now:u64)->Result<Self,Error>{
        if owner!=session.owner()||range.bytes()>MAX_RANGE{return Err(Error::Denied);}
        session.preflight_upstream(&range,now).map_err(|_|Error::Store)?;
        let url=range.url().to_owned();target(&url)?;
        let expires=now.checked_add(HOP_MS).ok_or(Error::Expired)?;
        Ok(Self{range,url:url.clone(),seen:vec![hash(url.as_bytes())],count:0,owner,issued:now,expires})
    }
    fn check(&self,session:&Session<'_>,owner:Hash,now:u64)->Result<(),Error>{
        if owner!=self.owner||owner!=session.owner(){return Err(Error::Denied);}
        if now<self.issued||now>=self.expires||!self.range.upstream_live(now){return Err(Error::Expired);}
        session.preflight_upstream(&self.range,now).map_err(|_|Error::Store)
    }
    pub fn domain(&self)->Result<String,Error>{
        target(&self.url)?.host_str().map(str::to_owned).ok_or(Error::Invalid)
    }
    pub fn count(&self)->u8{self.count}
    fn fingerprint(&self)->Hash{
        let mut h=Sha256::new();h.update(b"f17-upstream-redirect-hop-v1");h.update(self.owner);
        h.update(self.range.fingerprint());h.update([self.count]);h.update(self.issued.to_le_bytes());h.update(self.expires.to_le_bytes());
        for v in &self.seen{h.update(v);}h.finalize().into()
    }
    fn redirect(mut self,status:u16,location:&str,now:u64)->Result<Self,Error>{
        if !matches!(status,301|302|303|307|308)||self.count>=MAX_HOPS||now<self.issued||now>=self.expires{
            return Err(Error::Denied);
        }
        // Absolute canonical URL only. No relative resolution, downgrade,
        // credential forwarding or inferred provider CDN allowlist.
        target(location)?;
        let digest=hash(location.as_bytes());if self.seen.contains(&digest){return Err(Error::Stale);}
        self.count+=1;self.seen.push(digest);self.url=location.into();Ok(self)
    }
}
pub struct Dns{request:Request,domain:String}
impl Dns{pub fn request(&self)->&Request{&self.request}}
pub fn dns(remote:&RemotePolicy,scope:&Scope,session:&Session<'_>,hop:&Hop,owner:Hash,now:u64)->Result<Dns,Error>{
    hop.check(session,owner,now)?;
    let t=remote.check_target(scope,&hop.url,hop.count).map_err(|_|Error::Denied)?;
    let base=remote.dns_request(scope,&hop.url,hop.count).map_err(|_|Error::Denied)?;
    let mut h=Sha256::new();h.update(b"f17-upstream-hop-dns-v1");h.update(base.fingerprint);h.update(hop.fingerprint());
    Ok(Dns{request:Request{scope:scope.clone(),action:Action::Network,fingerprint:h.finalize().into()},domain:t.domain().into()})
}
pub async fn resolve<C:Future<Output=()>>(d:Dns,a:Authorized,now:u64,cancel:C)->Result<Vec<IpAddr>,Error>{
    if !a.matches(&d.request,now){return Err(Error::Denied);}
    let lookup=tokio::time::timeout(Duration::from_secs(10),tokio::net::lookup_host((d.domain.as_str(),443)));
    let answers=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=lookup=>r.map_err(|_|Error::Transport)?.map_err(|_|Error::Transport)?};
    let mut ips=Vec::new();for a in answers{if !ips.contains(&a.ip()){if ips.len()==32{return Err(Error::Capacity);}ips.push(a.ip());}}
    if ips.is_empty(){return Err(Error::Transport);}Ok(ips)
}
pub fn request(remote:&RemotePolicy,scope:&Scope,session:&Session<'_>,hop:&Hop,owner:Hash,now:u64,
    answers:&[IpAddr],selected:Ipv4Addr)->Result<Request,Error>{
    hop.check(session,owner,now)?;
    let p=remote.plan_hop(scope,&hop.url,hop.count,answers,selected).map_err(|_|Error::Denied)?;
    let mut h=Sha256::new();h.update(b"f17-upstream-hop-get-v1");h.update(p.request().fingerprint);h.update(hop.fingerprint());
    Ok(Request{scope:scope.clone(),action:Action::Network,fingerprint:h.finalize().into()})
}
pub enum Outcome{Redirect(Hop),Appended(Progress)}
enum Received{Redirect(u16,String),Range(String,String,Vec<u8>)}
fn one(headers:&reqwest::header::HeaderMap,name:&str)->Result<String,Error>{
    let mut values=headers.get_all(name).iter();let v=values.next().ok_or(Error::Invalid)?.to_str().map_err(|_|Error::Invalid)?.to_owned();
    if values.next().is_some(){return Err(Error::Invalid);}Ok(v)
}
/// Never follows redirects internally. Returns an opaque next hop requiring
/// fresh DNS+Ask peer authorization; the range checkpoint does not advance.
/// A signed query string is not a credential to forward to another URL.
pub async fn fetch<C:Future<Output=()>>(remote:&RemotePolicy,scope:&Scope,session:&mut Session<'_>,hop:Hop,
    owner:Hash,answers:&[IpAddr],selected:Ipv4Addr,policy:&Policy,approval:Approval,
    mut current:impl FnMut()->Option<u64>,cancel:C)->Result<Outcome,Error>{
    let now=current().ok_or(Error::Denied)?;
    let req=request(remote,scope,session,&hop,owner,now,answers,selected)?;
    if policy.decide(&req)!=Decision::Ask||!policy.authorize(&req,Some(approval),now).map_err(|_|Error::Denied)?.matches(&req,now){return Err(Error::Denied);}
    let p=remote.plan_hop(scope,&hop.url,hop.count,answers,selected).map_err(|_|Error::Denied)?;
    let receive=async{
        let client=reqwest::Client::builder().use_rustls_tls().https_only(true).no_proxy().redirect(reqwest::redirect::Policy::none())
            .referer(false).http1_only().no_gzip().no_brotli().no_deflate().no_zstd()
            .connect_timeout(Duration::from_secs(10)).timeout(Duration::from_secs(120)).resolve(p.target().domain(),p.peer()).build().map_err(|_|Error::Transport)?;
        let mut builder=client.get(target(&hop.url)?).header("Accept-Encoding","identity")
            .header("Range",format!("bytes={}-{}",hop.range.start(),hop.range.end()));
        if let Some(e)=hop.range.etag(){builder=builder.header("If-Range",e);}
        let mut response=builder.send().await.map_err(|_|Error::Transport)?;
        p.check_peer(response.remote_addr().ok_or(Error::Transport)?).map_err(|_|Error::Denied)?;
        if response.url().as_str()!=hop.url{return Err(Error::Stale);}
        let status=response.status().as_u16();
        if matches!(status,301|302|303|307|308){
            // Do not read redirect bodies or carry any response headers
            // except the exact Location into the next review.
            return Ok(Received::Redirect(status,one(response.headers(),"location")?));
        }
        if status!=206||response.headers().get("content-encoding").is_some_and(|v|v.as_bytes()!=b"identity"){
            return Err(Error::Invalid);
        }
        let cr=one(response.headers(),"content-range")?;let etag=one(response.headers(),"etag")?;
        if response.content_length().is_some_and(|n|n!=hop.range.bytes()){return Err(Error::Invalid);}
        let mut bytes=Vec::new();let mut budget=remote.body_budget();
        while let Some(chunk)=response.chunk().await.map_err(|_|Error::Transport)?{
            let n=chunk.len() as u64;budget.charge(n,n).map_err(|_|Error::Capacity)?;
            if (bytes.len() as u64).checked_add(n).is_none_or(|n|n>hop.range.bytes()){return Err(Error::Capacity);}
            bytes.extend_from_slice(&chunk);
        }Ok(Received::Range(cr,etag,bytes))
    };
    let received=tokio::select!{biased;_=cancel=>return Err(Error::Cancelled),r=receive=>r?};
    drop(p);
    let next=current().filter(|n|*n>=now).ok_or(Error::Denied)?;
    hop.check(session,owner,next)?;
    match received{
        Received::Redirect(status,location)=>{
            let next=hop.redirect(status,&location,next)?;
            // Reject unlisted domains and policy redirect limit before
            // returning the next plan. DNS still requires separate consent.
            remote.check_target(scope,&next.url,next.count).map_err(|_|Error::Denied)?;
            Ok(Outcome::Redirect(next))
        },
        Received::Range(cr,etag,bytes)=>session.append_upstream(hop.range,&cr,&etag,&bytes,next)
            .map(Outcome::Appended).map_err(|_|Error::Store),
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn canonical_https_targets_only(){
        for u in ["http://example.com/a","https://user@example.com/a","https://example.com:443/a",
            "https://example.com/a#secret","https://example.com/a/../b","/relative"]{assert!(target(u).is_err());}
        assert!(target("https://example.com/a?signature=abcd").is_ok());
    }
}
