//! Foreground trusted-host orchestration for an already reviewed installed
//! remote MCP connector. No new credential store, provider registration,
//! authority, persisted grants, automatic fallback or tool invocation.
//! The caller owns the authenticated account fence for the entire flow.
use crate::{Approval,Decision,Policy,Request,connector_http as http,
    connector_oauth::{self as oauth,custody::Book},connectors::{ConnectorManager,Binding as ToolBinding,AccountKey,Transport},
    marketplace_catalog::{Entry,Channel},mcp_discovery as mcp,oauth_loopback,
    web_policy::RemotePolicy};
use std::{future::Future,net::{IpAddr,Ipv4Addr}};
type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{Denied,Expired,Stale,Random,OAuth(oauth::Error),Loopback(oauth_loopback::Error),Http(http::Error),Mcp(mcp::Error)}
type Result<T>=std::result::Result<T,Error>;
/// Callback belongs to the authenticated host/UI. It must return a fresh
/// exact Approval only after genuine user consent. Never synthesize Ask
/// from a model-supplied boolean. Network requests contain only hashes;
/// the host is responsible for showing canonical target and consequences.
pub trait Host{
    fn current(&mut self)->Option<u64>;
    fn approve(&mut self,request:&Request,description:&str,deadline:u64)->Result<Approval>;
    /// Private UI handoff to OS browser. Never log or send URL to model.
    fn open_authorization(&mut self,url:&str)->Result<()>;
}
fn clock(h:&mut impl Host,deadline:u64)->Result<u64>{
    h.current().filter(|n|*n>0&&*n<deadline).ok_or(Error::Expired)
}
fn ask(h:&mut impl Host,policy:&Policy,request:&Request,description:&str,deadline:u64)->Result<Approval>{
    clock(h,deadline)?;
    if policy.decide(request)!=Decision::Ask{return Err(Error::Denied);}
    let a=h.approve(request,description,deadline)?;
    clock(h,deadline)?;Ok(a)
}
fn fresh()->Result<Hash>{
    let mut epoch=[0;32];getrandom::fill(&mut epoch).map_err(|_|Error::Random)?;
    if epoch==[0;32]{return Err(Error::Random);}Ok(epoch)
}
fn installed(manager:&ConnectorManager,b:&oauth::Binding,entry:&Entry)->Result<()>{
    if manager.scope()!=&b.scope||entry.key.id!=b.connector||entry.manifest_sha256!=b.manifest
        ||entry.channel!=Channel::RemoteHttp||!manager.installed().any(|m|m.connector==b.connector
            &&m.version==entry.key.version&&m.manifest_sha256==b.manifest&&m.transport==Transport::RemoteHttp){
        return Err(Error::Stale);
    }Ok(())
}
async fn resolve<C:Future<Output=()>>(h:&mut impl Host,p:&Policy,d:http::Dns,description:&str,deadline:u64,cancel:C)
    ->Result<(Vec<IpAddr>,Ipv4Addr)>{
    let a=ask(h,p,d.request(),description,deadline)?;
    let now=clock(h,deadline)?;
    let auth=p.authorize(d.request(),Some(a),now).map_err(|_|Error::Denied)?;
    let answers=http::resolve(d,auth,now,cancel).await.map_err(Error::Http)?;
    let selected=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None}).ok_or(Error::Denied)?;
    clock(h,deadline)?;Ok((answers,selected))
}
/// Complete PKCE, loopback and token exchange with independently verified
/// OAuth Metadata. Secrets stay in the flow and then Book, not returned.
/// A host must journal connection intent and reconcile uncertain remote
/// outcomes separately; failure here is never an instruction to retry.
pub async fn connect<H,C,F>(manager:&mut ConnectorManager,book:&mut Book,entry:&Entry,binding:&oauth::Binding,
    metadata:oauth::Metadata,remote:&RemotePolicy,policy:&Policy,deadline:u64,host:&mut H,
    host_authorized:bool,mut cancel:F)->Result<oauth::custody::View>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized{return Err(Error::Denied);}
    installed(manager,binding,entry)?;
    let now=clock(host,deadline)?;
    // Bind before constructing redirect, and invalidate previous exposures
    // before browser/network. No implicit reuse of an old account epoch.
    let listener=oauth_loopback::Listener::bind(true).await.map_err(Error::Loopback)?;
    let key=AccountKey{connector:binding.connector.clone(),account:binding.account.clone()};
    manager.disconnect(&key).map_err(|_|Error::Stale)?;
    let plan=oauth::Plan::new(binding.clone(),entry,metadata,listener.port(),now,deadline,true).map_err(Error::OAuth)?;
    let a=ask(host,policy,plan.request(),&format!("Authorize account {} for resource {} via issuer {} with scopes {:?}",
        binding.account,plan.metadata().resource(),plan.metadata().issuer(),plan.metadata().scopes()),deadline)?;
    let browser=plan.authorize_browser(policy,a,binding,clock(host,deadline)?).map_err(Error::OAuth)?;
    host.open_authorization(&browser.authorization_url())?;
    let exchange=listener.receive(browser,binding,||host.current(),cancel()).await.map_err(Error::Loopback)?;
    let a=ask(host,policy,exchange.request(),"Exchange the exact loopback authorization code",deadline)?;
    let request=exchange.authorize_exchange(policy,a,binding,clock(host,deadline)?).map_err(Error::OAuth)?;
    let dns=http::token_dns(remote,&request,binding,clock(host,deadline)?).map_err(Error::Http)?;
    let (answers,selected)=resolve(host,policy,dns,&format!("Resolve reviewed token endpoint {}",request.endpoint()),deadline,cancel()).await?;
    let post=http::token_post(remote,&request,binding,clock(host,deadline)?,&answers,selected).map_err(Error::Http)?;
    let a=ask(host,policy,post.request(),&format!("POST exact token exchange to {} via {}",post.endpoint(),post.peer()),deadline)?;
    drop(post);
    let token=http::exchange(remote,request,binding,&answers,selected,policy,a,||host.current(),cancel()).await.map_err(Error::Http)?;
    let now=clock(host,deadline)?;
    installed(manager,binding,entry)?;
    book.admit(manager,binding,token,now,true,false).map_err(Error::OAuth)?;
    book.view(binding,now).map_err(Error::OAuth)
}
/// Discover on a live account from Book. The caller must choose the exact
/// target/resource and verify authoritative account and policy revisions.
/// Only complete stateless protocol snapshots are returned; no tools/call.
pub async fn discover<H,C,F>(manager:&mut ConnectorManager,book:&mut Book,binding:&oauth::Binding,
    target:&mcp::Target,remote:&RemotePolicy,policy:&Policy,deadline:u64,host:&mut H,
    host_authorized:bool,mut cancel:F)->Result<mcp::Snapshot>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized||!matches_target(binding,target){return Err(Error::Denied);}
    let now=clock(host,deadline)?;
    let token=book.token(manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
    let deadline=deadline.min(token.expires());
    let mut session=mcp::Session::start(manager,target.clone(),fresh()?,now,deadline,true).map_err(Error::Mcp)?;
    loop{
        let now=clock(host,deadline)?;
        let page=session.next(target,now).map_err(Error::Mcp)?;
        let step=ask(host,policy,page.request(),&format!("Review tools/list page {} for {}",page.id(),page.endpoint()),deadline)?;
        let dns=http::tools_dns(remote,&page,target,token,clock(host,deadline)?).map_err(Error::Http)?;
        let (answers,selected)=resolve(host,policy,dns,&format!("Resolve MCP endpoint {}",page.endpoint()),deadline,cancel()).await?;
        let post=http::tools_post(remote,&page,target,token,clock(host,deadline)?,&answers,selected).map_err(Error::Http)?;
        let a=ask(host,policy,post.request(),&format!("POST reviewed tools/list to {} via {}",post.endpoint(),post.peer()),deadline)?;
        drop(post);
        if http::fetch_tools(remote,&mut session,page,target,token,&answers,selected,policy,step,a,
            ||host.current(),cancel()).await.map_err(Error::Http)?{break;}
    }
    session.finish(target,clock(host,deadline)?).map_err(Error::Mcp)
}
fn matches_target(binding:&oauth::Binding,target:&mcp::Target)->bool{
    binding.scope==target.scope&&binding.connector==target.binding.key.connector&&binding.account==target.binding.key.account
        &&binding.manifest==target.binding.manifest_sha256&&binding.policy_revision==target.binding.policy_revision
        &&binding.account_epoch==target.account_epoch
}
/// Publish selected reviewed schemas with modes Off, bounded by token TTL.
/// The host supplies the live upper-grant intersection for each descriptor.
/// No credential is exposed and no invocation authorization is returned.
pub fn publish(manager:&mut ConnectorManager,book:&mut Book,binding:&oauth::Binding,target:&mcp::Target,
    snapshot:&mcp::Snapshot,reviewed:&[mcp::ReviewedTool],expected:Hash,now:u64,host_authorized:bool,
    mut upper_allows:impl FnMut(&ToolBinding,&mcp::ReviewedTool)->bool)->Result<()>{
    if !host_authorized||!matches_target(binding,target)||expected!=snapshot.digest()
        ||reviewed.iter().any(|t|!upper_allows(&target.binding,t)){return Err(Error::Denied);}
    let expires=book.token(manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?.expires();
    snapshot.publish_until(manager,target,reviewed,expected,now,expires,true).map_err(Error::Mcp)
}
