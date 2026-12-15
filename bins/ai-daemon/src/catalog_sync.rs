//! Foreground metadata queries for the authenticated host. The host must
//! retain its authority fence and check live policy/settings revisions.
//! No automatic network access, new grants, downloads, or installation.
use crate::operational_policy::Effective;
use ai_model_store::{upstream::{self,Plan,Query,Snapshot},upstream_http};
use ai_tool_broker::{Scope,Request,Decision,Approval,Authorized,
    registry_sync::{self as registry,Session,Versions},registry_http,web_policy::RemotePolicy};
use ai_persistence::LocalMarketplaceCache;
use std::{future::Future,net::{IpAddr,Ipv4Addr},time::Duration};

type Hash=[u8;32];
#[derive(Debug)]
pub enum Error{
    Denied,Clock,Model(upstream::Error),ModelHttp(upstream_http::Error),
    Registry(registry::Error),
}
type Result<T>=std::result::Result<T,Error>;

/// Only implemented by the authenticated host, not by an IPC caller.
/// Return None if the exact scope or authority fence is no longer live.
/// Approval must represent explicit consent to this exact request.
#[allow(async_fn_in_trait)]
pub trait Host{
    fn current(&mut self,scope:&Scope,settings_revision:u64)->Option<u64>;
    async fn approve(&mut self,request:&Request,description:&str,deadline:u64)->Result<Approval>;
}
struct Clock{last:u64,deadline:u64,blocked:bool}
impl Clock{
    fn start(now:u64,deadline:u64)->Result<Self>{
        if now==0||deadline.checked_sub(now).is_none_or(|d|d==0||d>300_000){
            return Err(Error::Clock);
        }
        Ok(Self{last:now,deadline,blocked:false})
    }
    fn observe(&mut self,now:Option<u64>)->Option<u64>{
        if self.blocked{return None;}
        let Some(now)=now.filter(|n|*n>=self.last&&*n<self.deadline)else{self.blocked=true;return None;};
        self.last=now;Some(now)
    }
}
/// Restrict the already-authorized network policy before any DNS effect.
/// Never construct an enabled policy from settings or caller inputs alone.
pub struct QueryContext<'a>{
    scope:&'a Scope,
    owner:Hash,
    effective:&'a Effective,
    remote:RemotePolicy,
    clock:Clock,
}
impl<'a> QueryContext<'a>{
    pub fn new(cache:&LocalMarketplaceCache<'_>,scope:&'a Scope,effective:&'a Effective,
        mut remote:RemotePolicy,deadline:u64,host:&mut impl Host)->Result<Self>{
        if scope.conversation.is_none()||!cache.matches_owner(scope.owner.as_str())
            ||!effective.restrictions.remote_network||effective.browser_ceiling.is_none(){
            return Err(Error::Denied);
        }
        effective.restrict_browser(&mut remote,scope,true).map_err(|_|Error::Denied)?;
        let(enabled,_,_)=remote.settings(scope,true).map_err(|_|Error::Denied)?;
        if !enabled{return Err(Error::Denied);}
        let now=host.current(scope,effective.revision).ok_or(Error::Clock)?;
        Ok(Self{scope,owner:cache.owner(),effective,remote,clock:Clock::start(now,deadline)?})
    }
    fn observe(&mut self,host:&mut impl Host)->Option<u64>{
        self.clock.observe(host.current(self.scope,self.effective.revision))
    }
    fn now(&mut self,host:&mut impl Host)->Result<u64>{self.observe(host).ok_or(Error::Clock)}
    async fn ask(&mut self,host:&mut impl Host,req:&Request,description:&str)->Result<(Approval,u64)>{
        self.now(host)?;
        if &req.scope!=self.scope||self.effective.policy.decide(req)!=Decision::Ask{
            return Err(Error::Denied);
        }
        let a=host.approve(req,description,self.clock.deadline).await?;
        let t=self.now(host)?;
        Ok((a,t))
    }
    async fn authorize(&mut self,host:&mut impl Host,req:&Request,description:&str)->Result<(Authorized,u64,u64)>{
        let(a,t)=self.ask(host,req,description).await?;
        let expires=a.expires_ms().min(self.clock.deadline);
        if t>=expires{return Err(Error::Clock);}
        Ok((self.effective.policy.authorize(req,Some(a),t).map_err(|_|Error::Denied)?,t,expires))
    }
    fn approval_remaining(&mut self,host:&mut impl Host,expires:u64)->Result<Duration>{
        let t=self.now(host)?;
        let remaining=expires.min(self.clock.deadline).checked_sub(t).filter(|n|*n>0).ok_or(Error::Clock)?;
        Ok(Duration::from_millis(remaining))
    }
}
fn peer(answers:&[IpAddr])->Result<Ipv4Addr>{
    answers.iter().find_map(|ip|match ip{IpAddr::V4(v)=>Some(*v),_=>None}).ok_or(Error::Denied)
}
/// Query a public provider. A restored exact prior may be conditionally
/// revalidated; it is not itself a live candidate. The context is consumed
/// so a separate query needs a fresh host fence and deadline.
pub async fn model_query<H,C,F>(mut ctx:QueryContext<'_>,query:Query,
    prior:Option<&Snapshot>,host:&mut H,mut cancel:F)->Result<Snapshot>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    let t=ctx.now(host)?;
    let owner=ctx.owner;
    let plan=Plan::new(owner,query,t,ctx.clock.deadline,prior,true).map_err(Error::Model)?;
    let dns=upstream_http::dns(&ctx.remote,ctx.scope,&plan,owner,t).map_err(Error::ModelHttp)?;
    let(a,t,expires)=ctx.authorize(host,dns.request(),&format!("Resolve public metadata for {}",plan.url())).await?;
    let remaining=ctx.approval_remaining(host,expires)?;
    let answers=tokio::time::timeout(remaining,upstream_http::resolve(dns,a,t,cancel()))
        .await.map_err(|_|Error::Clock)?.map_err(Error::ModelHttp)?;
    let selected=peer(&answers)?;
    let t=ctx.now(host)?;
    let req=upstream_http::request(&ctx.remote,ctx.scope,&plan,owner,t,&answers,selected).map_err(Error::ModelHttp)?;
    let(a,_)=ctx.ask(host,&req,&format!("GET {} via {selected}:443",plan.url())).await?;
    let approval_end=a.expires_ms().min(ctx.clock.deadline);
    let remaining=ctx.approval_remaining(host,approval_end)?;
    let scope=ctx.scope;
    let revision=ctx.effective.revision;
    let snapshot=tokio::time::timeout(remaining,upstream_http::fetch(&ctx.remote,scope,plan,prior,owner,
        &answers,selected,&ctx.effective.policy,a,
        ||ctx.clock.observe(host.current(scope,revision)).filter(|n|*n<approval_end),cancel()))
        .await.map_err(|_|Error::Clock)?.map_err(Error::ModelHttp)?;
    ctx.now(host)?;
    Ok(snapshot)
}
/// Complete bounded search. Each page requires separate approvals;
/// no partial result is returned on a failed page. A unique epoch comes
/// from the trusted host. Search absence never implies global withdrawal.
pub async fn registry_query<H,C,F>(mut ctx:QueryContext<'_>,epoch:Hash,search:&str,
    versions:Versions,host:&mut H,mut cancel:F)->Result<registry::Snapshot>
