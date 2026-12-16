//! Trusted local Windows host for the existing F18 credential service.
//! Deliberately suspended: canonical identity metadata only, no provider dispatch,
//! OS credential extraction, IPC authority or new keyring implementation.
use ai_domain::{OwnerId,WorkspaceId,ProjectId,ConversationId,SessionId};
use ai_persistence::{Instance,StoreError,ProviderAccountKey,ProviderAccountPage,ProviderAccountSummary,BrowserSessionScope,WorkspaceRecord,ProjectRecord,SessionSummary,ProviderSelection,SelectionState};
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
pub enum Error { Store(StoreError),Startup(startup::Error),Recovery(recovery::Error),Host(host::Error),Catalog(catalog::Error),Workspace(ai_workspace::Error),Denied,ReconciliationRequired }
impl From<catalog::Error> for Error{fn from(e:catalog::Error)->Self{Self::Catalog(e)}}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProfileView{
    pub account:String,
    pub paths_available:bool,
    pub broker_revoked:Option<bool>,
    /// Structural prerequisites only, never independent identity proof.
    pub canonical_preflight_ready:bool,
    pub canonical_epoch:Option<u64>,
    pub canonical_revoked:Option<bool>,
}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Inventory{
    pub profiles:Vec<ProfileView>,
    pub fixed_fence_ready:bool,
    pub catalog_stamp:Option<[u8;32]>,
    pub canonical_owner_bound:bool,
    pub recovery_required:bool,
    pub dispatch_held:Option<bool>,
}
enum NativeOperation<'a>{
    Review,
    Register{expected_epoch:u64,session:&'a SessionId},
    Match{epoch:&'a ProviderAccountKey,session:&'a SessionId},
    Select{epoch:&'a ProviderAccountKey,session:&'a SessionId,expected_revision:u64},
}
enum NativeResult{
    Proof([u8;32]),
    Registered(ProviderAccountKey),
    Matched(ProviderAccountSummary),
    Selected(ProviderSelection),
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
        let db=Instance::open_existing(&root).await.map_err(Error::Store)?;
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
    /// One-time explicit local binding under the retained suspended broker.
    /// No implicit owner creation during normal startup or recovery.
    pub async fn bind_canonical_owner(&mut self,confirmed:bool)->Result<(),Error>{
        self.check()?;
        if !confirmed{return Err(Error::Denied);}
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        broker.maintain_once(&SystemClock,0).await.map_err(Error::Host)?;
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        let owner=self.instance.bind_windows_owner(true).await.map_err(Error::Store)?;
        if &owner!=self.principal.owner(){return Err(Error::ReconciliationRequired);}
        broker.maintain_once(&SystemClock,0).await.map_err(|_|Error::ReconciliationRequired)?;
        if broker.available()||broker.dispatch_held(){return Err(Error::ReconciliationRequired);}
        self.check().map_err(|_|Error::ReconciliationRequired)
    }
    /// Historical metadata for the latest epoch, including retired native
    /// profiles; a page is never a grant and works during F18 recovery.
    pub async fn canonical_accounts(&self,after:Option<&str>,limit:u32)->Result<ProviderAccountPage,Error>{
        self.check()?;
        if self.instance.windows_owner_id().await.map_err(Error::Store)?.as_ref()!=Some(self.principal.owner()){
            return Err(Error::Denied);
        }
        let page=self.instance.list_windows_native_accounts(after,limit).await.map_err(Error::Store)?;
        self.check()?;
        Ok(page)
    }
    async fn metadata_ready(&self)->Result<(),Error>{
        self.check()?;
        if self.instance.windows_owner_id().await.map_err(Error::Store)?.as_ref()!=Some(self.principal.owner()){
            return Err(Error::Denied);
        }
        Ok(())
    }
    async fn mutation_ready(&mut self)->Result<(),Error>{
        self.metadata_ready().await?;
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        broker.maintain_once(&SystemClock,0).await.map_err(Error::Host)?;
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        self.check()
    }
    pub async fn create_workspace(&mut self,id:&WorkspaceId)->Result<(),Error>{
        self.mutation_ready().await?;
        self.instance.windows_create_workspace(id).await.map_err(Error::Store)
    }
    pub async fn create_project(&mut self,id:&ProjectId,workspace:&WorkspaceId)->Result<(),Error>{
        self.mutation_ready().await?;
        self.instance.windows_create_project(id,workspace).await.map_err(Error::Store)
    }
    pub async fn rename_project(&mut self,id:&ProjectId,name:&str)->Result<(),Error>{
        self.mutation_ready().await?;
        self.instance.windows_rename_project(id,name).await.map_err(Error::Store)
    }
    pub async fn create_project_session(&mut self,project:&ProjectId,chat:&ConversationId,session:&SessionId)->Result<BrowserSessionScope,Error>{
        self.mutation_ready().await?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_create_project_session(project,chat,session,now).await.map_err(Error::Store)
    }
    pub async fn create_session(&mut self,chat:&ConversationId,session:&SessionId)->Result<BrowserSessionScope,Error>{
        self.mutation_ready().await?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_create_session(chat,session,now).await.map_err(Error::Store)
    }
    pub async fn close_session(&mut self,session:&SessionId)->Result<(),Error>{
        self.mutation_ready().await?;
        // This is a logical session only, with no managed runtime yet.
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_close_session(session,now).await.map_err(Error::Store)
    }
    pub async fn list_workspaces(&self,after:Option<&WorkspaceId>,limit:u32)->Result<Vec<WorkspaceRecord>,Error>{
        self.metadata_ready().await?;
        self.instance.windows_list_workspaces(after,limit).await.map_err(Error::Store)
    }
    pub async fn list_projects(&self,workspace:&WorkspaceId,after:Option<&ProjectId>,limit:u32)->Result<Vec<ProjectRecord>,Error>{
        self.metadata_ready().await?;
        self.instance.windows_list_projects(workspace,after,limit).await.map_err(Error::Store)
    }
    pub async fn list_sessions(&self,after:Option<&SessionId>,limit:u32)->Result<Vec<SessionSummary>,Error>{
        self.metadata_ready().await?;
        self.instance.windows_list_sessions(after,limit).await.map_err(Error::Store)
    }
    /// Resolve scope from product metadata, not client claims.
    pub async fn session_scope(&self,session:&SessionId)->Result<Scope,Error>{
        self.metadata_ready().await?;
        let row=self.instance.windows_session_scope(session).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
        if &row.owner!=self.principal.owner(){return Err(Error::Denied);}
        Ok(Scope{owner:row.owner,workspace:row.workspace,project:Some(row.project),conversation:row.conversation})
    }
    /// Initialize only the existing ai-workspace registry, under the
    /// retained product owner. An existing registry is never overwritten.
    pub async fn initialize_workspace_registry(&mut self,confirmed:bool)->Result<(),Error>{
        if !confirmed{return Err(Error::Denied);}
        self.mutation_ready().await?;
        crate::windows_workspace::Registry::initialize(self.instance.instance_directory())
    }
    pub async fn preview_project_folder(&self,project:&ProjectId,folder:&Path,control:&Path,origin:ai_workspace::FolderOrigin,admin:Option<&Path>)->Result<ai_workspace::BindingReview,Error>{
        self.metadata_ready().await?;
        if self.recovery_required(){return Err(Error::Denied);}
        let workspace=self.instance.windows_live_project(project).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
        let registry=crate::windows_workspace::Registry::open(self.instance.instance_directory())?;
        let review=registry.review(&workspace,project,folder,control,origin,admin)?;
        if self.instance.windows_live_project(project).await.map_err(Error::Store)?.as_ref()!=Some(&workspace){return Err(Error::Denied);}
        Ok(review)
    }
    pub async fn bind_project_folder(&mut self,project:&ProjectId,review:&ai_workspace::BindingReview,confirmed:bool)->Result<ai_workspace::FolderBinding,Error>{
        if !confirmed{return Err(Error::Denied);}
        self.mutation_ready().await?;
        let workspace=self.instance.windows_live_project(project).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
        let mut registry=crate::windows_workspace::Registry::open(self.instance.instance_directory())?;
        let binding=registry.register(&workspace,project,review)?;
        if self.instance.windows_live_project(project).await.map_err(|_|Error::ReconciliationRequired)?.as_ref()!=Some(&workspace){return Err(Error::ReconciliationRequired);}
        self.check().map_err(|_|Error::ReconciliationRequired)?;
        Ok(binding)
    }
    pub async fn session_folder(&self,session:&SessionId)->Result<ai_workspace::FolderBinding,Error>{
        let scope=self.session_scope(session).await?;
        let project=scope.project.as_ref().ok_or(Error::Denied)?;
        let registry=crate::windows_workspace::Registry::open(self.instance.instance_directory())?;
        let binding=registry.resolve(&scope.workspace,project)?;
        if self.session_scope(session).await?!=scope{return Err(Error::Denied);}
        registry.recheck(&scope.workspace,project,&binding)?;
        Ok(binding)
    }
    /// Merge exact native profiles and anchored F18 deny-list. During
    /// recovery expose unknown broker state, never infer an active account.
    pub async fn inventory(&mut self)->Result<Inventory,Error>{
        self.check()?;
        let root=self.instance.instance_directory();
        let (rows,fixed,stamp)=foreground::inventory(root)?;
        let owner_bound=self.instance.windows_owner_id().await.map_err(Error::Store)?.as_ref()==Some(self.principal.owner());
        // Read exact current epochs independently of F18 availability. Keep
        // the cursor bounded; never mistake truncated inventory for absence.
        let mut canonical=std::collections::BTreeMap::new();
        if owner_bound{
            let mut cursor:Option<String>=None;
            loop{
                let page=self.instance.list_windows_native_accounts(cursor.as_deref(),64).await.map_err(Error::Store)?;
                for record in page.records{
                    if canonical.insert(record.key.id.clone(),record).is_some()||canonical.len()>4096{return Err(Error::Denied);}
                }
                match page.next{
                    Some(next) if cursor.as_deref().is_none_or(|old|old<next.id.as_str())=>cursor=Some(next.id),
                    Some(_)=>return Err(Error::Denied),
                    None=>break,
                }
            }
        }
        let mut profiles=Vec::with_capacity(rows.len());
        let dispatch_held=match &mut self.state{
            Started::Recovery(_)=>{
                for row in &rows{profiles.push(ProfileView{account:row.account.account.as_str().into(),
                    paths_available:row.paths_available,broker_revoked:None,canonical_preflight_ready:false,
                    canonical_epoch:canonical.get(row.account.account.as_str()).map(|r|r.key.epoch),
                    canonical_revoked:canonical.get(row.account.account.as_str()).map(|r|r.revoked_ms.is_some())});}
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
                        broker_revoked:Some(view.revoked),
                        canonical_preflight_ready:owner_bound&&fixed&&row.paths_available&&!view.revoked&&!broker.dispatch_held(),
                        canonical_epoch:canonical.get(row.account.account.as_str()).map(|r|r.key.epoch),
                        canonical_revoked:canonical.get(row.account.account.as_str()).map(|r|r.revoked_ms.is_some())});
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
        Ok(Inventory{profiles,fixed_fence_ready:fixed,catalog_stamp:stamp,canonical_owner_bound:owner_bound,recovery_required:self.recovery_required(),dispatch_held})
    }
    /// Resolve an exact current selection candidate. This is a read-only
    /// preview, never a proof, automatic account fallback or dispatch grant.
    pub async fn selection_candidate(&mut self,session:&SessionId,epoch:&ProviderAccountKey,expected_revision:u64)
        ->Result<Scope,Error>{
        self.metadata_ready().await?;
        let scope=self.session_scope(session).await?;
        let row=self.instance.windows_provider_account(epoch).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        if row.provider!=ai_persistence::ProviderKind::Claude||row.billing!=ai_persistence::BillingKind::Subscription||
            row.revoked_ms.is_some()||row.bound_ms>now{return Err(Error::Denied);}
        let current=self.instance.windows_latest_account(&epoch.id).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
        if current.key!=*epoch||current.revoked_ms.is_some(){return Err(Error::Denied);}
        let selection=self.instance.windows_provider_selection(session,now).await.map_err(Error::Store)?;
        if selection.as_ref().map_or(0,|s|s.revision)!=expected_revision||
            selection.as_ref().is_some_and(|s|matches!(s.state,SelectionState::SessionUnavailable|SelectionState::ProviderBound|SelectionState::NotYetObserved)||s.account.as_ref()==Some(epoch)){
            return Err(Error::Denied);
        }
        let inventory=self.inventory().await?;
        if inventory.recovery_required||inventory.dispatch_held!=Some(false)||!inventory.fixed_fence_ready||
            !inventory.profiles.iter().any(|r|r.account==epoch.id&&r.canonical_epoch==Some(epoch.epoch)&&
                r.canonical_revoked==Some(false)&&r.canonical_preflight_ready){return Err(Error::Denied);}
        self.session_folder(session).await?;
        if self.session_scope(session).await?!=scope{return Err(Error::Denied);}
        self.check()?;
        Ok(scope)
    }
    /// Create only a fresh local profile ID, under the retained suspended
    /// broker and existing product/native leases. No registration or login.
    pub async fn create_unregistered_profile(&mut self,id:ai_provider_gateway::AccountId,confirmed:bool)->Result<(),Error>{
        if !confirmed{return Err(Error::Denied);}
        self.mutation_ready().await?;
        if self.instance.windows_latest_account(id.as_str()).await.map_err(Error::Store)?.is_some(){return Err(Error::Denied);}
        let inventory=self.inventory().await?;
        if !inventory.fixed_fence_ready||inventory.dispatch_held!=Some(false)||
            inventory.profiles.iter().any(|r|r.account==id.as_str()){return Err(Error::Denied);}
        let key=AccountKey{owner:self.principal.owner().clone(),provider:ai_provider_gateway::ProviderId::parse("claude").map_err(|_|Error::Denied)?,account:id.clone()};
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        let observed=broker.account_inventory(now,&key,0).await.map_err(Error::Host)?;
        if observed.account!=key||observed.revoked||observed.available||broker.dispatch_held(){return Err(Error::Denied);}
        ai_provider_gateway::claude::manual::native::catalog::windows::maintenance::create_private_profile(self.instance.instance_directory(),id)?;
        self.check().map_err(|_|Error::ReconciliationRequired)
    }
    /// Forget a never-registered native profile only. Retain its home,
    /// credentials and retired path; no deletion, logout or canonical
    /// revocation is inferred. Registered history requires a separate
    /// reconciliation flow, not this maintenance operation.
    pub async fn forget_unregistered_profile(&mut self,id:ai_provider_gateway::AccountId,confirmed:bool)->Result<(),Error>{
        if !confirmed{return Err(Error::Denied);}
        self.mutation_ready().await?;
        if self.instance.windows_latest_account(id.as_str()).await.map_err(Error::Store)?.is_some(){return Err(Error::Denied);}
        let inventory=self.inventory().await?;
        if !inventory.fixed_fence_ready||inventory.dispatch_held!=Some(false)||
            !inventory.profiles.iter().any(|r|r.account==id.as_str()&&r.canonical_epoch.is_none()&&r.broker_revoked==Some(false)){
            return Err(Error::Denied);
        }
        // The exclusive F01 lease remains held across the local
        // confirmation and catalogue commit. No alternate canonical writer.
        ai_provider_gateway::claude::manual::native::catalog::windows::maintenance::forget_private_profile(self.instance.instance_directory(),id)?;
        self.check().map_err(|_|Error::ReconciliationRequired)
    }
    /// Shared F01/F14 identity proof preflight with F18 checks before and
    /// after. The independent authority must verify official isolated
    /// login and no extra charge; neither status JSON nor plan is evidence.
    /// No SQL write, no canonical epoch, no session authorization.
    pub async fn review_native<A:Authority>(
        &mut self,key:&AccountKey,scope:&Scope,authority:A,
        native_clock:impl FnMut()->Result<u64,catalog::Error>,
    )->Result<[u8;32],Error>{
        match self.native_operation(key,scope,authority,native_clock,NativeOperation::Review).await?{
            NativeResult::Proof(proof)=>Ok(proof),_=>Err(Error::Denied),
        }
    }
    /// Publish only the independently reviewed account identity using the
    /// existing canonical epoch transaction. No authorization to dispatch.
    /// The caller must be trusted and explicitly confirm this exact account.
    pub async fn register_native<A:Authority>(
        &mut self,key:&AccountKey,session:&SessionId,authority:A,expected_epoch:u64,
        native_clock:impl FnMut()->Result<u64,catalog::Error>,confirmed:bool,
    )->Result<ProviderAccountKey,Error>{
        if !confirmed{return Err(Error::Denied);}
        let scope=self.session_scope(session).await?;
        match self.native_operation(key,&scope,authority,native_clock,NativeOperation::Register{expected_epoch,session}).await?{
            NativeResult::Registered(epoch)=>Ok(epoch),_=>Err(Error::Denied),
        }
    }
    /// Reconcile exact persisted identity against fresh native and broker
    /// observations; no capability, session lease or login grant is returned.
    pub async fn review_registered<A:Authority>(
        &mut self,key:&AccountKey,session:&SessionId,epoch:&ProviderAccountKey,authority:A,
        native_clock:impl FnMut()->Result<u64,catalog::Error>,
    )->Result<ProviderAccountSummary,Error>{
        if epoch.id!=key.account.as_str(){return Err(Error::Denied);}
        let scope=self.session_scope(session).await?;
        match self.native_operation(key,&scope,authority,native_clock,NativeOperation::Match{epoch,session}).await?{
            NativeResult::Matched(row)=>Ok(row),_=>Err(Error::Denied),
        }
    }
    /// Persist an explicitly selected registered account, under the same
    /// native and physical project leases as the exact proof review.
    pub async fn select_account<A:Authority>(&mut self,key:&AccountKey,session:&SessionId,epoch:&ProviderAccountKey,expected_revision:u64,authority:A,native_clock:impl FnMut()->Result<u64,catalog::Error>,confirmed:bool)->Result<ProviderSelection,Error>{
        if !confirmed||epoch.id!=key.account.as_str()||&key.owner!=self.principal.owner()||key.provider.as_str()!="claude"{return Err(Error::Denied);}
        let scope=self.selection_candidate(session,epoch,expected_revision).await?;
        match self.native_operation(key,&scope,authority,native_clock,NativeOperation::Select{epoch,session,expected_revision}).await?{
            NativeResult::Selected(selection)=>Ok(selection),_=>Err(Error::Denied),
        }
    }
    /// Historical selection only, including cleared, revoked and closed.
    /// No restoration of a runtime or automatic switching to another epoch.
    pub async fn selected_account(&self,session:&SessionId)->Result<Option<ProviderSelection>,Error>{
        self.metadata_ready().await?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_provider_selection(session,now).await.map_err(Error::Store)
    }
    pub async fn clear_selection(&mut self,session:&SessionId,expected_revision:u64,confirmed:bool)->Result<ProviderSelection,Error>{
        if !confirmed{return Err(Error::Denied);}
        self.mutation_ready().await?;
        self.session_scope(session).await?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_set_provider_selection(session,expected_revision,None,now).await.map_err(Error::Store)
    }
    async fn native_operation<A:Authority>(
        &mut self,key:&AccountKey,scope:&Scope,authority:A,
        mut native_clock:impl FnMut()->Result<u64,catalog::Error>,operation:NativeOperation<'_>,
    )->Result<NativeResult,Error>{
        self.check()?;
        if !matches!(&operation,NativeOperation::Review) &&
            self.instance.windows_owner_id().await.map_err(Error::Store)?.as_ref()!=Some(self.principal.owner()){
            return Err(Error::Denied);
        }
        let session=match &operation{NativeOperation::Review=>None,NativeOperation::Register{session,..}|NativeOperation::Match{session,..}|NativeOperation::Select{session,..}=>Some(*session)};
        if let Some(session)=session{if self.session_scope(session).await?!=*scope{return Err(Error::Denied);}}
        // The physical project directory is resolved from the shared registry,
        // never accepted from an independently supplied provider observation.
        let physical=if session.is_some(){
            let project=scope.project.as_ref().ok_or(Error::Denied)?;
            let registry=crate::windows_workspace::Registry::open(self.instance.instance_directory())?;
            let binding=registry.resolve(&scope.workspace,project)?;
            Some((registry,binding))
        }else{None};
        if &key.owner!=self.principal.owner()||scope.owner!=key.owner||key.provider.as_str()!="claude"{return Err(Error::Denied);}
        let Started::Suspended(broker)=&mut self.state else{return Err(Error::Denied);};
        if broker.available()||broker.dispatch_held(){return Err(Error::Denied);}
        let revisions=broker.revisions();
        let before=SystemClock.now_ms().map_err(Error::Host)?;
        let view=broker.account_inventory(before,key,0).await.map_err(Error::Host)?;
        if &view.account!=key||view.revoked||view.available{return Err(Error::Denied);}
        let mut reviewed=foreground::review_native_account(self.instance.instance_directory(),key,scope,authority,&mut native_clock)?;
        if let Some((registry,binding))=&physical{
            if reviewed.workspace()!=binding.root.as_path(){return Err(Error::Denied);}
            registry.recheck(&scope.workspace,scope.project.as_ref().ok_or(Error::Denied)?,binding)?;
        }
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        if now<before||now.saturating_sub(before)>=30_000{return Err(Error::Denied);}
        let view=broker.account_inventory(now,key,0).await.map_err(Error::Host)?;
        if &view.account!=key||view.revoked||view.available||broker.dispatch_held()||broker.revisions()!=revisions{return Err(Error::Denied);}
        let proof=reviewed.revalidate(&mut native_clock)?;
        let after=SystemClock.now_ms().map_err(Error::Host)?;
        if after<now||after.saturating_sub(before)>=30_000{return Err(Error::Denied);}
        // Keep the exact native journal/Authority and exclusive F01 lease
        // alive across the canonical transaction and its readback.
        let mut persisted=false;
        let result=match operation{
            NativeOperation::Review=>NativeResult::Proof(proof),
            NativeOperation::Register{expected_epoch,..}=>{
                let epoch=self.instance.record_windows_native_account(key.account.as_str(),expected_epoch,proof,after)
                    .await.map_err(|_|Error::ReconciliationRequired)?;
                persisted=true;
                let row=self.instance.match_windows_native_account(&epoch,proof).await
                    .map_err(|_|Error::ReconciliationRequired)?.ok_or(Error::ReconciliationRequired)?;
                if row.revoked_ms.is_some()||row.bound_ms>after||epoch.id!=key.account.as_str()||
                    expected_epoch.checked_add(1)!=Some(epoch.epoch){return Err(Error::ReconciliationRequired);}
                NativeResult::Registered(epoch)
            }
            NativeOperation::Match{epoch,..}=>{
                let row=self.instance.match_windows_native_account(epoch,proof).await.map_err(Error::Store)?
                    .ok_or(Error::Denied)?;
                // The canonical uniqueness and successor constraints make
                // an unrevoked epoch the only possible current epoch.
                if row.revoked_ms.is_some()||row.bound_ms>after{return Err(Error::Denied);}
                NativeResult::Matched(row)
            }
            NativeOperation::Select{epoch,session,expected_revision}=>{
                let row=self.instance.match_windows_native_account(epoch,proof).await.map_err(Error::Store)?.ok_or(Error::Denied)?;
                if row.revoked_ms.is_some()||row.bound_ms>after{return Err(Error::Denied);}
                let selection=self.instance.windows_set_provider_selection(session,expected_revision,Some(epoch),after)
                    .await.map_err(|_|Error::ReconciliationRequired)?;
                persisted=true;
                if selection.state!=SelectionState::Selected||selection.account.as_ref()!=Some(epoch){
                    return Err(Error::ReconciliationRequired);
                }
                NativeResult::Selected(selection)
            }
        };
        let recheck=async{
            let final_now=SystemClock.now_ms().map_err(Error::Host)?;
            if final_now<after||final_now.saturating_sub(before)>=30_000{return Err(Error::Denied);}
            let view=broker.account_inventory(final_now,key,0).await.map_err(Error::Host)?;
            if &view.account!=key||view.revoked||view.available||broker.dispatch_held()||broker.revisions()!=revisions{return Err(Error::Denied);}
            if reviewed.revalidate(&mut native_clock)?!=proof{return Err(Error::Denied);}
            if let Some((registry,binding))=&physical{
                if reviewed.workspace()!=binding.root.as_path(){return Err(Error::Denied);}
                registry.recheck(&scope.workspace,scope.project.as_ref().ok_or(Error::Denied)?,binding)?;
            }
            Ok::<(),Error>(())
        }.await;
        if let Err(e)=recheck{return Err(if persisted{Error::ReconciliationRequired}else{e});}
        if let Some(session)=session{
            match self.session_scope(session).await{
                Ok(fresh) if fresh==*scope=>{},
                _=>return Err(if persisted{Error::ReconciliationRequired}else{Error::Denied}),
            }
        }
        if let NativeResult::Selected(selection)=&result{
            let now=SystemClock.now_ms().map_err(|_|Error::ReconciliationRequired)?;
            if self.instance.windows_provider_selection(&selection.session,now).await.map_err(|_|Error::ReconciliationRequired)?.as_ref()!=Some(selection){
                return Err(Error::ReconciliationRequired);
            }
        }
        self.check().map_err(|e|if persisted{Error::ReconciliationRequired}else{e})?;
        Ok(result)
    }
}

