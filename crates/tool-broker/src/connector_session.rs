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
pub enum Error{Denied,Expired,Stale,Random,Discovery(crate::oauth_discovery::Error),OAuth(oauth::Error),Loopback(oauth_loopback::Error),Http(http::Error),Mcp(mcp::Error),Legacy(crate::mcp_legacy::Error),Call(crate::mcp_call::Error)}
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
    host_authorized:bool,cancel:F)->Result<oauth::custody::View>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    connect_with_rotation(manager,book,entry,binding,metadata,None,remote,policy,deadline,host,host_authorized,cancel).await
}

/// Rotating refresh is opt-in and must be bound to the exact browser
/// approval. The caller verifies provider support and consent evidence.
pub async fn connect_with_rotation<H,C,F>(manager:&mut ConnectorManager,book:&mut Book,entry:&Entry,binding:&oauth::Binding,
    metadata:oauth::Metadata,rotation:Option<oauth::Rotation>,remote:&RemotePolicy,policy:&Policy,deadline:u64,host:&mut H,
    host_authorized:bool,mut cancel:F)->Result<oauth::custody::View>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized{return Err(Error::Denied);}
    installed(manager,binding,entry)?;
    let now=clock(host,deadline)?;
    book.preflight_login(manager,binding,now,true).map_err(Error::OAuth)?;
    // Bind before constructing redirect, and invalidate previous exposures
    // before browser/network. No implicit reuse of an old account epoch.
    let listener=oauth_loopback::Listener::bind(true).await.map_err(Error::Loopback)?;
    let key=AccountKey{connector:binding.connector.clone(),account:binding.account.clone()};
    manager.disconnect(&key).map_err(|_|Error::Stale)?;
    let plan=oauth::Plan::new(binding.clone(),entry,metadata,listener.port(),now,deadline,true).map_err(Error::OAuth)?;
    let plan=match rotation{
        Some(review)=>plan.rotating_refresh(review).map_err(Error::OAuth)?,
        None=>plan,
    };
    let a=ask(host,policy,plan.request(),&format!("Authorize account {} for resource {} via issuer {} with scopes {:?}; reviewed refresh rotation until {:?}",
        binding.account,plan.metadata().resource(),plan.metadata().issuer(),plan.metadata().scopes(),plan.refresh_until()),deadline)?;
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
    let dispatched=clock(host,deadline)?;
    let result=http::exchange(remote,request,binding,&answers,selected,policy,a,||host.current(),cancel()).await;
    let token=match result{
        Ok(t)=>t,
        Err(e)=>{book.lose_login(manager,binding,dispatched,true).map_err(Error::OAuth)?;return Err(Error::Http(e));}
    };
    let now=match clock(host,deadline){
        Ok(t) if t>=dispatched=>t,
        _=>{book.lose_login(manager,binding,dispatched,true).map_err(Error::OAuth)?;return Err(Error::Expired);}
    };
    installed(manager,binding,entry)?;
    if let Err(e)=book.admit(manager,binding,token,now,true,false){
        book.lose_login(manager,binding,now,true).map_err(Error::OAuth)?;
        return Err(Error::OAuth(e));
    }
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
    let now = clock(host, deadline)?;
    let token = book.token(manager, binding, &target.endpoint, target.authorization, now)
        .map_err(Error::OAuth)?;
    let deadline = deadline.min(token.expires());
    let mut time = legacy_clock(now, deadline, 300_000)?;
    let mut session = mcp::Session::start(manager, target.clone(), fresh()?, now, deadline, true)
        .map_err(Error::Mcp)?;
    loop {
        let now = time.now(host)?;
        let page = session.next(target, now).map_err(Error::Mcp)?;
        let step = legacy_ask(host, policy, page.request(),
            &format!("Review tools/list page {} for {}", page.id(), page.endpoint()), &mut time)?;
        let now = time.now(host)?;
        let dns = http::tools_dns(remote, &page, target, token, now).map_err(Error::Http)?;
        let answers = legacy_resolve(host, policy, dns,
            &format!("Resolve MCP endpoint {}", page.endpoint()), &mut time, &mut cancel).await?;
        let selected = answers.iter().find_map(|ip| match ip {
            IpAddr::V4(v) => Some(*v), _ => None,
        }).ok_or(Error::Denied)?;
        let now = time.now(host)?;
        let post = http::tools_post(remote, &page, target, token, now, &answers, selected)
            .map_err(Error::Http)?;
        let approval = legacy_ask(host, policy, post.request(),
            &format!("POST reviewed tools/list to {} via {}", post.endpoint(), post.peer()), &mut time)?;
        drop(post);
        let remaining = time.remaining(host)?;
        let done = tokio::time::timeout(remaining,
            http::fetch_tools(remote, &mut session, page, target, token, &answers, selected,
                policy, step, approval, || time.observe(host), cancel()))
            .await.map_err(|_| Error::Expired)?.map_err(Error::Http)?;
        time.now(host)?;
        if done {
            return session.finish(target, time.now(host)?).map_err(Error::Mcp);
        }
    }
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