where H:Host,C:Future<Output=()>,F:FnMut()->C{
    let t=ctx.now(host)?;
    let mut session=Session::start(ctx.scope.clone(),epoch,search,versions,25,t,ctx.clock.deadline)
        .map_err(Error::Registry)?;
    loop{
        let t=ctx.now(host)?;
        let page=session.next_request(ctx.scope,t).map_err(Error::Registry)?;
        let req=registry_http::dns_request(&ctx.remote,&page).map_err(Error::Registry)?;
        let(a,t,expires)=ctx.authorize(host,&req,"Resolve official public MCP Registry").await?;
        let remaining=ctx.approval_remaining(host,expires)?;
        let answers=tokio::time::timeout(remaining,registry_http::resolve(&ctx.remote,&page,a,t,cancel()))
            .await.map_err(|_|Error::Clock)?.map_err(Error::Registry)?;
        let selected=peer(&answers)?;
        let req=registry_http::plan(&ctx.remote,&page,&answers,selected).map_err(Error::Registry)?
            .request().clone();
        let(a,t,expires)=ctx.authorize(host,&req,&format!("GET reviewed Registry page via {selected}:443")).await?;
        let remaining=ctx.approval_remaining(host,expires)?;
        let response=tokio::time::timeout(remaining,registry_http::fetch(&ctx.remote,page,&answers,selected,a,t,cancel()))
            .await.map_err(|_|Error::Clock)?.map_err(Error::Registry)?;
        let now=ctx.now(host)?;
        if now>=expires{return Err(Error::Clock);}
        if response.accept(&mut session,now).map_err(Error::Registry)?{break;}
    }
    let now=ctx.now(host)?;
    let expires=now.checked_add(300_000).ok_or(Error::Clock)?;
    session.finish(ctx.scope,now,expires).map_err(Error::Registry)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn clock_rejects_rollback_revocation_and_expiry(){
        let mut c=Clock{last:10,deadline:100,blocked:false};
        assert_eq!(c.observe(Some(20)),Some(20));
        assert_eq!(c.observe(Some(19)),None);
        assert_eq!(c.observe(Some(21)),None);
        assert_eq!(c.observe(None),None);
        assert_eq!(c.observe(Some(100)),None);
        assert!(Clock::start(0,100).is_err());
        assert!(Clock::start(10,300_011).is_err());
    }
}
