//! Trusted local Windows host for the existing F18 credential service.
//! Deliberately suspended: no provider dispatch, canonical account writes,
//! OS credential extraction, IPC authority or new keyring implementation.
use ai_domain::OwnerId;
use ai_persistence::{Instance,StoreError};
use ai_provider_gateway::{
    AccountKey,Scope,
    claude::manual::{authorization::Authority,native::catalog::{self,windows::{
        foreground,principal::Principal,verify_product_store,
    }}},
    credential_broker::{Hash,host::{self,Clock,SystemClock},recovery,startup::{self,Started}},
    credential_vault::windows_store::WindowsStore,
};
use std::{path::Path,sync::Arc};

#[derive(Debug)]
pub enum Error { Store(StoreError),Startup(startup::Error),Recovery(recovery::Error),Host(host::Error),Catalog(catalog::Error),Denied }
impl From<catalog::Error> for Error{fn from(e:catalog::Error)->Self{Self::Catalog(e)}}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProfileView{
    pub account:String,
    pub paths_available:bool,
    pub broker_revoked:Option<bool>,
    pub canonical_registration_available:bool,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Inventory{
    pub profiles:Vec<ProfileView>,
    pub fixed_fence_ready:bool,
    pub catalog_stamp:Option<[u8;32]>,
    pub recovery_required:bool,
    pub dispatch_held:Option<bool>,
}
pub struct WindowsProductCredentials{
    state:Started<WindowsStore>,
    instance:Arc<Instance>,
    principal:Principal,
}
impl WindowsProductCredentials{
    pub async fn reopen(root:&Path,installation:Hash,boundary_confirmed:bool)->Result<Self,Error>{
        Self::start(root,installation,boundary_confirmed,false).await
    }
    pub async fn provision(root:&Path,installation:Hash,boundary_confirmed:bool,confirmed:bool)->Result<Self,Error>{
        if !confirmed{return Err(Error::Denied);}
        Self::start(root,installation,boundary_confirmed,true).await
    }
    async fn start(root:&Path,installation:Hash,boundary_confirmed:bool,provision:bool)->Result<Self,Error>{
        if !boundary_confirmed||installation==[0;32]{return Err(Error::Denied);}
        let root=crate::claude_windows_desktop::local_path(root).map_err(|_|Error::Denied)?;
        let principal=Principal::current()?;
        verify_product_store(&principal,&root)?;
        // Require existing product lock; no implicit new installation.
        if !std::fs::symlink_metadata(root.join("instance.lock")).map_err(|_|Error::Denied)?.is_file(){return Err(Error::Denied);}
        let db=Instance::open(&root).await.map_err(Error::Store)?;
        verify_product_store(&principal,&root)?;
        let (instance,configuration)=db.attach_windows_credential_host(installation,boundary_confirmed).await.map_err(Error::Store)?;
        verify_product_store(&principal,&root)?;
        let state=if provision{configuration.provision_windows(&SystemClock,true).await}
            else{configuration.reopen_windows(&SystemClock).await}.map_err(Error::Startup)?;
        let result=Self{state,instance,principal};
        result.check()?;
        Ok(result)
    }
    fn check(&self)->Result<(),Error>{
        verify_product_store(&self.principal,self.instance.instance_directory())?;
        if matches!(&self.state,Started::Suspended(b) if b.available()){return Err(Error::Denied);}
        Ok(())
    }
    pub fn owner(&self)->&OwnerId{self.principal.owner()}
    pub fn recovery_required(&self)->bool{matches!(&self.state,Started::Recovery(_))}
    pub async fn recovery_plan(&self)->Result<recovery::Plan,Error>{
        self.check()?;
        let Started::Recovery(session)=&self.state else{return Err(Error::Denied);};
        let plan=session.plan().await.map_err(Error::Recovery)?;
        self.check()?;
        Ok(plan)
    }
    /// Consumes the owner on failure, never enables dispatch after recovery.
    pub async fn reconcile(self,approval:recovery::Approval)->Result<Self,Error>{
        self.check()?;
        let Self{state,instance,principal}=self;
        let Started::Recovery(session)=state else{return Err(Error::Denied);};
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        let broker=session.reconcile(now,approval).await.map_err(Error::Recovery)?;
        let result=Self{state:Started::Suspended(broker),instance,principal};
        result.check()?;
        Ok(result)
    }
    /// Merge exact native profiles and anchored F18 deny-list. During
    /// recovery expose unknown broker state, never infer an active account.
    pub async fn inventory(&mut self)->Result<Inventory,Error>{
        self.check()?;
        let root=self.instance.instance_directory();
        let (rows,fixed,stamp)=foreground::inventory(root)?;
        let mut profiles=Vec::with_capacity(rows.len());
        let dispatch_held=match &mut self.state{
            Started::Recovery(_)=>{
                for row in &rows{profiles.push(ProfileView{account:row.account.account.as_str().into(),
                    paths_available:row.paths_available,broker_revoked:None,canonical_registration_available:false});}
                None
            }
            Started::Suspended(broker)=>{
                let revisions=broker.revisions();
                let before=SystemClock.now_ms().map_err(Error::Host)?;
                for row in &rows{
                    if &row.account.owner!=self.principal.owner(){return Err(Error::Denied);}
                    let now=SystemClock.now_ms().map_err(Error::Host)?;
                    if now<before{return Err(Error::Denied);}
                    let view=broker.account_inventory(now,&row.account,0).await.map_err(Error::Host)?;
                    if view.account!=row.account||view.available||broker.revisions()!=revisions{return Err(Error::Denied);}
                    profiles.push(ProfileView{account:row.account.account.as_str().into(),paths_available:row.paths_available,
                        broker_revoked:Some(view.revoked),canonical_registration_available:false});
                }
                Some(broker.dispatch_held())
            }
        };
        let (fresh_rows,fresh_fixed,fresh_stamp)=foreground::inventory(root)?;
        if fresh_fixed!=fixed||fresh_stamp!=stamp||fresh_rows.len()!=rows.len()||
            fresh_rows.iter().zip(&rows).any(|(a,b)|a.account!=b.account||a.paths_available!=b.paths_available){
            return Err(Error::Denied);
        }
        self.check()?;
        Ok(Inventory{profiles,fixed_fence_ready:fixed,catalog_stamp:stamp,recovery_required:self.recovery_required(),dispatch_held})
    }
    /// Shared F01/F14 identity proof preflight with F18 checks before and
    /// after. The independent authority must verify official isolated
    /// login and no extra charge; neither status JSON nor plan is evidence.
    /// No SQL write, no canonical epoch, no session authorization.
    pub async fn review_native<A:Authority>(
        &mut self,key:&AccountKey,scope:&Scope,authority:A,
        mut native_clock:impl FnMut()->Result<u64,catalog::Error>,
    )->Result<[u8;32],Error>{
        self.check()?;
        if &key.owner!=self.principal.owner()||scope.owner!=key.owner||key.provider.as_str()!="claude"{return Err(Error::Denied);}
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        let revisions=broker.revisions();
        let before=SystemClock.now_ms().map_err(Error::Host)?;
        let view=broker.account_inventory(before,key,0).await.map_err(Error::Host)?;
        if &view.account!=key||view.revoked||view.available{return Err(Error::Denied);}
        let mut reviewed=foreground::review_native_account(self.instance.instance_directory(),key,scope,authority,&mut native_clock)?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        if now<before||now.saturating_sub(before)>=30_000{return Err(Error::Denied);}
        let view=broker.account_inventory(now,key,0).await.map_err(Error::Host)?;
        if &view.account!=key||view.revoked||view.available||broker.dispatch_held()||broker.revisions()!=revisions{return Err(Error::Denied);}
        let proof=reviewed.revalidate(&mut native_clock)?;
        let after=SystemClock.now_ms().map_err(Error::Host)?;
        if after<now||after.saturating_sub(before)>=30_000{return Err(Error::Denied);}
        self.check()?;
        Ok(proof)
    }
}