async fn exchange_refresh<H,C,F>(binding:&oauth::Binding,plan:oauth::RefreshPlan,remote:&RemotePolicy,
    policy:&Policy,deadline:u64,host:&mut H,mut cancel:F)->Result<oauth::Token>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    let a=ask(host,policy,plan.request(),"Authorize exact reviewed refresh rotation",deadline)?;
    let request=plan.authorize(policy,a,binding,clock(host,deadline)?).map_err(Error::OAuth)?;
    let dns=http::token_dns(remote,&request,binding,clock(host,deadline)?).map_err(Error::Http)?;
    let(answers,selected)=resolve(host,policy,dns,&format!("Resolve refresh endpoint {}",request.endpoint()),deadline,cancel()).await?;
    let post=http::token_post(remote,&request,binding,clock(host,deadline)?,&answers,selected).map_err(Error::Http)?;
    let a=ask(host,policy,post.request(),&format!("POST exact refresh rotation to {} via {}",post.endpoint(),post.peer()),deadline)?;
    drop(post);
    http::exchange(remote,request,binding,&answers,selected,policy,a,||host.current(),cancel()).await.map_err(Error::Http)
}
/// Refresh consumes old token and invalidates exposures first. No fallback
/// or repeated refresh after ambiguity. Host journals before calling.
pub async fn refresh<H,C,F>(manager:&mut ConnectorManager,book:&mut Book,binding:&oauth::Binding,
    remote:&RemotePolicy,policy:&Policy,deadline:u64,host:&mut H,host_authorized:bool,cancel:F)
    ->Result<oauth::custody::View>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized{return Err(Error::Denied);}
    let started=clock(host,deadline)?;
    let plan=book.begin_refresh(manager,binding,started,true).map_err(Error::OAuth)?;
    let request=plan.request().fingerprint;
    let result=exchange_refresh(binding,plan,remote,policy,deadline,host,cancel).await;
    let now=host.current().filter(|t|*t>=started);
    match (result,now){
        (Ok(token),Some(t)) if t<deadline=>{
            if let Err(e)=book.finish_refresh(manager,binding,token,t,true){
                book.fail_refresh(binding,request,t).map_err(Error::OAuth)?;
                return Err(Error::OAuth(e));
            }
            book.view(binding,t).map_err(Error::OAuth)
        },
        (Err(e),t)=>{
            book.fail_refresh(binding,request,t.unwrap_or(started)).map_err(Error::OAuth)?;
            Err(e)
        },
        (_,t)=>{
            book.fail_refresh(binding,request,t.unwrap_or(started)).map_err(Error::OAuth)?;
            Err(Error::Expired)
        },
    }
}
#[derive(Debug)]
pub struct Disconnected{
    pub local:oauth::custody::State,
    pub remote_requested:bool,
    pub statuses:Vec<oauth::revocation::Status>,
}
/// Local exposure is withdrawn before optional remote revocation. Each
/// token is sent once, only against the exact retired account epoch.
/// Never claim remote acknowledgement from a local-only logout.
pub async fn disconnect<H,C,F>(manager:&mut ConnectorManager,book:&mut Book,binding:&oauth::Binding,
    remote:&RemotePolicy,policy:&Policy,deadline:u64,host:&mut H,host_authorized:bool,remote_requested:bool,
    mut cancel:F)->Result<Disconnected>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized{return Err(Error::Denied);}
    let started=clock(host,deadline)?;
    let Some(mut batch)=book.disconnect(manager,binding,started,true,remote_requested).map_err(Error::OAuth)? else{
        let local=book.view(binding,started).map_err(Error::OAuth)?.state;
        return Ok(Disconnected{local,remote_requested,statuses:Vec::new()});
    };
    let id=batch.id();
    let mut last=started;
    let work:Result<()>=async{
        loop{
            let now=clock(host,deadline)?;
            if now<last||!book.revocation_live(binding,id,now){return Err(Error::Stale);}
            last=now;
            let Some((kind,request))=batch.next(binding,now).map_err(Error::OAuth)? else{break;};
            let a=ask(host,policy,&request,&format!("Revoke {:?} token for retired account {}",kind,binding.account),deadline)?;
            let now=clock(host,deadline)?;
            if now<last||!book.revocation_live(binding,id,now){return Err(Error::Stale);}
            last=now;
            let attempt=batch.authorize_next(binding,policy,a,now,true).map_err(Error::OAuth)?;
            let dns=http::revocation::plan_dns(remote,&attempt,binding,now).map_err(Error::Http)?;
            let(answers,selected)=resolve(host,policy,dns,&format!("Resolve revocation endpoint {}",attempt.endpoint()),deadline,cancel()).await?;
            let post=http::revocation::plan_post(remote,&attempt,binding,clock(host,deadline)?,&answers,selected).map_err(Error::Http)?;
            let a=ask(host,policy,post.request(),&format!("POST exact revocation to {} via {selected}:443",post.endpoint()),deadline)?;
            drop(post);
            let receipt=http::revocation::send(remote,attempt,binding,&answers,selected,policy,a,|batch_id|{
                let now=host.current().filter(|n|*n>=last&&*n<deadline)?;
                if batch_id!=id||!book.revocation_live(binding,id,now){return None;}
                last=now;Some(now)
            },cancel()).await;
            let t=host.current().filter(|n|*n>=last).unwrap_or(last);
            last=t;
            batch.finish(receipt,t).map_err(Error::OAuth)?;
            // No replay or automatic second operation after uncertain result.
            if batch.statuses().iter().any(|s|s.outcome==oauth::revocation::Outcome::Unknown){return Err(Error::Stale);}
        }
        Ok(())
    }.await;
    if work.is_err(){batch.abandon(last).map_err(Error::OAuth)?;}
    let local=book.finish_revocation(binding,&batch,last).map_err(Error::OAuth)?;
    Ok(Disconnected{local,remote_requested,statuses:batch.statuses()})
}


