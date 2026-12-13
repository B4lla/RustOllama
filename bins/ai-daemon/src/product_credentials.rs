//! Concrete Linux credential startup for the product provider hosts.
//! Uses the existing F01 exclusive lease, authenticated local session bus,
//! independent application-backup witness and native Secret Service store.
//! Trusted local composition only; never expose parameters as IPC authority.
use std::{path::Path,sync::Arc};
use ai_persistence::{Instance,StoreError,ProviderAccountKey,ProviderAccountPage};
use ai_provider_gateway::credential_broker::{
    Hash,host::{self,Clock,SystemClock},recovery,startup::{self,LeasedStore,Started},
};
use ai_provider_gateway::credential_vault::linux_store::LinuxStore;

pub type Broker=host::Service<LeasedStore<LinuxStore>>;

#[derive(Debug)]
pub enum Error{
    Store(StoreError),Startup(startup::Error),Recovery(recovery::Error),
    Host(host::Error),Directory,Denied,
}
/// Keep the exact originating instance and broker together across startup
/// and recovery. No second database open or synthetic credential backend.
pub struct ProductCredentials{
    state:Started<LinuxStore>,
    instance:Arc<Instance>,
}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct Summary{
    pub recovery_required:bool,pub available:bool,pub dispatch_held:Option<bool>,
}
impl ProductCredentials{
    /// Reopen existing authority only. Neither a missing witness nor a
    /// missing OS vault is permission to provision a new authority.
    /// The caller independently authenticates the persistent, non-synced
    /// collection boundary and stable installation ID outside app backups.
    pub async fn reopen(dir:&Path,installation:Hash,witness_collection:&str,
        vault_collection:&str,boundary_confirmed:bool)->Result<Self,Error>{
        Self::start(dir,installation,witness_collection,vault_collection,boundary_confirmed,false).await
    }
    /// Explicit first provisioning only. The existing startup authority
    /// rejects nonempty journals or preexisting witness stamps.
    pub async fn provision(dir:&Path,installation:Hash,witness_collection:&str,
        vault_collection:&str,boundary_confirmed:bool,provision_confirmed:bool)->Result<Self,Error>{
        if !provision_confirmed{return Err(Error::Denied);}
        Self::start(dir,installation,witness_collection,vault_collection,boundary_confirmed,true).await
    }
    async fn start(dir:&Path,installation:Hash,witness_collection:&str,
        vault_collection:&str,boundary_confirmed:bool,provision:bool)->Result<Self,Error>{
        if !configuration_valid(installation,witness_collection,vault_collection,boundary_confirmed){
            return Err(Error::Denied);
        }
        let dir=ai_ipc::linux::checked_directory(dir).map_err(|_|Error::Directory)?;
        let db=Instance::open(&dir).await.map_err(Error::Store)?;
        let (instance,configuration)=db.attach_linux_credential_host(
            installation,witness_collection,vault_collection,boundary_confirmed)
            .await.map_err(Error::Store)?;
        let state=if provision{
            configuration.provision_linux(&SystemClock,true,vault_collection,true).await
        }else{
            configuration.reopen_linux(&SystemClock,vault_collection,true).await
        }.map_err(Error::Startup)?;
        Ok(Self{state,instance})
    }
    pub fn recovery_required(&self)->bool{matches!(&self.state,Started::Recovery(_))}
    /// Bounded historical account metadata, never a native login claim.
    /// The caller can inspect the catalog even during startup recovery.
    pub async fn accounts(&self,after:Option<&ProviderAccountKey>,limit:u32)->Result<ProviderAccountPage,Error>{
        let uid=ai_ipc::linux::local_uid().map_err(|_|Error::Denied)?;
        self.instance.list_provider_accounts(uid,after,limit).await.map_err(Error::Store)
    }
    pub fn summary(&self)->Summary{
        match &self.state{
            Started::Recovery(_)=>Summary{recovery_required:true,available:false,dispatch_held:None},
            Started::Suspended(broker)=>Summary{recovery_required:false,available:broker.available(),dispatch_held:Some(broker.dispatch_held())},
        }
    }
    pub async fn recovery_plan(&self)->Result<recovery::Plan,Error>{
        match &self.state{
            Started::Recovery(session)=>session.plan().await.map_err(Error::Recovery),
            _=>Err(Error::Denied),
        }
    }
    /// Consumes the owner on reconciliation failure, as required by the
    /// durable recovery protocol. A successful result remains suspended.
    /// Approval must come from independent physical recovery review.
    pub async fn reconcile(self,approval:recovery::Approval)->Result<Self,Error>{
        let Self{state,instance}=self;
        let Started::Recovery(session)=state else{return Err(Error::Denied);};
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        let broker=session.reconcile(now,approval).await.map_err(Error::Recovery)?;
        Ok(Self{state:Started::Suspended(broker),instance})
    }
    /// Trusted operator action only, after independently verifying product
    /// supervisors and cleanup. Recovery cannot be bypassed by enabling.
    pub async fn enable(&mut self,confirmed:bool)->Result<(),Error>{
        if !confirmed{return Err(Error::Denied);}
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        if broker.dispatch_held(){return Err(Error::Denied);}
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        broker.set_available(now,true,true).await.map_err(Error::Host)?;
        Ok(())
    }
    /// Explicit shutdown fence. Even an anchor failure may queue emergency
    /// stops, so attempt registered delivery before reporting the error.
    /// Delivery is not terminal evidence; the owner remains available for
    /// independent reconciliation.
    pub async fn suspend(&mut self)->Result<(),Error>{
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        let fenced=broker.set_available(now,false,false).await;
        let delivered=broker.deliver_registered_stops();
        match (fenced,delivered){
            (Ok(_),Ok(()))=>Ok(()),
            (Err(e),_)|(_,Err(e))=>Err(Error::Host(e)),
        }
    }
    /// Privileged cleanup/recovery access for a retained service even when
    /// suspended or holding a dispatch. This is not a launch authorization.
    /// The native launchers still enforce their own anchored live gates.
    pub fn management_parts(&mut self)->Result<(&Arc<Instance>,&mut Broker),Error>{
        match &mut self.state{
            Started::Suspended(broker)=>Ok((&self.instance,broker)),
            _=>Err(Error::Denied),
        }
    }
    /// Exact pair for the Codex/Claude product library launchers. Retain
    /// this owner throughout all native work and do not substitute a broker.
    /// A clone of the Arc does not authorize dispatch by itself.
    pub fn ready_parts(&mut self)->Result<(&Arc<Instance>,&mut Broker),Error>{
        match &mut self.state{
            Started::Suspended(broker) if broker.available()&&!broker.dispatch_held()=>
                Ok((&self.instance,broker)),
            _=>Err(Error::Denied),
        }
    }
}
fn configuration_valid(installation:Hash,witness:&str,vault:&str,confirmed:bool)->bool{
    confirmed&&installation!=[0;32]&&!witness.trim().is_empty()&&!vault.trim().is_empty()&&witness!=vault
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn refuses_implicit_or_shared_collection_boundary(){
        assert!(!configuration_valid([0;32],"w","v",true));
        assert!(!configuration_valid([1;32],"same","same",true));
        assert!(!configuration_valid([1;32]," ","v",true));
        assert!(!configuration_valid([1;32],"w","v",false));
        assert!(configuration_valid([1;32],"w","v",true));
    }
}
