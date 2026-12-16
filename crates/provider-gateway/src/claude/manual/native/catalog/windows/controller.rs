//! Shared local Windows foreground entry for workbench integration.
//! Call from a dedicated local worker, not UI rendering, remote RPC,
//! tools, model dispatch or background scheduling.
use crate::{AccountId,claude::manual::native::catalog::{
    Error as CatalogError,windows::{self,foreground::{self,LocalCatalog}},
}};
pub use crate::claude::manual::native::catalog::windows::{
    foreground::Mode,desktop::{ConsoleRequest,RecoveryRequest,MaintenanceRequest,ProfileMaintenance,ConsoleProcess,ConsoleState,InstalledDaemon,REVIEW_TTL},
};
pub use crate::claude::manual::native::status::{Report,Login,Plan,MAX_REPORT_BYTES};
use std::{path::{Path,PathBuf,Component,Prefix},os::windows::fs::MetadataExt,time::Instant};
#[derive(Debug)]
pub enum Error{Path,Catalog(CatalogError),MissingFence,Busy,Selection,Stale}
impl From<CatalogError> for Error{fn from(e:CatalogError)->Self{Self::Catalog(e)}}
/// Verify supplied spelling before canonicalization so junctions cannot
/// be hidden at the desktop/CLI boundary.
pub fn local_path(path:&Path)->Result<PathBuf,Error>{
    let mut parts=path.components();
    if !matches!(parts.next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))||
        !matches!(parts.next(),Some(Component::RootDir))||
        parts.any(|c|!matches!(c,Component::Normal(_))){return Err(Error::Path);}
    for ancestor in path.ancestors(){
        if !ancestor.is_absolute(){continue;}
        let meta=std::fs::symlink_metadata(ancestor).map_err(|_|Error::Path)?;
        if meta.file_type().is_symlink()||meta.file_attributes()&0x400!=0{return Err(Error::Path);}
    }
    std::fs::canonicalize(path).map_err(|_|Error::Path)
}
/// Read-only inventory of local profile metadata. Authentication, quota
/// and provider account registration are separate product contracts.
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct ProfileRow{pub account:String,pub paths_available:bool}
#[derive(Debug,Clone,PartialEq,Eq)]
pub struct Inventory{pub profiles:Vec<ProfileRow>,pub fixed_fence_ready:bool,pub catalog_stamp:Option<[u8;32]>}
pub struct Panel{root:PathBuf}
impl Panel{
    pub fn new(root:&Path)->Result<Self,Error>{Ok(Self{root:local_path(root)?})}
    pub async fn inventory(&self)->Result<Inventory,Error>{
        let (rows,fixed_fence_ready,catalog_stamp)=foreground::inventory(&self.root)?;
        let profiles=rows.into_iter().map(|row|ProfileRow{
            account:row.account.account.as_str().to_owned(),paths_available:row.paths_available,
        }).collect();
        Ok(Inventory{profiles,fixed_fence_ready,catalog_stamp})
    }
    /// Read-only recovery review for a blocked fixed session, even while
    /// product serve runs. No launch, release, or restart eligibility
    /// claim. The actual recovery still requires local console consent.
    pub async fn recovery_review(&self)->Result<String,Error>{
        Ok(windows::review_fixed_recovery(&self.root)?.token)
    }
    /// Prepare only an eligible fixed v3 recovery. No provider launch,
    /// automatic release or access to the product database.
    pub async fn prepare_recovery(&self)->Result<RecoveryRequest,Error>{
        Ok(foreground::prepare_recovery(&self.root)?)
    }
    /// Explicit local import of an official diagnostic, not terminal
    /// scraping or a credential query. Caller owns the raw buffer and
    /// should discard it immediately; the projection holds no identity.
    pub async fn diagnostic(&self,account:AccountId,raw:&[u8],exit:i32)->Result<Report,Error>{
        if raw.is_empty()||raw.len()>MAX_REPORT_BYTES{return Err(CatalogError::Corrupt.into());}
        Ok(foreground::auth_report(&self.root,account,raw,exit)?)
    }
    /// Returns only a reviewed, expiring, single-use console handoff.
    /// The native catalogue lease is released before the desktop may
    /// show it, and the new console must obtain its own fresh exact review.
    pub async fn prepare(&self,account:AccountId,exe:&Path,workspace:&Path,mode:Mode)
        ->Result<ConsoleRequest,Error>{
        self.prepare_scoped(account,exe,Some(workspace),mode).await
    }
    pub async fn prepare_scoped(&self,account:AccountId,exe:&Path,workspace:Option<&Path>,mode:Mode)
        ->Result<ConsoleRequest,Error>{
        if mode.requires_workspace()&&workspace.is_none(){return Err(Error::Selection);}
        let exe=local_path(exe)?;
        let workspace=workspace.map(local_path).transpose()?;
        let catalog=LocalCatalog::inspect(&self.root,&exe)?;
        if !catalog.fixed_fence_ready()?{return Err(Error::MissingFence);}
        let review=catalog.preview_scoped(account,workspace.as_deref(),mode)?;
        Ok(ConsoleRequest::new(&self.root,review)?)
    }
}