/// Explicitly registered public client and chosen issuer, obtained from
/// trusted host configuration. These are not provider credentials.
/// Neither a discovered issuer nor a seed profile grants network access.
pub struct DiscoverySelection<'a>{
    pub issuer:&'a str,
    pub client_id:&'a str,
    pub scopes:Vec<String>,
}
struct DiscoveryClock{last:u64,deadline:u64,blocked:bool}
impl DiscoveryClock{
    fn observe(&mut self,host:&mut impl Host)->Option<u64>{
        if self.blocked{return None;}
        let Some(now)=host.current().filter(|n|*n>=self.last&&*n<self.deadline)else{
            self.blocked=true;return None;
        };
        self.last=now;Some(now)
    }
    fn now(&mut self,host:&mut impl Host)->Result<u64>{self.observe(host).ok_or(Error::Expired)}
    fn remaining(&mut self,host:&mut impl Host)->Result<std::time::Duration>{
        let now=self.now(host)?;
        Ok(std::time::Duration::from_millis(self.deadline-now))
    }
}
async fn discover_document<H,C,F>(session:&mut crate::oauth_discovery::Session,scope:&crate::Scope,
    remote:&RemotePolicy,policy:&Policy,clock:&mut DiscoveryClock,host:&mut H,mut cancel:F)->Result<()>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    let t=clock.now(host)?;
    let fetch=session.next(scope,t).map_err(Error::Discovery)?;
    let description=format!("Review {:?} OAuth metadata for {}",fetch.kind(),fetch.url());
    let stage=ask(host,policy,fetch.request(),&description,clock.deadline)?;
    clock.now(host)?;
    let dns=http::metadata_dns(remote,&fetch).map_err(Error::Http)?;
    let a=ask(host,policy,dns.request(),&format!("Resolve reviewed metadata host for {}",fetch.url()),clock.deadline)?;
    let t=clock.now(host)?;
    let auth=policy.authorize(dns.request(),Some(a),t).map_err(|_|Error::Denied)?;
    let remaining=clock.remaining(host)?;
    let answers=tokio::time::timeout(remaining,http::resolve(dns,auth,t,cancel()))
        .await.map_err(|_|Error::Expired)?.map_err(Error::Http)?;
    let selected=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
        .ok_or(Error::Denied)?;
    clock.now(host)?;
    let req=http::metadata_get(remote,&fetch,&answers,selected).map_err(Error::Http)?;
    let get=ask(host,policy,&req,&format!("GET reviewed metadata {} via {selected}:443",fetch.url()),clock.deadline)?;
    let remaining=clock.remaining(host)?;
    tokio::time::timeout(remaining,http::fetch_metadata(remote,session,fetch,scope,
        &answers,selected,policy,stage,get,||clock.observe(host),cancel()))
        .await.map_err(|_|Error::Expired)?.map_err(Error::Http)?;
    clock.now(host)?;Ok(())
}
/// Discover metadata for an exact installed connector. Resource and issuer
/// each get stage, DNS and HTTPS approvals. A named issuer not advertised
/// by the live resource fails closed; no automatic registration, OIDC
/// fallback, browser launch or token exchange. The caller must keep the
/// authenticated host fence and supply the reviewed existing client ID.
/// This read-only discovery does not bypass a provider setup blocker.
pub async fn discover_oauth_metadata<H,C,F>(manager:&ConnectorManager,binding:&oauth::Binding,
    entry:&Entry,selection:DiscoverySelection<'_>,remote:&RemotePolicy,policy:&Policy,
    deadline:u64,host:&mut H,host_authorized:bool,mut cancel:F)->Result<oauth::Metadata>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    if !host_authorized{return Err(Error::Denied);}
    installed(manager,binding,entry)?;
    // A built-in ID must not impersonate a different endpoint/config.
    if super::marketplace_catalog::initial::profile(&entry.key.id).is_some(){
        super::marketplace_catalog::initial::matches(entry).map_err(|_|Error::Stale)?;
    }
    let now=clock(host,deadline)?;
    if deadline.checked_sub(now).is_none_or(|d|d==0||d>300_000){return Err(Error::Expired);}
    let mut time=DiscoveryClock{last:now,deadline,blocked:false};
    let scope=&binding.scope;
    let mut session=crate::oauth_discovery::Session::start(scope.clone(),entry,fresh()?,now,deadline,true)
        .map_err(Error::Discovery)?;
    discover_document(&mut session,scope,remote,policy,&mut time,host,&mut cancel).await?;
    let t=time.now(host)?;
    if !session.issuers(scope,t).map_err(Error::Discovery)?.iter().any(|i|i==selection.issuer){
        return Err(Error::Denied);
    }
    // Choice was explicitly supplied by the host; the next stage request
    // binds the resource document and issuer URL and requires separate Ask.
    session.choose(scope,selection.issuer,t,true).map_err(Error::Discovery)?;
    discover_document(&mut session,scope,remote,policy,&mut time,host,&mut cancel).await?;
    let t=time.now(host)?;
    installed(manager,binding,entry)?;
    session.finish(scope,entry,selection.client_id,selection.scopes,t,true).map_err(Error::Discovery)
}


