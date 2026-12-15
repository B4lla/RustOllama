//! Trusted foreground OAuth lifecycle consumer. The authenticated host
//! owns durable account intent, current authority and browser handoff.
//! No IPC endpoint, client registration, secret export or implicit login.
use crate::operational_policy::Effective;
use ai_tool_broker::{
    Action, Approval, Decision, Request,
    connector_oauth::{self as oauth, Binding, custody::{Book, State, View}},
    connector_session::{self as session, Host},
    connectors::ConnectorManager,
    marketplace_catalog::{self as catalog, Entry},
    web_policy::RemotePolicy,
};
use std::future::Future;

#[derive(Debug)]
pub enum Error { Denied, Expired, Journal, Reconcile, Session(session::Error), OAuth(oauth::Error) }

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Operation { Connect, Refresh, LocalDisconnect, RemoteDisconnect }

/// Safe account status for a trusted application projection. No OAuth
/// authorization digest, token, browser URL or client credentials.
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct AccountStatus {
    pub state:State,
    pub account_epoch:u64,
    pub generation:Option<u32>,
    pub expires_ms:Option<u64>,
}
impl From<View> for AccountStatus {
    fn from(v:View)->Self{Self{state:v.state,account_epoch:v.account_epoch,
        generation:v.generation,expires_ms:v.expires_ms}}
}
#[derive(Debug)]
pub struct LogoutStatus{
    pub account:AccountStatus,
    pub remote_requested:bool,
    pub remote:Vec<oauth::revocation::Status>,
}

/// Opaque durable intent ID, never a permission. Implementations must
/// reject reused IDs, verify the authenticated binding and reserve the
/// exact account epoch in the existing authority journal. A pending
/// intent blocks all other consumers until settlement or reconciliation.
pub type Attempt=[u8;32];

pub trait Authority {
    fn current(&mut self,binding:&Binding,settings_revision:u64,attempt:Option<Attempt>)->Option<u64>;
    /// Must require explicit trusted-user confirmation for the operation,
    /// including local-only logout, before reserving the durable intent.
    fn begin(&mut self,binding:&Binding,settings_revision:u64,operation:Operation,
        entry:Option<&Entry>,now:u64,deadline:u64)->Result<Attempt,Error>;
    fn settle(&mut self,binding:&Binding,attempt:Attempt,status:Option<AccountStatus>,
        remote:&[oauth::revocation::Status],now:u64)->Result<(),Error>;
    fn approve(&mut self,binding:&Binding,attempt:Option<Attempt>,request:&Request,
        description:&str,deadline:u64)->Result<Approval,Error>;
    fn open_private_browser(&mut self,binding:&Binding,attempt:Attempt,url:&str)->Result<(),Error>;
    /// Explicit provider/client identity and resource policy review.
    /// Built-in setup hints cannot substitute for this authority.
    fn allows_client(&mut self,binding:&Binding,entry:&Entry,issuer:&str,client_id:&str,
        scopes:&[String])->bool;
    fn allows_rotation(&mut self,binding:&Binding,entry:&Entry,rotation:&oauth::Rotation)->bool;
}

struct FencedHost<'a,A>{
    binding:&'a Binding,
    effective:&'a Effective,
    authority:&'a mut A,
    attempt:Option<Attempt>,
    operation:Option<Operation>,
    last:u64,
    deadline:u64,
    blocked:bool,
}
impl<A:Authority> Host for FencedHost<'_,A>{
    fn current(&mut self)->Option<u64>{
        if self.blocked{return None;}
        let now=self.authority.current(self.binding,self.effective.revision,self.attempt)
            .filter(|t|*t>0&&*t>=self.last&&*t<self.deadline);
        match now{Some(t)=>{self.last=t;Some(t)},None=>{self.blocked=true;None}}
    }
    fn approve(&mut self,request:&Request,description:&str,deadline:u64)->Result<Approval,session::Error>{
        if request.scope!=self.binding.scope
            ||!matches!(request.action,Action::Credential|Action::Network)
            ||self.effective.policy.decide(request)!=Decision::Ask
            ||deadline>self.deadline||!self.current().is_some_and(|t|t<deadline){
            return Err(session::Error::Denied);
        }
        let approval=self.authority.approve(self.binding,self.attempt,request,description,deadline)
            .map_err(|_|session::Error::Denied)?;
        if !self.current().is_some_and(|t|t<deadline){return Err(session::Error::Expired);}
        Ok(approval)
    }
    fn open_authorization(&mut self,url:&str)->Result<(),session::Error>{
        if self.operation!=Some(Operation::Connect){return Err(session::Error::Denied);}
        let id=self.attempt.ok_or(session::Error::Denied)?;
        self.current().ok_or(session::Error::Expired)?;
        self.authority.open_private_browser(self.binding,id,url).map_err(|_|session::Error::Denied)?;
        self.current().ok_or(session::Error::Expired)?;
        Ok(())
    }
}

