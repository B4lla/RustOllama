//! F01's existing running agent attempt is an additional execution fence.
//! F16 model-only scheduler permissions are intentionally not widened.
//! Physical observations, peer authentication, cost and redaction remain
//! the responsibility of the actual execution source, never this projection.
use super::{ExecutionSource,ConsentedHost,Result};
use crate::product_credentials::{ProductCredentials,connector_consent::ScopedConsent};
use crate::connector_dispatch_backend::resident::oauth_authority::{LocalService,RemoteAccount};
use ai_persistence::{Instance,DelegationAttemptKey,DelegationFence};
use ai_domain::{SessionId,RunId};
use ai_provider_gateway::credential_broker::{Access,Live,Node,Job,Limits,Grant,
    host::{Clock,Error as HostError,SystemClock},
    mcp_adapter::{McpOperation,TerminalEvidence,oauth::Observations}};
use ai_tool_broker::{Policy,Scope,connectors::invocation::{Output,dispatcher::{
    JournalError,f01::Reservation,mcp::remote::Authority}}};
use std::sync::Arc;
use tokio::runtime::{Handle,Runtime};

pub struct DelegatedExecutionSource<S>{
    source:S,instance:Arc<Instance>,uid:u32,scope:Scope,session:SessionId,run:RunId,
    attempt:DelegationAttemptKey,fence:DelegationFence,runtime:Runtime,
    active:Option<(McpOperation,Access)>,
}
impl<S:ExecutionSource> DelegatedExecutionSource<S>{
    fn wait<T:Send,E:Send>(&self,f:impl std::future::Future<Output=std::result::Result<T,E>>+Send)->Result<T>{
        if Handle::try_current().is_ok(){
            let rt=&self.runtime;
            std::thread::scope(|s|{
                std::thread::Builder::new().name("mcp-agent-lease-check".into())
                    .spawn_scoped(s,move||rt.block_on(f)).map_err(|_|JournalError)?
                    .join().map_err(|_|JournalError)?.map_err(|_|JournalError)
            })
        }else{self.runtime.block_on(f).map_err(|_|JournalError)}
    }
    fn check(&self,op:&McpOperation,access:&Access,now:u64)->Result<()>{
        let r=op.reservation();
        if r.intent.scope!=self.scope||r.intent.run!=self.run||r.live.session!=self.session
            ||self.attempt.placement.remote||access.job.id.as_str()!=self.attempt.attempt
            ||access.job.run!=self.run||access.node.epoch!=self.attempt.lease.node.epoch
            ||access.job.revision!=self.fence.workspace.manifest_hash
            ||r.live.workspace_revision!=Some(self.fence.workspace.manifest_hash)
            ||op.deadline_ms()>access.job.deadline_ms{return Err(JournalError);}
        self.wait(self.instance.verify_live_tool_scope(self.uid,&self.scope))?;
        let (seq,until)=self.wait(self.instance.running_agent_lease(self.uid,&self.session,&self.run,
            &self.attempt,&self.fence,access.node.certificate_spki,now))?;
        if seq!=access.job.fence||access.job.deadline_ms>until{return Err(JournalError);}
        let at=SystemClock.now_ms().map_err(|_|JournalError)?;
        if at<now||at>=op.deadline_ms()||at>=until{return Err(JournalError);}
        Ok(())
    }
}
impl<S:ExecutionSource> Clock for DelegatedExecutionSource<S>{
    fn now_ms(&self)->std::result::Result<u64,HostError>{self.source.now_ms()}
}
impl<S:ExecutionSource> Observations for DelegatedExecutionSource<S>{
    fn live(&mut self,access:&Access,now:u64)->std::result::Result<Live,HostError>{
        let (op,expected)=self.active.as_ref().ok_or(HostError::Recovery)?;
        if expected!=access{return Err(HostError::Recovery);}
        self.check(op,access,now).map_err(|_|HostError::Recovery)?;
        let observed=self.source.live(access,now)?;
        let at=SystemClock.now_ms()?;
        if observed.access!=*access||at<now||at>=observed.valid_until_ms{
            return Err(HostError::Recovery);
        }
        self.check(op,access,at).map_err(|_|HostError::Recovery)?;
        Ok(observed)
    }
}
impl<S:ExecutionSource> ExecutionSource for DelegatedExecutionSource<S>{
    fn actor(&self,scope:&Scope,run:&RunId,now:u64)->Result<String>{
        if scope!=&self.scope||run!=&self.run{return Err(JournalError);}
        self.wait(self.instance.verify_live_tool_scope(self.uid,scope))?;
        self.source.actor(scope,run,now)
    }
    fn execution(&mut self,op:&McpOperation,now:u64)->Result<(Node,Job,Limits)>{
        let (node,job,limits)=self.source.execution(op,now)?;
        let at=SystemClock.now_ms().map_err(|_|JournalError)?;
        if at<now{return Err(JournalError);}
        let access=op.access(node,job.clone(),limits,at).map_err(|_|JournalError)?;
        self.check(op,&access,at)?;
        self.active=Some((op.clone(),access));
        Ok((node,job,limits))
    }
    fn physical_terminal(&mut self,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<TerminalEvidence>{
        let (original,access)=self.active.as_ref().ok_or(JournalError)?;
        if original!=op||g.audience!=access.node{return Err(JournalError);}
        self.check(op,access,now)?;
        let terminal=self.source.physical_terminal(op,g,o,now)?;
        let at=SystemClock.now_ms().map_err(|_|JournalError)?;
        if at<now{return Err(JournalError);}
        self.check(op,access,at)?;Ok(terminal)
    }
    fn delivery(&self,r:&Reservation,op:&McpOperation,g:&Grant,o:&Output,now:u64)->Result<()>{
        let (original,access)=self.active.as_ref().ok_or(JournalError)?;
        if original!=op||!op.matches_reservation(r)||g.audience!=access.node{return Err(JournalError);}
        self.check(op,access,now)?;
        self.source.delivery(r,op,g,o,now)?;
        let at=SystemClock.now_ms().map_err(|_|JournalError)?;
        if at<now{return Err(JournalError);}
        self.check(op,access,at)
    }
}
impl ProductCredentials{
    /// Mount for an existing local delegated agent, using the exact same
    /// F01 lease, F18 broker and consent channel. No auto-start or fake
    /// scheduled job. The source must already use the attempt ID as job ID
    /// and the durable running event sequence as its fence.
    pub fn with_delegated_connector_service<S,A,T>(&mut self,scope:Scope,session:SessionId,run:RunId,
        epoch:[u8;32],attempt:DelegationAttemptKey,fence:DelegationFence,consent:ScopedConsent,
        policy:Policy,source:S,accounts:Vec<RemoteAccount<A>>,
        consume:impl for<'a> FnOnce(&mut LocalService<'a,
            ai_provider_gateway::credential_broker::startup::LeasedStore<
                ai_provider_gateway::credential_vault::linux_store::LinuxStore>,
            ConsentedHost<DelegatedExecutionSource<S>>>)->Result<T>)->Result<T>
    where S:ExecutionSource,A:Authority+'static{
        if Handle::try_current().is_ok()||attempt.placement.remote
            ||fence.workspace.workspace_id!=scope.workspace.as_str(){return Err(JournalError);}
        let uid=ai_ipc::linux::local_uid().map_err(|_|JournalError)?;
        let runtime=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|JournalError)?;
        let source=DelegatedExecutionSource{source,instance:Arc::clone(&self.instance),uid,scope:scope.clone(),
            session,run:run.clone(),attempt,fence,runtime,active:None};
        let run_ref=source.wait(source.instance.run_session(uid,&run))?.ok_or(JournalError)?;
        let project=run_ref.project.ok_or(JournalError)?;
        if run_ref.session!=source.session||Some(&run_ref.conversation)!=scope.conversation.as_ref()
            ||project.workspace!=scope.workspace||Some(&project.project)!=scope.project.as_ref(){return Err(JournalError);}
        self.with_consented_connector_service(scope,run,epoch,consent,policy,source,accounts,consume)
    }
}