/// Explicitly select a Streamable HTTP 2025 handshake. Never fall back
/// from the stateless profile or another version after a network failure.
/// The authenticated host must hold the account fence until completion.
/// The resulting session ID stays private to the protocol implementation.
pub async fn discover_legacy<H, C, F>(
    manager: &mut ConnectorManager,
    book: &mut Book,
    binding: &oauth::Binding,
    target: &mcp::Target,
    version: crate::mcp_legacy::Version,
    remote: &RemotePolicy,
    policy: &Policy,
    deadline: u64,
    host: &mut H,
    host_authorized: bool,
    mut cancel: F,
) -> Result<crate::mcp_legacy::Completed>
where
    H: Host,
    C: Future<Output = ()>,
    F: FnMut() -> C,
{
    if !host_authorized || !matches_target(binding, target) {
        return Err(Error::Denied);
    }
    let now = clock(host, deadline)?;
    let token = book
        .token(manager, binding, &target.endpoint, target.authorization, now)
        .map_err(Error::OAuth)?;
    let deadline = deadline.min(token.expires());
    let mut time = legacy_clock(now, deadline, 300_000)?;
    let mut session = crate::mcp_legacy::Session::start(
        manager, target.clone(), version, fresh()?, now, deadline, true,
    )
    .map_err(Error::Legacy)?;
    loop {
        let now = time.now(host)?;
        let page = session.next(target, now).map_err(Error::Legacy)?;
        let step = legacy_ask(
            host, policy, page.request(),
            &format!("Review MCP {:?} ({}) for {}", page.step(), version.as_str(), page.endpoint()),
            &mut time,
        )?;
        let now = time.now(host)?;
        let dns = http::legacy_dns(remote, &page, target, token, now).map_err(Error::Http)?;
        let description = format!("Resolve reviewed MCP endpoint {}", page.endpoint());
        let answers = legacy_resolve(host, policy, dns, &description, &mut time, &mut cancel).await?;
        let selected = answers.iter().find_map(|ip| match ip {
            IpAddr::V4(v) => Some(*v),
            _ => None,
        }).ok_or(Error::Denied)?;
        let now = time.now(host)?;
        let post = http::legacy_post(remote, &page, target, token, now, &answers, selected)
            .map_err(Error::Http)?;
        let approval = legacy_ask(
            host, policy, &post,
            &format!("POST reviewed MCP {:?} to {} via {selected}:443", page.step(), page.endpoint()),
            &mut time,
        )?;
        let remaining = time.remaining(host)?;
        let done = tokio::time::timeout(
            remaining,
            http::fetch_legacy(
                remote, &mut session, page, target, token, &answers, selected,
                policy, step, approval, || time.observe(host), cancel(),
            ),
        ).await.map_err(|_| Error::Expired)?.map_err(Error::Http)?;
        time.now(host)?;
        if done {
            return session.finish(target, time.now(host)?).map_err(Error::Legacy);
        }
    }
}