/// Reuse the product credential wire catalogue of #31/#32. This is a
/// trusted in-process handler; a future Windows transport must authenticate
/// the peer before invoking it. No provider runtime status is fabricated.
impl WindowsProductCredentials{
    pub async fn credential_catalogue(&mut self,request:ai_ipc::product_credentials::Request)->ai_ipc::product_credentials::Reply{
        use ai_ipc::product_credentials as wire;
        let unavailable=||wire::Reply{version:wire::VERSION,sequence:request.sequence,state:wire::State::Unavailable as i32,..Default::default()};
        let Ok(op)=wire::validate_request(&request)else{return unavailable();};
        let result=async{
            self.check()?;
            let state=if self.recovery_required(){wire::State::Recovery}else{wire::State::Suspended};
            let mut reply=wire::Reply{version:wire::VERSION,sequence:request.sequence,state:state as i32,..Default::default()};
            let account_key=||ProviderAccountKey{id:request.after_id.clone(),epoch:request.after_epoch};
            let account=|a:ProviderAccountSummary|wire::Account{id:a.key.id,epoch:a.key.epoch,
                provider:a.provider.as_str().into(),billing:match a.billing{
                    ai_persistence::BillingKind::Subscription=>"subscription",ai_persistence::BillingKind::Api=>"api",ai_persistence::BillingKind::Local=>"local"
                }.into(),bound_ms:a.bound_ms,revoked_ms:a.revoked_ms};
            match op{
                wire::Operation::Status=>{},
                wire::Operation::Accounts=>{
                    self.metadata_ready().await?;
                    let after=(!request.after_id.is_empty()).then(account_key);
                    let page=self.instance.windows_provider_accounts(after.as_ref(),wire::PAGE_LIMIT).await.map_err(Error::Store)?;
                    reply.more=page.next.is_some();reply.accounts=page.records.into_iter().map(account).collect();
                }
                wire::Operation::CurrentAccounts=>{
                    let after=(!request.after_id.is_empty()).then_some(request.after_id.as_str());
                    let page=self.canonical_accounts(after,wire::PAGE_LIMIT).await?;
                    reply.more=page.next.is_some();reply.accounts=page.records.into_iter().map(account).collect();
                }
                wire::Operation::Account=>{
                    self.metadata_ready().await?;
                    if let Some(row)=self.instance.windows_provider_account(&account_key()).await.map_err(Error::Store)?{reply.accounts.push(account(row));}
                }
                wire::Operation::ClaudeProfiles=>{
                    if state!=wire::State::Suspended{return Err(Error::Denied);}
                    let inventory=self.inventory().await?;
                    if inventory.dispatch_held!=Some(false){return Err(Error::Denied);}
                    let mut rows:Vec<_>=inventory.profiles.into_iter().filter(|p|p.account.as_str()>request.after_id.as_str()).collect();
                    rows.sort_by(|a,b|a.account.cmp(&b.account));
                    if rows.windows(2).any(|p|p[0].account==p[1].account){return Err(Error::Denied);}
                    reply.more=rows.len()>wire::PAGE_LIMIT as usize;
                    reply.claude_profiles=rows.into_iter().take(wire::PAGE_LIMIT as usize)
                        .map(|r|wire::ClaudeProfile{profile_id:r.account,paths_available:r.paths_available,private_paths_ready:r.paths_available}).collect();
                }
                _=>return Err(Error::Denied),
            }
            self.check()?;
            wire::validate_reply(&request,&reply).map_err(|_|Error::Denied)?;
            Ok::<_,Error>(reply)
        }.await;
        result.unwrap_or_else(|_|unavailable())
    }
    pub async fn selection_page(&self,after:Option<&SessionId>,limit:u32)->Result<ai_persistence::ProviderSelectionPage,Error>{
        self.metadata_ready().await?;
        let now=SystemClock.now_ms().map_err(Error::Host)?;
        self.instance.windows_provider_selections(after,limit,now).await.map_err(Error::Store)
    }
}