pub struct Context<'a,A>{
    remote:Option<RemotePolicy>,
    host:FencedHost<'a,A>,
}
impl<'a,A:Authority> Context<'a,A>{
    pub fn new(manager:&ConnectorManager,binding:&'a Binding,effective:&'a Effective,
        remote:Option<RemotePolicy>,authority:&'a mut A,deadline:u64)->Result<Self,Error>{
        if manager.scope()!=&binding.scope||binding.scope.conversation.is_none()
            ||!effective.restrictions.credential_operations{return Err(Error::Denied);}
        let remote=match remote{
            Some(mut r)=>{
                if !effective.restrictions.remote_network||effective.browser_ceiling.is_none(){
                    return Err(Error::Denied);
                }
                effective.restrict_browser(&mut r,&binding.scope,true).map_err(|_|Error::Denied)?;
                let (enabled,_,_)=r.settings(&binding.scope,true).map_err(|_|Error::Denied)?;
                if !enabled{return Err(Error::Denied);}
                Some(r)
            },
            None=>None,
        };
        let mut host=FencedHost{binding,effective,authority,attempt:None,operation:None,
            last:0,deadline,blocked:false};
        let now=host.current().ok_or(Error::Expired)?;
        if deadline.checked_sub(now).is_none_or(|d|d==0||d>300_000){return Err(Error::Expired);}
        Ok(Self{remote,host})
    }
    fn start(&mut self,operation:Operation,entry:Option<&Entry>)->Result<(),Error>{
        if self.host.attempt.is_some()||self.host.operation.is_some(){return Err(Error::Denied);}
        let now=self.host.current().ok_or(Error::Expired)?;
        let attempt=self.host.authority.begin(self.host.binding,self.host.effective.revision,
            operation,entry,now,self.host.deadline)?;
        if attempt==[0;32]{return Err(Error::Journal);}
        self.host.attempt=Some(attempt);
        self.host.operation=Some(operation);
        self.host.current().ok_or(Error::Expired)?;
        Ok(())
    }
    fn complete(&mut self,manager:&mut ConnectorManager,book:&mut Book,
        status:Option<AccountStatus>,remote:&[oauth::revocation::Status])->Result<(),Error>{
        let id=self.host.attempt.ok_or(Error::Journal)?;
        let now=self.host.current();
        let status=if now.is_some(){status}else{None};
        let at=now.unwrap_or(self.host.last);
        // A missing status is an uncertain outcome, never an acknowledgement.
        let receipt=self.host.authority.settle(self.host.binding,id,status,remote,at);
        if receipt.is_err()||status.is_none(){
            book.quarantine_account(manager,self.host.binding,at,true).map_err(Error::OAuth)?;
            return Err(Error::Reconcile);
        }
        // The attempt is consumed; require a fresh authoritative account
        // check outside the operation before returning a live status.
        self.host.attempt=None;
        if self.host.current().is_none(){
            book.quarantine_account(manager,self.host.binding,at,true).map_err(Error::OAuth)?;
            return Err(Error::Reconcile);
        }
        Ok(())
    }