fn legacy_clock(now: u64, deadline: u64, maximum: u64) -> Result<DiscoveryClock> {
    if now == 0 || deadline.checked_sub(now).is_none_or(|d| d == 0 || d > maximum) {
        return Err(Error::Expired);
    }
    Ok(DiscoveryClock { last: now, deadline, blocked: false })
}

// Use the same monotonic clock for approval, DNS and transport. A host
// clock rollback during consent cannot become valid again later.
fn legacy_ask(
    host: &mut impl Host,
    policy: &Policy,
    request: &Request,
    description: &str,
    time: &mut DiscoveryClock,
) -> Result<Approval> {
    time.now(host)?;
    if policy.decide(request) != Decision::Ask {
        return Err(Error::Denied);
    }
    let approval = host.approve(request, description, time.deadline)?;
    time.now(host)?;
    Ok(approval)
}

async fn legacy_resolve<H, C, F>(
    host: &mut H,
    policy: &Policy,
    dns: http::Dns,
    description: &str,
    time: &mut DiscoveryClock,
    cancel: &mut F,
) -> Result<Vec<IpAddr>>
where
    H: Host,
    C: Future<Output = ()>,
    F: FnMut() -> C,
{
    time.now(host)?;
    let approval = legacy_ask(host, policy, dns.request(), description, time)?;
    let now = time.now(host)?;
    let authorized = policy.authorize(dns.request(), Some(approval), now)
        .map_err(|_| Error::Denied)?;
    let remaining = time.remaining(host)?;
    let answers = tokio::time::timeout(remaining, http::resolve(dns, authorized, now, cancel()))
        .await.map_err(|_| Error::Expired)?.map_err(Error::Http)?;
    time.now(host)?;
    Ok(answers)
}