#[cfg(feature="windows-product-ipc")]
impl WindowsProductCredentials{
    /// Trusted desktop launcher only. No listener discovery, arbitrary
    /// endpoint, recovery/selection mutation or provider dispatch.
    pub fn arm_credential_catalogue(&self,ui:&ai_provider_gateway::claude::manual::ProcessRef,executable:&Path)
        ->Result<ai_provider_gateway::claude::manual::native::catalog::windows::product_pipe::CatalogueListener,ai_ipc::control::ControlError>{
        use ai_ipc::control::ControlError;
        self.check().map_err(|_|ControlError::Unavailable)?;
        let listener=ai_provider_gateway::claude::manual::native::catalog::windows::product_pipe::CatalogueListener::bind(ui,executable)?;
        if listener.owner()!=self.owner(){return Err(ControlError::Identity);}
        Ok(listener)
    }
    pub async fn serve_credential_catalogue(&mut self,listener:ai_provider_gateway::claude::manual::native::catalog::windows::product_pipe::CatalogueListener)
        ->Result<(),ai_ipc::control::ControlError>{
        use ai_ipc::control::ControlError;
        self.check().map_err(|_|ControlError::Unavailable)?;
        if listener.owner()!=self.owner(){return Err(ControlError::Identity);}
        listener.serve(|request|self.credential_catalogue(request)).await
    }
}