    /// OAuth metadata discovery alone performs no authorization or login.
    /// The chosen issuer, pre-registered client and scopes are reviewed by
    /// the authenticated host; profiles with setup blockers stay blocked.
    pub async fn discover_metadata<C,F>(&mut self,manager:&ConnectorManager,entry:&Entry,
        selection:session::DiscoverySelection<'_>,cancel:F)->Result<oauth::Metadata,Error>
    where C:Future<Output=()>,F:FnMut()->C{
        if self.host.operation.is_some()||entry.key.id!=self.host.binding.connector
            ||entry.manifest_sha256!=self.host.binding.manifest{return Err(Error::Denied);}
        if catalog::initial::profile(&entry.key.id).is_some_and(|p|p.native_setup_blocker.is_some()){
            return Err(Error::Denied);
        }
        if !self.host.authority.allows_client(self.host.binding,entry,selection.issuer,
            selection.client_id,&selection.scopes){return Err(Error::Denied);}
        self.host.current().ok_or(Error::Expired)?;
        let remote=self.remote.as_ref().ok_or(Error::Denied)?;
        session::discover_oauth_metadata(manager,self.host.binding,entry,selection,remote,
            &self.host.effective.policy,self.host.deadline,&mut self.host,true,cancel)
            .await.map_err(Error::Session)
    }

    /// Consume explicit reviewed metadata and reserve an account intent
    /// before the browser opens. Existing profile blockers are not bypassed.
    pub async fn connect<C,F>(mut self,manager:&mut ConnectorManager,book:&mut Book,entry:&Entry,
        selection:session::DiscoverySelection<'_>,rotation:Option<oauth::Rotation>,mut cancel:F)
        ->Result<AccountStatus,Error>
    where C:Future<Output=()>,F:FnMut()->C{
        let metadata=self.discover_metadata(manager,entry,selection,&mut cancel).await?;
        if rotation.as_ref().is_some_and(|r|!self.host.authority.allows_rotation(self.host.binding,entry,r)){
            return Err(Error::Denied);
        }
        let now=self.host.current().ok_or(Error::Expired)?;
        book.preflight_login(manager,self.host.binding,now,true).map_err(Error::OAuth)?;
        self.start(Operation::Connect,Some(entry))?;
        let remote=self.remote.as_ref().ok_or(Error::Denied)?;
        let remaining=self.host.deadline-self.host.last;
        let result=tokio::time::timeout(std::time::Duration::from_millis(remaining),
            session::connect_with_rotation(manager,book,entry,self.host.binding,metadata,rotation,
                remote,&self.host.effective.policy,self.host.deadline,&mut self.host,true,cancel)).await;
        let status=match result{
            Ok(Ok(view)) if view.state==State::Connected=>Some(view.into()),
            _=>None,
        };
        self.complete(manager,book,status,&[])?;
        status.ok_or(Error::Reconcile)
    }

    pub async fn refresh<C,F>(mut self,manager:&mut ConnectorManager,book:&mut Book,cancel:F)
        ->Result<AccountStatus,Error>
    where C:Future<Output=()>,F:FnMut()->C{
        if self.remote.is_none(){return Err(Error::Denied);}
        let now=self.host.current().ok_or(Error::Expired)?;
        let previous=book.view(self.host.binding,now).map_err(Error::OAuth)?;
        if !matches!(previous.state,State::Connected|State::Expired){return Err(Error::Denied);}
        self.start(Operation::Refresh,None)?;
        let remote=self.remote.as_ref().ok_or(Error::Denied)?;
        let remaining=self.host.deadline-self.host.last;
        let result=tokio::time::timeout(std::time::Duration::from_millis(remaining),
            session::refresh(manager,book,self.host.binding,remote,&self.host.effective.policy,
                self.host.deadline,&mut self.host,true,cancel)).await;
        let status=match result{
            Ok(Ok(view)) if view.state==State::Connected=>Some(view.into()),
            _=>None,
        };
        self.complete(manager,book,status,&[])?;
        status.ok_or(Error::Reconcile)
    }

    /// Local retirement is possible with network disabled. Remote
    /// revocation needs a separate reviewed network route and reports
    /// each issuer acknowledgement without inferring global logout.
    pub async fn disconnect<C,F>(mut self,manager:&mut ConnectorManager,book:&mut Book,
        remote_requested:bool,cancel:F)->Result<LogoutStatus,Error>
    where C:Future<Output=()>,F:FnMut()->C{
        if remote_requested&&self.remote.is_none(){return Err(Error::Denied);}
        let now=self.host.current().ok_or(Error::Expired)?;
        let previous=book.view(self.host.binding,now).map_err(Error::OAuth)?;
        if !matches!(previous.state,State::Connected|State::Expired){return Err(Error::Denied);}
        self.start(if remote_requested{Operation::RemoteDisconnect}else{Operation::LocalDisconnect},None)?;
        let result=if remote_requested{
            let remote=self.remote.as_ref().ok_or(Error::Denied)?;
            let remaining=self.host.deadline-self.host.last;
            match tokio::time::timeout(std::time::Duration::from_millis(remaining),
                session::disconnect(manager,book,self.host.binding,remote,&self.host.effective.policy,
                    self.host.deadline,&mut self.host,true,true,cancel)).await{
                Ok(Ok(v))=>Some(v.statuses),_=>None,
            }
        }else{
            book.disconnect(manager,self.host.binding,self.host.last,true,false).ok().map(|_|Vec::new())
        };
        let status=if result.is_some(){
            self.host.current().and_then(|now|book.view(self.host.binding,now).ok()).map(AccountStatus::from)
                .filter(|s|s.state==State::Disconnected)
        }else{None};
        let remote=result.unwrap_or_default();
        self.complete(manager,book,status,&remote)?;
        Ok(LogoutStatus{account:status.ok_or(Error::Reconcile)?,remote_requested,remote})
    }
}


#[cfg(test)]
mod tests{
    #![allow(clippy::unwrap_used)]
    use super::*;
    use ai_tool_broker::{Scope,Policy};
    use crate::operational_policy::Settings;

    struct TestAuthority { now:Option<u64>, opened:usize }
    impl Authority for TestAuthority{
        fn current(&mut self,_:&Binding,_:u64,_:Option<Attempt>)->Option<u64>{self.now}
        fn begin(&mut self,_:&Binding,_:u64,_:Operation,_:Option<&Entry>,_:u64,_:u64)->Result<Attempt,Error>{Err(Error::Denied)}
        fn settle(&mut self,_:&Binding,_:Attempt,_:Option<AccountStatus>,_:&[oauth::revocation::Status],_:u64)->Result<(),Error>{Err(Error::Denied)}
        fn approve(&mut self,_:&Binding,_:Option<Attempt>,_:&Request,_:&str,_:u64)->Result<Approval,Error>{Err(Error::Denied)}
        fn open_private_browser(&mut self,_:&Binding,_:Attempt,_:&str)->Result<(),Error>{self.opened+=1;Ok(())}
        fn allows_client(&mut self,_:&Binding,_:&Entry,_:&str,_:&str,_:&[String])->bool{false}
        fn allows_rotation(&mut self,_:&Binding,_:&Entry,_:&oauth::Rotation)->bool{false}
    }
    #[test]
    fn no_browser_without_active_connect_intent_and_clock(){
        let binding=Binding{scope:Scope::parse_operator_scope("owner","workspace",None,"chat").unwrap(),
            connector:"example".into(),account:"account".into(),manifest:[1;32],account_epoch:1,policy_revision:1};
        let effective=Effective{revision:1,policy:Policy::new(vec![]),restrictions:Settings::RESTRICTIVE,
            terminal_ceiling:None,browser_ceiling:None};
        let mut authority=TestAuthority{now:Some(100),opened:0};
        let mut host=FencedHost{binding:&binding,effective:&effective,authority:&mut authority,
            attempt:None,operation:None,last:0,deadline:200,blocked:false};
        assert!(host.open_authorization("https://example.com").is_err());
        host.operation=Some(Operation::Refresh);host.attempt=Some([2;32]);
        assert!(host.open_authorization("https://example.com").is_err());
        host.operation=Some(Operation::Connect);
        assert_eq!(host.current(),Some(100));
        host.authority.now=Some(99);
        assert!(host.open_authorization("https://example.com").is_err());
        host.authority.now=Some(101);
        assert!(host.open_authorization("https://example.com").is_err());
        assert_eq!(host.authority.opened,0);
    }
    #[test]
    fn status_projection_has_no_authorization_digest(){
        let v=View{state:State::Connected,account_epoch:7,generation:Some(2),expires_ms:Some(1000),authorization:Some([9;32])};
        let s=AccountStatus::from(v);
        assert_eq!(s,AccountStatus{state:State::Connected,account_epoch:7,generation:Some(2),expires_ms:Some(1000)});
    }
}