/// Close a discovered stateful session exactly once after explicit review.
/// Consume the completed handle, so it cannot be reused after closure.
/// None means no session was allocated; Unknown never authorizes a retry.
/// Retires local authorization and exposure, not the provider token.
/// No remote OAuth revocation or tool invocation is implied.
pub async fn close_legacy<H, C, F>(
    manager: &mut ConnectorManager,
    book: &mut Book,
    binding: &oauth::Binding,
    target: &mcp::Target,
    completed: crate::mcp_legacy::Completed,
    remote: &RemotePolicy,
    policy: &Policy,
    deadline: u64,
    host: &mut H,
    host_authorized: bool,
    mut cancel: F,
) -> Result<Option<crate::mcp_legacy::close::Outcome>>
where
    H: Host,
    C: Future<Output = ()>,
    F: FnMut() -> C,
{
    use crate::mcp_legacy::close::Outcome;
    if !host_authorized || !matches_target(binding, target) {
        return Err(Error::Denied);
    }
    let now = clock(host, deadline)?;
    let token_expiry = book.token(manager, binding, &target.endpoint, target.authorization, now)
        .map_err(Error::OAuth)?.expires();
    let deadline = deadline.min(token_expiry).min(now.checked_add(60_000).ok_or(Error::Expired)?);
    let mut time = legacy_clock(now, deadline, 60_000)?;
    let Some(plan) = completed.prepare_close(target, now, true).map_err(Error::Legacy)? else {
        return Ok(None);
    };
    let approval = legacy_ask(
        host, policy, plan.request(),
        &format!("Close the exact reviewed MCP session and retire its local account authorization for {}", target.endpoint),
        &mut time,
    )?;
    let now = time.now(host)?;
    let attempt = plan.authorize(target, policy, approval, now).map_err(Error::Legacy)?;
    let id = attempt.id();
    // Withdraw ordinary credentials and tool exposure before the first
    // network effect. Only this exact Closing attempt can borrow the token.
    book.begin_session_close(manager, binding, &attempt, now, true).map_err(Error::OAuth)?;
    let result: Result<crate::mcp_legacy::close::Receipt> = async {
        let now = time.now(host)?;
        let token = book.closing_token(manager, binding, &attempt, now).map_err(Error::OAuth)?;
        let dns = http::session_close::plan_dns(remote, &attempt, binding, token, now)
            .map_err(Error::Http)?;
        let answers = legacy_resolve(
            host, policy, dns, &format!("Resolve reviewed close endpoint {}", target.endpoint),
            &mut time, &mut cancel,
        ).await?;
        let selected = answers.iter().find_map(|ip| match ip {
            IpAddr::V4(v) => Some(*v), _ => None,
        }).ok_or(Error::Denied)?;
        let now = time.now(host)?;
        let delete = http::session_close::plan_delete(remote, &attempt, binding, token, now, &answers, selected)
            .map_err(Error::Http)?;
        let approval = legacy_ask(
            host, policy, delete.request(),
            &format!("DELETE exact MCP session at {} via {selected}:443", target.endpoint),
            &mut time,
        )?;
        drop(delete);
        let remaining = time.remaining(host)?;
        let receipt = tokio::time::timeout(
            remaining,
            http::session_close::send(
                remote, attempt, binding, token, &answers, selected, policy, approval,
                |observed| if observed == id { time.observe(host) } else { None },
                cancel(),
            ),
        ).await.map_err(|_| Error::Expired)?;
        if receipt.id() != id {
            return Err(Error::Stale);
        }
        time.now(host)?;
        Ok(receipt)
    }.await;
    match result {
        Ok(receipt) => {
            let (outcome, _) = book.finish_session_close(binding, receipt, time.last, false, true)
                .map_err(Error::OAuth)?;
            Ok(Some(outcome))
        }
        Err(_) => {
            // No replay or restored token on any lost close fence.
            book.lose_session_close(binding, id, time.last, true).map_err(Error::OAuth)?;
            Ok(Some(Outcome::Unknown))
        }
    }
}