/// A complete local selection, never an identity or entitlement grant.
/// Keep the product broker's account ID unchanged. Workspace and binary
/// changes are selection changes even if the account ID stays the same.
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct Selection{
    account:AccountId,executable:PathBuf,workspace:Option<PathBuf>,
}
impl Selection{
    pub fn new(account:AccountId,executable:&Path,workspace:&Path)->Result<Self,Error>{
        Ok(Self{account,executable:local_path(executable)?,workspace:Some(local_path(workspace)?)})
    }
    pub fn account_only(account:AccountId,executable:&Path)->Result<Self,Error>{
        Ok(Self{account,executable:local_path(executable)?,workspace:None})
    }
    pub fn account(&self)->&AccountId{&self.account}
    pub fn executable(&self)->&Path{&self.executable}
    pub fn workspace(&self)->Option<&Path>{self.workspace.as_deref()}
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Activity{
    Idle,ReviewReady,RecoveryReady,ConsoleOpen,ObservationUnavailable,NeedsRefresh,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Completion{
    Pending,WrapperExited(u32),DiagnosticReady,DiagnosticUnavailable,Discarded,
}
/// Copyable display state only. It never grants provider access.
pub struct Snapshot<'a>{
    pub generation:u64,pub selection:Option<&'a Selection>,
    pub inventory:Option<&'a Inventory>,pub activity:Activity,
    pub diagnostic:Option<Report>,
}
/// Owned display-only data for the local workbench worker boundary.
/// It contains no executable request, environment, credential or process handle.
/// Never send these private local paths to model, RPC or telemetry routes.
#[derive(Clone,Debug,PartialEq,Eq)]
pub enum ReviewView{
    Provider{account:String,executable:PathBuf,workspace:Option<PathBuf>,
        working_directory:PathBuf,mode:Mode,args:Vec<String>,executable_sha256:[u8;32]},
    Recovery{store:PathBuf,token:String},
    Maintenance{store:PathBuf,account:String,kind:ProfileMaintenance},
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct UiSnapshot{
    pub generation:u64,pub selection:Option<Selection>,pub inventory:Option<Inventory>,
    pub activity:Activity,pub diagnostic:Option<Report>,pub diagnostic_until:Option<Instant>,pub review:Option<ReviewView>,
}
impl UiSnapshot{
    fn inactive(&self)->bool{
        !matches!(self.activity,Activity::ConsoleOpen|Activity::ObservationUnavailable)
    }
    /// Availability hints only; the worker rechecks every action.
    pub fn can_prepare(&self,mode:Mode)->bool{
        self.inactive()&&self.selection.as_ref().is_some_and(|s|
            (!mode.requires_workspace()||s.workspace().is_some())&&
            self.inventory.as_ref().is_some_and(|i|i.fixed_fence_ready&&i.catalog_stamp.is_some()&&
                i.profiles.iter().any(|r|r.account==s.account().as_str()&&r.paths_available)))
    }
    pub fn can_launch(&self)->bool{self.inactive()&&self.review.is_some()}
    pub fn can_refresh(&self)->bool{self.inactive()}
    /// Eligibility still requires a new native recovery review.
    pub fn can_request_recovery(&self)->bool{self.inactive()}
}
struct Pending{generation:u64,request:Request}
enum Request{Provider(ConsoleRequest),Recovery(RecoveryRequest),Maintenance(MaintenanceRequest)}
impl Request{
    fn expired(&self)->bool{match self{Self::Provider(r)=>r.expired(),Self::Recovery(r)=>r.expired(),Self::Maintenance(r)=>r.expired()}}
}
struct Active{generation:u64,process:ConsoleProcess,catalog_stamp:Option<[u8;32]>}
struct Diagnostic{generation:u64,report:Report,until:Instant,catalog_stamp:[u8;32]}
/// Single owner on the local UI worker. No timer, scheduler, remote route,
/// auto-retry, or second account registry. The selected account is always
/// explicit. All UI actions refer to a generation returned by snapshot().
/// Opening the wrapper is not provider authorization; the separate native
/// console still requires RUN/RELEASE.
pub struct Controller{
    panel:Panel,selection:Option<Selection>,generation:u64,
    inventory:Option<Inventory>,pending:Option<Pending>,active:Option<Active>,
    diagnostic:Option<Diagnostic>,observation_failed:bool,
}
impl Controller{
    pub fn new(panel:Panel)->Self{
        Self{panel,selection:None,generation:0,inventory:None,pending:None,
            active:None,diagnostic:None,observation_failed:false}
    }
    fn advance(&mut self)->Result<(),Error>{
        self.generation=self.generation.checked_add(1).ok_or(Error::Stale)?;
        self.pending=None;self.diagnostic=None;
        Ok(())
    }
    fn expect_generation(&self,generation:u64)->Result<(),Error>{
        if self.generation!=generation{return Err(Error::Stale);}
        Ok(())
    }
    /// Changing even just the workspace invalidates reviews and reports.
    /// An existing wrapper is retained and still observed; it is never
    /// retargeted, interrupted or treated as a session for the new selection.
    pub fn select(&mut self,generation:u64,selection:Option<Selection>)->Result<(),Error>{
        self.expect_generation(generation)?;
        self.advance()?;
        self.selection=selection;
        Ok(())
    }
    pub fn snapshot(&self)->Snapshot<'_>{
        let activity=if self.active.is_some(){
            if self.observation_failed{Activity::ObservationUnavailable}else{Activity::ConsoleOpen}
        }else if self.pending.as_ref().is_some_and(|p|p.generation==self.generation&&!p.request.expired()){
            match self.pending.as_ref().map(|p|&p.request){
                Some(Request::Recovery(_))=>Activity::RecoveryReady,
                _=>Activity::ReviewReady,
            }
        }else if self.inventory.is_none(){Activity::NeedsRefresh}else{Activity::Idle};
        Snapshot{generation:self.generation,selection:self.selection.as_ref(),
            inventory:self.inventory.as_ref(),activity,
            diagnostic:self.diagnostic.as_ref().filter(|d|d.generation==self.generation&&Instant::now()<d.until)
                .map(|d|d.report)}
    }
    /// Copy the current view across the local worker boundary without
    /// transferring the single-use request or authority to launch it.
    pub fn ui_snapshot(&self)->UiSnapshot{
        let snapshot=self.snapshot();
        let review=match snapshot.activity{
            Activity::ReviewReady=>{
                if let Some(r)=self.maintenance_review(snapshot.generation){
                    Some(ReviewView::Maintenance{store:r.store().to_owned(),account:r.account().to_owned(),kind:r.kind()})
                }else{self.review(snapshot.generation).map(|r|ReviewView::Provider{
                    account:r.account().to_owned(),executable:r.executable().to_owned(),
                    workspace:r.workspace().map(Path::to_owned),working_directory:r.working_directory().to_owned(),
                    mode:r.mode(),args:r.args().iter().map(|arg|(*arg).to_owned()).collect(),
                    executable_sha256:r.executable_sha256(),
                })}
            },
            Activity::RecoveryReady=>self.recovery_review(snapshot.generation).map(|r|ReviewView::Recovery{
                store:r.store().to_owned(),token:r.token().to_owned(),
            }),
            _=>None,
        };
        UiSnapshot{generation:snapshot.generation,selection:snapshot.selection.cloned(),
            inventory:snapshot.inventory.cloned(),activity:snapshot.activity,diagnostic:snapshot.diagnostic,
            diagnostic_until:self.diagnostic.as_ref().filter(|d|d.generation==self.generation&&Instant::now()<d.until).map(|d|d.until),review}
    }
    /// Refresh is explicit and never polls the locked catalogue while the
    /// wrapper is active. Errors invalidate earlier availability instead
    /// of replacing it with an empty list.
    pub async fn refresh(&mut self,generation:u64)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        // A successful post-exit inventory refresh may preserve the
        // just-observed report for the same still-available selection.
        // Never extend its original deadline or reuse it on an error.
        let prior=self.diagnostic.take().filter(|d|d.generation==generation&&Instant::now()<d.until);
        self.advance()?;
        self.inventory=None;
        let inventory=self.panel.inventory().await?;
        self.install_inventory(inventory,prior);
        Ok(())
    }
    fn install_inventory(&mut self,inventory:Inventory,prior:Option<Diagnostic>){
        let stamp=inventory.catalog_stamp;
        self.inventory=Some(inventory);
        if self.available().is_ok(){
            self.diagnostic=prior.filter(|d|Instant::now()<d.until&&Some(d.catalog_stamp)==stamp).map(|d|
                Diagnostic{generation:self.generation,report:d.report,until:d.until,catalog_stamp:d.catalog_stamp});
        }else{
            self.diagnostic=None;
        }
    }
    fn available(&self)->Result<&Selection,Error>{
        let selected=self.selection.as_ref().ok_or(Error::Selection)?;
        let inventory=self.inventory.as_ref().ok_or(Error::Stale)?;
        if !inventory.fixed_fence_ready{return Err(Error::MissingFence);}
        if !inventory.profiles.iter().any(|r|r.account==selected.account.as_str()&&r.paths_available){
            return Err(Error::Selection);
        }
        Ok(selected)
    }
    /// No default account, no automatic fallback, and no reuse of an old
    /// confirmation after a failed or superseded preparation.
    pub async fn prepare(&mut self,generation:u64,mode:Mode)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        // Invalidate every prior review even if this preparation is refused.
        self.advance()?;
        let target=self.available()?.clone();
        if mode.requires_workspace()&&target.workspace.is_none(){return Err(Error::Selection);}
        let request=match self.panel.prepare_scoped(target.account.clone(),&target.executable,target.workspace(),mode).await{
            Ok(request)=>request,
            Err(e)=>{self.inventory=None;return Err(e);}
        };
        if request.account()!=target.account.as_str()||request.executable()!=target.executable||
            request.workspace()!=target.workspace()||request.mode()!=mode||
            request.catalog_stamp().is_none()||
            request.catalog_stamp()!=self.inventory.as_ref().and_then(|i|i.catalog_stamp){
            self.inventory=None;
            return Err(Error::Stale);
        }
        self.pending=Some(Pending{generation:self.generation,request:Request::Provider(request)});
        Ok(())
    }
    /// Render this exact review before the human clicks the launch action.
    pub fn review(&self,generation:u64)->Option<&ConsoleRequest>{
        self.pending.as_ref().filter(|p|p.generation==generation&&generation==self.generation&&!p.request.expired())
            .and_then(|p|match &p.request{Request::Provider(r)=>Some(r),_=>None})
    }
    /// Recovery is store-level, so it remains accessible when inventory
    /// cannot open because the fixed fence is Pending. Same generation,
    /// same single pending slot, and same active process ownership.
    pub async fn prepare_recovery(&mut self,generation:u64)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        self.advance()?;
        self.inventory=None;
        let request=self.panel.prepare_recovery().await?;
        self.pending=Some(Pending{generation:self.generation,request:Request::Recovery(request)});
        Ok(())
    }
    pub fn recovery_review(&self,generation:u64)->Option<&RecoveryRequest>{
        self.pending.as_ref().filter(|p|p.generation==generation&&generation==self.generation&&!p.request.expired())
            .and_then(|p|match &p.request{Request::Recovery(r)=>Some(r),_=>None})
    }
    pub async fn prepare_maintenance(&mut self,generation:u64,account:AccountId,kind:ProfileMaintenance)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        self.advance()?;
        self.inventory=None;
        let inventory=self.panel.inventory().await?;
        if !inventory.fixed_fence_ready{return Err(Error::MissingFence);}
        let exists=inventory.profiles.iter().any(|r|r.account==account.as_str());
        if exists!=(kind==ProfileMaintenance::Forget){return Err(Error::Selection);}
        let request=MaintenanceRequest::new(&self.panel.root,account,kind)?;
        self.inventory=Some(inventory);
        self.pending=Some(Pending{generation:self.generation,request:Request::Maintenance(request)});
        Ok(())
    }
    pub fn maintenance_review(&self,generation:u64)->Option<&MaintenanceRequest>{
        self.pending.as_ref().filter(|p|p.generation==generation&&generation==self.generation&&!p.request.expired())
            .and_then(|p|match &p.request{Request::Maintenance(r)=>Some(r),_=>None})
    }
    pub fn cancel_review(&mut self,generation:u64)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        self.advance()
    }
    /// Consumes the reviewed request once. An error is never retried.
    /// The caller must pass the trusted deployment's pinned daemon.
    pub fn launch(&mut self,generation:u64,daemon:&InstalledDaemon)->Result<(),Error>{
        self.launch_with_installation(generation,daemon,None)
    }
    /// Only the trusted product desktop supplies the installation identity.
    /// The non-product caller cannot launch a maintenance request.
    pub fn launch_with_installation(&mut self,generation:u64,daemon:&InstalledDaemon,installation:Option<[u8;32]>)->Result<(),Error>{
        self.expect_generation(generation)?;
        if self.active.is_some(){return Err(Error::Busy);}
        // A recovery request must not depend on a successful profile
        // inventory (Pending deliberately blocks that inventory).
        let pending=self.pending.take().ok_or(Error::Stale)?;
        if pending.generation!=generation||pending.request.expired(){
            self.advance()?;
            return Err(Error::Stale);
        }
        // Consuming a review invalidates its generation even if the
        // cached availability check or native launch subsequently fails.
        self.advance()?;
        if matches!(&pending.request,Request::Provider(_)){
            if let Err(e)=self.available(){self.inventory=None;return Err(e);}
        }
        self.inventory=None;
        self.observation_failed=false;
        let (process,catalog_stamp)=match pending.request{
            Request::Provider(request)=>{
                let stamp=request.catalog_stamp();
                (request.open_console(daemon)?,stamp)
            }
            Request::Recovery(request)=>(request.open_console(daemon)?,None),
            Request::Maintenance(request)=>(request.open_console(daemon,installation.ok_or(Error::Selection)?)?,None),
        };
        self.active=Some(Active{generation:self.generation,process,catalog_stamp});
        Ok(())
    }
    /// Poll the exact retained wrapper even after selection changes.
    /// An observation error does not drop the owner or enable another
    /// launch. A diagnostic can only attach to the same selection
    /// generation, and only for the remaining lifetime of that report.
    pub fn poll(&mut self)->Result<Completion,Error>{
        let active=self.active.as_ref().ok_or(Error::Selection)?;
        let generation=active.generation;
        let catalog_stamp=active.catalog_stamp;
        let state=match active.process.poll(){
            Ok(state)=>{self.observation_failed=false;state}
            Err(e)=>{self.observation_failed=true;return Err(e.into());}
        };
        if state==ConsoleState::WaitingForExit{return Ok(Completion::Pending);}
        // Completion changes which controls may be used. Invalidate
        // queued actions from the active view, including after a selection
        // change, before publishing any result for the new generation.
        let same_selection=generation==self.generation;
        self.advance()?;
        self.active=None;self.inventory=None;
        if !same_selection{return Ok(Completion::Discarded);}
        match state{
            ConsoleState::DiagnosticCompleted{report,remaining}=>{
                let Some(until)=Instant::now().checked_add(remaining) else{return Ok(Completion::DiagnosticUnavailable);};
                let Some(catalog_stamp)=catalog_stamp else{return Ok(Completion::DiagnosticUnavailable);};
                self.diagnostic=Some(Diagnostic{generation:self.generation,report,until,catalog_stamp});
                Ok(Completion::DiagnosticReady)
            }
            ConsoleState::DiagnosticUnavailable=>Ok(Completion::DiagnosticUnavailable),
            ConsoleState::WrapperExited(code)=>Ok(Completion::WrapperExited(code)),
            ConsoleState::WaitingForExit=>Ok(Completion::Pending),
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod controller_tests{
    use super::*;
    fn fixture()->Controller{
        // Pure state fixture, not a native catalogue or provider execution.
        Controller::new(Panel{root:PathBuf::from(r"C:\fixture")})
    }
    fn report()->Report{
        Report{login:Login::ReportedClaudeAi,plan:Plan::Max,identity_present:true,expiry_present:true}
    }
    #[test]
    fn selection_invalidates_report_even_when_same_account_is_selected_again(){
        let mut c=fixture();
        c.diagnostic=Some(Diagnostic{generation:0,report:report(),until:Instant::now()+std::time::Duration::from_secs(10),catalog_stamp:[3;32]});
        assert_eq!(c.snapshot().diagnostic,Some(report()));
        c.select(0,None).unwrap();
        assert_eq!(c.snapshot().diagnostic,None);
        assert!(matches!(c.select(0,None),Err(Error::Stale)));
    }
    #[test]
    fn refresh_preserves_only_available_unexpired_report_without_extending_deadline(){
        let mut c=fixture();
        c.selection=Some(Selection{
            account:AccountId::parse("first").unwrap(),
            executable:PathBuf::from(r"C:\fixture\claude.exe"),
            workspace:Some(PathBuf::from(r"C:\workspace")),
        });
        let until=Instant::now()+std::time::Duration::from_secs(10);
        let prior=Diagnostic{generation:0,report:report(),until,catalog_stamp:[3;32]};
        c.advance().unwrap();
        c.install_inventory(Inventory{profiles:vec![ProfileRow{account:"first".into(),paths_available:true}],
            fixed_fence_ready:true,catalog_stamp:Some([3;32])},Some(prior));
        assert_eq!(c.snapshot().diagnostic,Some(report()));
        assert_eq!(c.diagnostic.as_ref().unwrap().until,until);
        let prior=c.diagnostic.take();
        // Same identifier and available paths, but a newly committed
        // catalogue can represent an entirely different native profile.
        c.install_inventory(Inventory{profiles:vec![ProfileRow{account:"first".into(),paths_available:true}],
            fixed_fence_ready:true,catalog_stamp:Some([4;32])},prior);
        assert_eq!(c.snapshot().diagnostic,None);
    }
    #[test]
    fn owned_view_keeps_exact_selection_and_never_grants_launch(){
        let mut c=fixture();
        c.selection=Some(Selection{
            account:AccountId::parse("first").unwrap(),
            executable:PathBuf::from(r"C:\fixture\claude.exe"),workspace:None,
        });
        c.inventory=Some(Inventory{profiles:vec![ProfileRow{account:"first".into(),paths_available:true}],
            fixed_fence_ready:true,catalog_stamp:Some([3;32])});
        let view=c.ui_snapshot();
        assert!(view.can_prepare(Mode::AuthLogin));
        assert!(view.can_prepare(Mode::AuthLogout));
        assert!(!view.can_prepare(Mode::Open));
        assert!(!view.can_prepare(Mode::ResumePicker));
        assert!(!view.can_launch());
        c.select(view.generation,None).unwrap();
        assert!(matches!(c.select(view.generation,None),Err(Error::Stale)));
        assert!(!c.ui_snapshot().can_prepare(Mode::AuthLogin));
        assert_eq!(view.selection.as_ref().unwrap().account().as_str(),"first");
    }
    #[test]
    fn owned_view_fails_closed_on_missing_catalog_stamp_or_active_wrapper(){
        let mut c=fixture();
        c.selection=Some(Selection{
            account:AccountId::parse("first").unwrap(),
            executable:PathBuf::from(r"C:\fixture\claude.exe"),workspace:None,
        });
        c.inventory=Some(Inventory{profiles:vec![ProfileRow{account:"first".into(),paths_available:true}],
            fixed_fence_ready:true,catalog_stamp:None});
        let mut view=c.ui_snapshot();
        assert!(!view.can_prepare(Mode::AuthDiagnostic));
        view.activity=Activity::ObservationUnavailable;
        assert!(!view.can_refresh());
        assert!(!view.can_request_recovery());
        assert!(!view.can_launch());
    }
    #[test]
    fn expired_projection_cannot_reappear(){
        let mut c=fixture();
        c.diagnostic=Some(Diagnostic{generation:0,report:report(),until:Instant::now(),catalog_stamp:[3;32]});
        assert_eq!(c.snapshot().diagnostic,None);
        c.inventory=Some(Inventory{profiles:vec![],fixed_fence_ready:true,catalog_stamp:None});
        assert!(matches!(c.available(),Err(Error::Selection)));
        assert!(matches!(c.poll(),Err(Error::Selection)));
    }
}