#[cfg(test)]
mod legacy_session_tests {
    use super::*;

    #[test]
    fn legacy_windows_are_bounded_and_nonempty() {
        assert!(legacy_clock(0, 100, 300_000).is_err());
        assert!(legacy_clock(100, 100, 300_000).is_err());
        assert!(legacy_clock(100, 99, 300_000).is_err());
        assert!(legacy_clock(100, 300_101, 300_000).is_err());
        assert!(legacy_clock(100, 300_100, 300_000).is_ok());
        assert!(legacy_clock(100, 60_101, 60_000).is_err());
        assert!(legacy_clock(100, 60_100, 60_000).is_ok());
    }
}


/// Execute an already prepared, one-shot read-only MCP call. The trusted
/// host must serialize this with revocation, journal ambiguous outcomes
/// where required, and present exact canonical arguments privately during
/// approval. No model-supplied approval, automatic retry or fallback.
pub async fn invoke_read<H,C,F>(
    manager:&mut ConnectorManager,book:&mut Book,binding:&oauth::Binding,
    target:&mcp::Target,plan:crate::mcp_call::Plan,remote:&RemotePolicy,
    policy:&Policy,host:&mut H,mut cancel:F,
)->Result<crate::mcp_call::Output>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    use crate::mcp_call::Error as CallError;
    if !matches_target(binding,target){return Err(Error::Denied);}
    let now=clock(host,plan.expires())?;
    plan.check(manager,target,now).map_err(Error::Call)?;
    let token=book.token(manager,binding,&target.endpoint,target.authorization,now).map_err(Error::OAuth)?;
    let deadline=plan.expires().min(token.expires());
    let mut time=legacy_clock(now,deadline,60_000)?;
    let body=std::str::from_utf8(plan.body()).map_err(|_|Error::Call(CallError::Invalid))?;
    let description=format!("Run reviewed read-only MCP tool {} at {} with exact request: {}",
        plan.name(),target.endpoint,body);
    let approval=legacy_ask(host,policy,plan.request(),&description,&mut time)?;
    let now=time.now(host)?;
    let dns=http::calls::plan_dns(remote,&plan,target,token,now).map_err(Error::Http)?;
    let answers=legacy_resolve(host,policy,dns,&format!("Resolve reviewed MCP endpoint {}",target.endpoint),
        &mut time,&mut cancel).await?;
    let selected=answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None})
        .ok_or(Error::Denied)?;
    let now=time.now(host)?;
    let post=http::calls::plan_post(remote,&plan,target,token,now,&answers,selected).map_err(Error::Http)?;
    let post_approval=legacy_ask(host,policy,post.request(),
        &format!("POST exact tools/call to {} via {}",post.endpoint(),post.peer()),&mut time)?;
    drop(post);
    let remaining=time.remaining(host)?;
    let outcome=tokio::time::timeout(remaining,http::calls::invoke(
        remote,manager,plan,target,token,&answers,selected,policy,approval,post_approval,
        ||time.observe(host),cancel(),
    )).await;
    match outcome{
        Ok(Ok(output)) if time.now(host).is_ok()=>Ok(output),
        Ok(Err(CallError::Remote)) if time.now(host).is_ok()=>Err(Error::Call(CallError::Remote)),
        Ok(Err(e))=>Err(Error::Call(e)),
        _=>Err(Error::Call(CallError::Unknown)),
    }
}
