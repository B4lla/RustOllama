//! Foreground product composition for one explicitly selected native Claude
//! session. The actual launcher, native UI and authority remain independent.
//! No unofficial authentication, automated terminal injection or API fallback.
use super::{ProductCredentials,SharedProductCredentials,CredentialInventory,Error,LeasedStore,LinuxStore,Started};
use crate::{claude_observations,claude_runtime,claude_service::pinned,provider_auth_launcher::Terminal};
use ai_domain::SessionId;
use ai_persistence::ProviderAccountKey;
use ai_provider_gateway::claude::manual::{
    authorization,config_review,
    linux_platform::AtomicLauncher,
    journal::Journal,
    native::{catalog::{self,Catalog,ExternalRecovery,ExternalReview,ProfileStatus},external},
    live_surface::{SessionClock,local_panel::Painter},
    dispatch::control::wire::worker::linux::broker::{NativeUi,Revocation},
};
use std::future::Future;

pub(super) const NATIVE_CLI_HELP:&str="\nClaude native foreground operations (Linux, both product and native features; offline product startup):\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary list\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary create <profile-id>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary forget-unregistered <profile-id>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <revoke-local|reconcile-local-revoke> <account> <epoch>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary preview <account> <executable> <workspace|-> <open|resume|auth-status|auth-login|auth-logout>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <run|run-serve> <account> <executable> <workspace|-> <open|resume|auth-status|auth-login|auth-logout> <sha256>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary <diagnose|diagnose-serve> <account> <executable> <workspace|-> <sha256>\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary review\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary review-release\n  ai-daemon product-credentials claude-native <dir> <installation-hex> <witness-collection> <vault-collection> --reviewed-boundary release <review-token>\n  '-' is accepted only for auth operations; they always run in the private profile home. Open/resume require a workspace.\n  The product broker stays suspended. Run and release require fresh local terminal review; direct exit never releases the external fence.\n";

pub(super) enum NativeCli<'a>{
    List,
    Create(&'a str),
    ForgetUnregistered(&'a str),
    RevokeLocal{account:&'a str,epoch:u64,reconcile:bool},
    Preview{account:&'a str,executable:&'a std::path::Path,workspace:&'a std::path::Path,mode:external::Mode},
    Run{account:&'a str,executable:&'a std::path::Path,workspace:&'a std::path::Path,
        mode:external::Mode,hash:&'a str,serve:bool},
    Diagnose{account:&'a str,executable:&'a std::path::Path,workspace:&'a std::path::Path,hash:&'a str,publish:bool},
    Review,
    ReviewRelease,
    Release(&'a str),
}
impl<'a> NativeCli<'a>{
    pub(super) fn parse(args:&'a [std::ffi::OsString])->Option<Self>{
        let digest=|raw:&'a std::ffi::OsStr|raw.to_str().filter(|s|s.len()==64&&
            s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)));
        match args{
            [op] if op=="list"=>Some(Self::List),
            [op,id] if op=="create"||op=="forget-unregistered"=>{
                let id=id.to_str()?;
                ai_provider_gateway::AccountId::parse(id).ok()?;
                // Canonical account IDs must also be accepted by F01.
                ai_domain::JobId::parse(id).ok()?;
                if !valid_profile_component(id){return None;}
                if op=="create"{Some(Self::Create(id))}else{Some(Self::ForgetUnregistered(id))}
            }
            [op,id,epoch] if op=="revoke-local"||op=="reconcile-local-revoke"=>{
                let account=id.to_str()?;
                ai_provider_gateway::AccountId::parse(account).ok()?;
                ai_domain::JobId::parse(account).ok()?;
                if epoch!="1"{return None;}
                Some(Self::RevokeLocal{account,epoch:1,reconcile:op=="reconcile-local-revoke"})
            }
            [op] if op=="review"=>Some(Self::Review),
            [op] if op=="review-release"=>Some(Self::ReviewRelease),
            [op,token] if op=="release"=>Some(Self::Release(digest(token)?)),
            [op,account,executable,workspace,hash] if op=="diagnose"||op=="diagnose-serve"=>{
                let account=account.to_str()?;
                ai_provider_gateway::AccountId::parse(account).ok()?;
                let executable=std::path::Path::new(executable);
                let workspace=std::path::Path::new(workspace);
                if !executable.is_absolute()||!valid_native_scope(workspace,external::Mode::AuthStatus){return None;}
                Some(Self::Diagnose{account,executable,workspace,hash:digest(hash)?,publish:op=="diagnose-serve"})
            }
            [op,account,executable,workspace,mode] if op=="preview"=>{
                let account=account.to_str()?;
                ai_provider_gateway::AccountId::parse(account).ok()?;
                let executable=std::path::Path::new(executable);
                let workspace=std::path::Path::new(workspace);
                let mode=external::Mode::parse(mode.to_str()?)?;
                if !executable.is_absolute()||!valid_native_scope(workspace,mode){return None;}
                Some(Self::Preview{account,executable,workspace,mode})
            }
            [op,account,executable,workspace,mode,hash] if op=="run"||op=="run-serve"=>{
                let account=account.to_str()?;
                ai_provider_gateway::AccountId::parse(account).ok()?;
                let executable=std::path::Path::new(executable);
                let workspace=std::path::Path::new(workspace);
                let mode=external::Mode::parse(mode.to_str()?)?;
                if !executable.is_absolute()||!valid_native_scope(workspace,mode){return None;}
                Some(Self::Run{account,executable,workspace,mode,hash:digest(hash)?,serve:op=="run-serve"})
            }
            _=>None,
        }
    }
}
/// '-' denotes absence of workspace only for fixed account operations.
fn valid_native_scope(workspace:&std::path::Path,mode:external::Mode)->bool{
    workspace.is_absolute()||(mode.account_only()&&workspace==std::path::Path::new("-"))
}
fn valid_profile_component(id:&str)->bool{
    let mut parts=std::path::Path::new(id).components();
    matches!(parts.next(),Some(std::path::Component::Normal(_)))&&parts.next().is_none()
}
/// Transfer only a clean suspended startup owner for native maintenance.
/// This does not enable provider dispatch or bypass recovery.
impl ProductCredentials{
    fn into_shared_native_maintenance(self)->Result<SharedProductCredentials,Self>{
        let summary=self.summary();
        if summary.recovery_required||summary.available||summary.dispatch_held!=Some(false){return Err(self);}
        let Self{state,instance,installation,witness_collection}=self;
        match state{
            Started::Suspended(broker)=>Ok(SharedProductCredentials{instance,installation,witness_collection,credentials:std::sync::Arc::new(tokio::sync::Mutex::new(broker))}),
            state@Started::Recovery(_)=>Err(Self{state,instance,installation,witness_collection}),
        }
    }
}
pub(super) async fn run_native_cli(mut owner:ProductCredentials,action:NativeCli<'_>,terminal:&mut Terminal)
    ->Result<(),std::io::Error>{
    let denied=||std::io::Error::other("Claude native product operation refused; inspect any retained external fence before retrying");
    owner.require_external_idle().await?;
    let mut owner=owner.into_shared_native_maintenance().map_err(|_|denied())?;
    let result=async {
    match action{
        NativeCli::List=>{
            for row in owner.native_claude_profiles().await.map_err(|_|denied())?{
                println!("account={} paths_available={} authorization=unverified",
                    row.account.account.as_str().escape_default(),row.paths_available);
            }
        }
        NativeCli::Create(account)=>{
            owner.create_native_claude_profile(account,terminal).await.map_err(|_|denied())?;
            println!("profile_created=true authorization=unverified canonical_registration=false");
        }
        NativeCli::ForgetUnregistered(account)=>{
            owner.forget_unregistered_claude_profile(account,terminal).await.map_err(|_|denied())?;
            println!("profile_removed=true native_files_deleted=false provider_logout=false");
        }
        NativeCli::RevokeLocal{account,epoch,reconcile}=>{
            let key=ProviderAccountKey{id:account.into(),epoch};
            owner.revoke_suspended_claude(&key,terminal,reconcile).await.map_err(|_|denied())?;
            println!("local_revoked=true broker_suspended=true provider_logout=false reconciled={reconcile}");
        }
        NativeCli::Preview{account,executable,workspace,mode}=>{
            let hash=owner.preview_external_claude(account,executable,workspace,mode).await.map_err(|_|denied())?;
            println!("external_only=true executed=false authorization=unverified sha256={hash}");
        }
        NativeCli::Run{account,executable,workspace,mode,hash,serve}=>{
            let inventory=if serve{Some(owner.bind_inventory().map_err(|_|denied())?)}else{None};
            if inventory.is_some(){println!("credential_inventory_ready=true provider_login_verified=false");}
            let end=owner.run_external_claude(account,executable,workspace,mode,hash,terminal,inventory.as_ref())
                .await.map_err(|_|denied())?;
            let exit=end.direct.map_err(|_|denied())?;
            println!("native_mode={:?} direct_exit_code={:?} external_fence=true process_tree_release=unverified authorization=unverified",
                exit.mode,exit.code);
            if !exit.completed()||end.broker_fault.is_some()||end.suspension_fault.is_some()||end.inventory_fault{return Err(denied());}
        }
        NativeCli::Diagnose{account,executable,workspace,hash,publish}=>{
            let result=owner.diagnose_external_claude(account,executable,workspace,hash,terminal)
                .await.map_err(|_|denied())?;
            if result.broker_fault.is_some()||result.suspension_fault.is_some(){return Err(denied());}
            let report=result.current(account,workspace,hash).ok_or_else(denied)?;
            println!("account={} reported_login={:?} reported_plan={:?} identity_present={} expiry_present={} authorization=unverified external_fence=true process_tree_release=unverified",
                account.escape_default(),report.login,report.plan,report.identity_present,report.expiry_present);
            if publish{
                let inventory=owner.bind_inventory().map_err(|_|denied())?;
                println!("claude_diagnostic_inventory_ready=true");
                owner.serve_external_diagnostic(result,&inventory).await.map_err(|_|denied())?;
            }
        }
        NativeCli::Review=>{
            let review=owner.review_external_claude().await.map_err(|_|denied())?;
            println!("external_fence=true process_tree_release=unverified review_token={}",review.token);
        }
        NativeCli::ReviewRelease=>{
            let review=owner.review_external_claude().await.map_err(|_|denied())?;
            println!("external_fence=true process_tree_release=unverified review_token={}",review.token);
            // The same reviewed release operation still requires fresh
            // human process-absence confirmation on the controlling TTY.
            owner.release_external_claude(&review,terminal).await.map_err(|_|denied())?;
            println!("external_fence_released=true operator_confirmed=true process_tree_release=unverified");
        }
        NativeCli::Release(token)=>{
            owner.release_external_claude(&ExternalReview{token:token.into()},terminal).await.map_err(|_|denied())?;
            println!("external_fence_released=true operator_confirmed=true process_tree_release=unverified");
        }
    }
    Ok(())
    }.await;
    // No implicit enable or managed activation on return, including errors.
    let suspended=owner.suspend().await.map_err(|_|denied());
    result.and(suspended)
}

type Store=LeasedStore<LinuxStore>;
type Hosted<L,V,A,U>=pinned::HostedPinnedService<L,V,A,U,Store>;
type Registered<L,V,A,U>=pinned::RegisteredPinnedService<L,V,A,U,Store>;
type Revoker<U>=Revocation<SessionClock,U>;

/// Keep the revoker paired with the exact native host returned from open;
/// a caller cannot accidentally stop the physical UI of another account.
pub struct ProductClaude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>{
    host:Hosted<L,V,A,U>,
    revocation:Revoker<U>,
    ended:bool,
    feed_issued:bool,
    ui_revoked:bool,
    switch_blocked:bool,
    account_revocation_attempted:bool,
}
/// One-use, same-product handoff after proven native release. This is
/// not a login grant, a credential transfer or permission to resume text.
/// Keeping these references also prevents exclusive broker reclamation
/// while the handoff is pending.
pub struct ReleasedClaude{
    instance:std::sync::Arc<ai_persistence::Instance>,
    credentials:crate::claude_service::SharedCredentials<Store>,
    previous_session:SessionId,
    previous_account:String,
    previous_conversation:ai_domain::ConversationId,
}
impl ReleasedClaude{
    pub fn previous_session(&self)->&SessionId{&self.previous_session}
    pub fn previous_account(&self)->&str{&self.previous_account}
    pub fn previous_conversation(&self)->&ai_domain::ConversationId{&self.previous_conversation}
    fn permits(&self,owner:&SharedProductCredentials,account:&ProviderAccountKey,session:&SessionId)->bool{
        std::sync::Arc::ptr_eq(&self.instance,&owner.instance)
            &&std::sync::Arc::ptr_eq(&self.credentials,&owner.credentials)
            &&account.epoch==1&&account.id!=self.previous_account
            &&session!=&self.previous_session
    }
}
/// Refusal retains the original owner. If the underlying close refuses,
/// preserve the exact registered service and revoker for reconciliation.
pub enum ClaudeReleaseError<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>{
    Retained{owner:ProductClaude<L,V,A,U>,error:claude_runtime::Error},
    Close{owner:Registered<L,V,A,U>,revocation:Revoker<U>},
}
#[derive(Debug)]
pub struct ClaudeEnd{
    pub service:Result<(),claude_runtime::RunFailure>,
    pub broker_fault:Option<Error>,
    /// Independent result of the emergency shared-broker fence.
    pub suspension_fault:Option<Error>,
    pub revocation_fault:Option<claude_service_error::BrokerError>,
    pub inventory_fault:bool,
    pub quiescent:bool,
}
#[derive(Debug)]
pub struct IdleAccountFailure{
    pub error:crate::claude_accounts::Error,
    pub product_fault:Option<Error>,
    pub suspension_fault:Option<Error>,
}
/// Compatibility name for existing idle revocation callers.
pub type IdleRevokeFailure=IdleAccountFailure;
impl IdleAccountFailure{
    fn new(error:crate::claude_accounts::Error)->Self{Self{error,product_fault:None,suspension_fault:None}}
    fn review()->Self{Self::new(crate::claude_accounts::Error::Review)}
}
/// Result of an explicitly unmanaged foreground invocation. A successful
/// direct exit is not login, authorization or process-tree release.
#[derive(Debug)]
pub struct ExternalClaudeEnd{
    pub direct:Result<external::DirectExit,external::RunError>,
    pub broker_fault:Option<Error>,
    pub suspension_fault:Option<Error>,
    pub inventory_fault:bool,
}
#[derive(Debug)]
pub struct ExternalClaudeDiagnostic{
    account:String,
    executable_sha256:String,
    workspace:std::path::PathBuf,
    report:Result<external::DiagnosticExit,external::RunError>,
    pub broker_fault:Option<Error>,
    pub suspension_fault:Option<Error>,
    sampled:std::time::Instant,
}
impl ExternalClaudeDiagnostic{
    /// Redacted diagnostics are valid only for the exact selection and a
    /// short local lifetime. Never convert this into native authorization.
    pub fn current(&self,account:&str,workspace:&std::path::Path,hash:&str)
        ->Option<ai_provider_gateway::claude::manual::native::status::Report>{
        if self.account!=account||self.workspace!=workspace||self.executable_sha256!=hash||self.broker_fault.is_some()
            ||self.suspension_fault.is_some()||self.sampled.elapsed()>=std::time::Duration::from_secs(30){
            return None;
        }
        self.report.as_ref().ok().map(|exit|exit.report)
    }
    pub fn fault(&self)->Option<&external::RunError>{self.report.as_ref().err()}
}
#[derive(Debug)]
pub enum ExternalClaudeError{
    Denied,
    Product(Error),
    Catalog(catalog::Error),
    Run(external::RunError),
    Profile(std::io::Error),
}
/// Metadata-only page from the already initialized native catalogue.
/// This reads no credentials and never creates the native lock or
/// registers an account in F01/F18. Busy/recovery/unknown is not empty.
pub(super) async fn native_profile_page(db:&ai_persistence::Instance,uid:u32,after:&str)
    ->Result<(Vec<ai_ipc::product_credentials::ClaudeProfile>,bool),ExternalClaudeError>{
    use ai_ipc::product_credentials as wire;
    use ai_provider_gateway::claude::manual::native::Error as NativeError;
    let owner=db.local_owner_id(uid).await.map_err(|e|ExternalClaudeError::Product(Error::Store(e)))?
        .ok_or(ExternalClaudeError::Denied)?;
    let journal=Journal::open_existing(db.instance_directory()).map_err(|_|ExternalClaudeError::Denied)?;
    let catalog=Catalog::open(journal,owner).map_err(ExternalClaudeError::Catalog)?;
    let original=catalog.status().map_err(ExternalClaudeError::Catalog)?;
    let mut selected=original.iter().filter(|row|row.account.account.as_str()>after).collect::<Vec<_>>();
    selected.sort_by(|a,b|a.account.account.as_str().cmp(b.account.account.as_str()));
    let more=selected.len()>wire::PAGE_LIMIT as usize;
    let mut rows=Vec::new();
    for row in selected.into_iter().take(wire::PAGE_LIMIT as usize){
        let private_paths_ready=if row.paths_available{
            match catalog.check_private_profile(&row.account){
                Ok(())=>true,
                Err(catalog::Error::Path|catalog::Error::Io|
                    catalog::Error::Native(NativeError::Path|NativeError::Io))=>false,
                Err(e)=>return Err(ExternalClaudeError::Catalog(e)),
            }
        }else{false};
        rows.push(wire::ClaudeProfile{profile_id:row.account.account.as_str().into(),
            paths_available:row.paths_available,private_paths_ready});
    }
    // Do not publish a page after a catalogue or path availability change.
    if catalog.status().map_err(ExternalClaudeError::Catalog)?!=original{
        return Err(ExternalClaudeError::Denied);
    }
    Ok((rows,more))
}
/// Page the native catalogue while the already reviewed external fence
/// is retained. No second journal and no admission implied by path checks.
fn fenced_native_profile_page(recovery:&ExternalRecovery,after:&str)
    ->Result<(Vec<ai_ipc::product_credentials::ClaudeProfile>,bool),ExternalClaudeError>{
    let page=page_native_status(recovery.profile_status().map_err(ExternalClaudeError::Catalog)?,after);
    recovery.revalidate().map_err(ExternalClaudeError::Catalog)?;
    Ok(page)
}
fn page_native_status(rows:Vec<(ProfileStatus,bool)>,after:&str)
    ->(Vec<ai_ipc::product_credentials::ClaudeProfile>,bool){
    use ai_ipc::product_credentials as wire;
    let mut rows=rows.into_iter().filter(|(row,_)|row.account.account.as_str()>after).collect::<Vec<_>>();
    rows.sort_by(|(a,_),(b,_)|a.account.account.as_str().cmp(b.account.account.as_str()));
    let more=rows.len()>wire::PAGE_LIMIT as usize;
    let page=rows.into_iter().take(wire::PAGE_LIMIT as usize).map(|(row,private_paths_ready)|wire::ClaudeProfile{
        profile_id:row.account.account.as_str().into(),paths_available:row.paths_available,private_paths_ready,
    }).collect();
    (page,more)
}
fn switch_release_allowed(confirmed:bool,ended:bool,quiescent:bool,blocked:bool)->bool{
    confirmed&&ended&&quiescent&&!blocked
}
// Reuse the daemon's typed error rather than publishing raw terminal data.
mod claude_service_error{
    pub type BrokerError=crate::claude_service::Error;
}
impl SharedProductCredentials{
    async fn external_idle(&self)->Result<(),ExternalClaudeError>{
        if std::sync::Arc::strong_count(&self.credentials)!=1{return Err(ExternalClaudeError::Denied);}
        let mut broker=tokio::time::timeout(std::time::Duration::from_millis(250),self.credentials.lock())
            .await.map_err(|_|ExternalClaudeError::Denied)?;
        if broker.available()||broker.dispatch_held(){return Err(ExternalClaudeError::Denied);}
        broker.maintain_once(&super::SystemClock,0).await.map_err(|e|ExternalClaudeError::Product(Error::Host(e)))?;
        if broker.available()||broker.dispatch_held(){return Err(ExternalClaudeError::Denied);}
        Ok(())
    }
    async fn native_catalog_identity(&self)->Result<(u32,ai_domain::OwnerId,Journal),ExternalClaudeError>{
        self.external_idle().await?;
        // Exclude retained managed owners and handoffs before acquiring
        // the independent native journal. No second database or broker.
        if std::sync::Arc::strong_count(&self.credentials)!=1{
            return Err(ExternalClaudeError::Denied);
        }
        let uid=ai_ipc::linux::local_uid().map_err(|_|ExternalClaudeError::Denied)?;
        let owner=self.instance.local_owner_id(uid).await
            .map_err(|e|ExternalClaudeError::Product(Error::Store(e)))?
            .ok_or(ExternalClaudeError::Denied)?;
        let journal=Journal::open(self.instance.instance_directory())
            .map_err(|_|ExternalClaudeError::Denied)?;
        Ok((uid,owner,journal))
    }
    /// Read native profile metadata from the current product, not an
    /// independently reopened SQLite database. Never claim authentication.
    pub async fn native_claude_profiles(&mut self)->Result<Vec<ProfileStatus>,ExternalClaudeError>{
        let (_,owner,journal)=self.native_catalog_identity().await?;
        Catalog::open(journal,owner).and_then(|catalog|catalog.status())
            .map_err(ExternalClaudeError::Catalog)
    }
    /// Only a new/unregistered slot can be created or forgotten via
    /// native maintenance. Existing F01 epochs, including revoked ones,
    /// require the registered-account lifecycle, never profile deletion.
    async fn require_unregistered_slot(&self,uid:u32,account:&str)->Result<(),ExternalClaudeError>{
        if !valid_profile_component(account)||ai_domain::JobId::parse(account).is_err(){
            return Err(ExternalClaudeError::Denied);
        }
        let key=ProviderAccountKey{id:account.into(),epoch:1};
        if self.instance.provider_account(uid,&key).await
            .map_err(|e|ExternalClaudeError::Product(Error::Store(e)))?.is_some(){
            return Err(ExternalClaudeError::Denied);
        }
        Ok(())
    }
    /// Provision an isolated empty profile using the same metadata helper
    /// as offline maintenance. Hold the original F01 and catalog leases
    /// across review; no second SQLite open, authentication or dispatch.
    pub async fn create_native_claude_profile(&mut self,account:&str,terminal:&mut Terminal)
        ->Result<(),ExternalClaudeError>{
        use ai_provider_gateway::{AccountId,AccountKey,ProviderId};
        let (uid,owner,journal)=self.native_catalog_identity().await?;
        self.require_unregistered_slot(uid,account).await?;
        let key=AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude")
            .map_err(|_|ExternalClaudeError::Denied)?,account:AccountId::parse(account)
            .map_err(|_|ExternalClaudeError::Denied)?};
        let mut catalog=Catalog::open(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        if catalog.accounts().map_err(ExternalClaudeError::Catalog)?.contains(&key){return Err(ExternalClaudeError::Denied);}
        let description=format!("Create a new empty isolated Claude profile {:?} under {:?}. No authentication or registration with F01. Existing directories are never adopted or overwritten.",
            account,self.instance.instance_directory());
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await
            .map_err(|_|ExternalClaudeError::Denied)?{return Err(ExternalClaudeError::Denied);}
        self.external_idle().await?;
        self.require_unregistered_slot(uid,account).await?;
        crate::claude_profile_provision::provision(self.instance.instance_directory(),&mut catalog,key)
            .map_err(ExternalClaudeError::Profile)
    }
    /// Forget only a never-registered native slot. Retire its path through
    /// the existing catalog; never delete files or claim provider logout.
    pub async fn forget_unregistered_claude_profile(&mut self,account:&str,terminal:&mut Terminal)
        ->Result<(),ExternalClaudeError>{
        use ai_provider_gateway::{AccountId,AccountKey,ProviderId};
        let (uid,owner,journal)=self.native_catalog_identity().await?;
        self.require_unregistered_slot(uid,account).await?;
        let key=AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude")
            .map_err(|_|ExternalClaudeError::Denied)?,account:AccountId::parse(account)
            .map_err(|_|ExternalClaudeError::Denied)?};
        let mut catalog=Catalog::open(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        if !catalog.accounts().map_err(ExternalClaudeError::Catalog)?.contains(&key){return Err(ExternalClaudeError::Denied);}
        let description=format!("Forget unregistered Claude profile {:?}. Native files are preserved; this does not log out or revoke an account.",account);
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await
            .map_err(|_|ExternalClaudeError::Denied)?{return Err(ExternalClaudeError::Denied);}
        self.external_idle().await?;
        self.require_unregistered_slot(uid,account).await?;
        catalog.remove(&key).map_err(ExternalClaudeError::Catalog)
    }
    /// Same preview used by #30: no spawn, fence publication, or login.
    pub async fn preview_external_claude(&mut self,account:&str,executable:&std::path::Path,
        workspace:&std::path::Path,mode:external::Mode)->Result<String,ExternalClaudeError>{
        let prepared=self.select_external_claude(account,executable,workspace,mode).await?;
        Ok(prepared.sha256_hex())
    }
    /// Single preparation path for preview, interactive CLI and JSON status.
    async fn select_external_claude(
        &mut self,account:&str,executable:&std::path::Path,workspace:&std::path::Path,
        mode:external::Mode,
    )->Result<external::PreparedRun,ExternalClaudeError>{
        use ai_provider_gateway::{AccountId,AccountKey,ProviderId};
        let (_,owner,journal)=self.native_catalog_identity().await?;
        let key=AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude")
            .map_err(|_|ExternalClaudeError::Denied)?,account:AccountId::parse(account)
            .map_err(|_|ExternalClaudeError::Denied)?};
        if !valid_native_scope(workspace,mode){return Err(ExternalClaudeError::Denied);}
        let workspace=if workspace==std::path::Path::new("-"){None}else{
            Some(ai_ipc::linux::checked_directory(workspace).map_err(|_|ExternalClaudeError::Denied)?)
        };
        let catalog=Catalog::open(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        let executable=std::fs::canonicalize(executable).map_err(|_|ExternalClaudeError::Denied)?;
        external::PreparedRun::new_scoped(catalog,key,&executable,workspace.as_deref(),mode)
            .map_err(ExternalClaudeError::Run)
    }
    /// Retain the same catalog across human confirmation.
    #[allow(clippy::too_many_arguments)]
    async fn prepare_external_claude(
        &mut self,account:&str,executable:&std::path::Path,workspace:&std::path::Path,
        mode:external::Mode,confirmed_hash:&str,terminal:&mut Terminal,diagnostic:bool,
    )->Result<external::PreparedRun,ExternalClaudeError>{
        let prepared=self.select_external_claude(account,executable,workspace,mode).await?;
        if prepared.sha256_hex()!=confirmed_hash{return Err(ExternalClaudeError::Denied);}
        let action=if diagnostic{"auth status (JSON default, redacted diagnostic)".into()}else{format!("{mode:?}")};
        let description=format!("Run unmanaged official Claude CLI: {}, account {}, executable {:?}, requested workspace {:?}, effective cwd {:?}, SHA256 {}. Verify subscription and billing in Claude Code. The external fence requires separate process-absence review; this is not registered activation.",
            action,account.escape_default(),executable,workspace,prepared.cwd(),confirmed_hash);
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await
            .map_err(|_|ExternalClaudeError::Denied)?{
            return Err(ExternalClaudeError::Denied);
        }
        self.external_idle().await?;
        Ok(prepared)
    }
    /// Use the same reviewed external launcher as the offline CLI, with
    /// the product's instance and credential owner retained.
    #[allow(clippy::too_many_arguments)]
    pub async fn run_external_claude(
        &mut self,account:&str,executable:&std::path::Path,workspace:&std::path::Path,
        mode:external::Mode,confirmed_hash:&str,terminal:&mut Terminal,
        inventory:Option<&CredentialInventory>,
    )->Result<ExternalClaudeEnd,ExternalClaudeError>{
        if inventory.is_some_and(|reader|!std::sync::Arc::ptr_eq(&self.instance,&reader.instance)){
            return Err(ExternalClaudeError::Denied);
        }
        let prepared=self.prepare_external_claude(account,executable,workspace,mode,
            confirmed_hash,terminal,false).await?;
        let mut run=prepared.start(confirmed_hash).map_err(ExternalClaudeError::Run)?;
        let mut broker_fault=None;
        let mut suspension_fault=None;
        let mut inventory_fault=false;
        let mut ticks=tokio::time::interval(std::time::Duration::from_millis(100));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut next_maintenance=tokio::time::Instant::now();
        let direct=loop{
            match run.try_wait(){
                Ok(Some(exit))=>break Ok(exit),
                Err(e)=>break Err(e),
                Ok(None)=>{}
            }
            if broker_fault.is_none()&&tokio::time::Instant::now()>=next_maintenance{
                next_maintenance=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
                if let Err(e)=self.external_idle().await{
                    broker_fault=Some(match e{ExternalClaudeError::Product(error)=>error,_=>Error::Denied});
                    suspension_fault=self.suspend().await.err();
                }
            }
            if let Some(inventory)=inventory.filter(|_|broker_fault.is_none()){
                use ai_ipc::product_credentials as wire;
                let instance=&self.instance;
                let running=&run;
                let credentials=&self.credentials;
                let served=inventory.serve_with(move |uid,request|async move{
                    let idle=credentials.try_lock().is_ok_and(|broker|!broker.available()&&!broker.dispatch_held());
                    if !idle{return wire::Reply{version:wire::VERSION,sequence:request.sequence,
                        state:wire::State::Unavailable as i32,..Default::default()};}
                    if wire::validate_request(&request).ok()==Some(wire::Operation::ClaudeProfiles){
                        let mut reply=wire::Reply{version:wire::VERSION,sequence:request.sequence,
                            state:wire::State::Unavailable as i32,..Default::default()};
                        if ai_ipc::linux::local_uid().ok()!=Some(uid){return reply;}
                        if let Ok(status)=running.profile_status(){
                            let (rows,more)=page_native_status(status,&request.after_id);
                            reply.claude_profiles=rows;reply.more=more;
                            reply.state=wire::State::Suspended as i32;
                        }
                        return reply;
                    }
                    super::inventory_reply(instance,super::Summary{recovery_required:false,
                        available:false,dispatch_held:Some(false)},uid,request).await
                }).await;
                if served.is_err(){inventory_fault=true;}
            }
            ticks.tick().await;
        };
        // Keep the durable fence on all outcomes, including cancellation.
        // No release or local F01 mutation is inferred from direct exit.
        drop(run);
        if broker_fault.is_none(){
            if let Err(e)=self.external_idle().await{
                broker_fault=Some(match e{ExternalClaudeError::Product(error)=>error,_=>Error::Denied});
                suspension_fault=self.suspend().await.err();
            }
        }
        Ok(ExternalClaudeEnd{direct,broker_fault,suspension_fault,inventory_fault})
    }
    /// Explicit bounded official status diagnostic, sharing the native
    /// launch review and retaining the fence on every outcome.
    pub async fn diagnose_external_claude(&mut self,account:&str,executable:&std::path::Path,
        workspace:&std::path::Path,confirmed_hash:&str,terminal:&mut Terminal)
        ->Result<ExternalClaudeDiagnostic,ExternalClaudeError>{
        let prepared=self.prepare_external_claude(account,executable,workspace,external::Mode::AuthStatus,
            confirmed_hash,terminal,true).await?;
        let sampled=std::time::Instant::now();
        let mut broker_fault=None;
        let mut diagnostic=Box::pin(prepared.diagnose(confirmed_hash));
        let mut ticks=tokio::time::interval(std::time::Duration::from_secs(1));
        ticks.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let report=loop{
            tokio::select!{
                result=&mut diagnostic=>break result,
                _=ticks.tick()=>{
                    if let Err(e)=self.external_idle().await{
                        broker_fault=Some(match e{
                            ExternalClaudeError::Product(error)=>error,
                            _=>Error::Denied,
                        });
                        break Err(external::RunError::DiagnosticInterrupted);
                    }
                }
            }
        };
        // Drop the diagnostic (and its direct child kill-on-drop) before
        // emergency suspension; the durable external fence stays in place.
        drop(diagnostic);
        if broker_fault.is_none(){
            if let Err(e)=self.external_idle().await{
                broker_fault=Some(match e{ExternalClaudeError::Product(error)=>error,_=>Error::Denied});
            }
        }
        let suspension_fault=if broker_fault.is_some(){self.suspend().await.err()}else{None};
        Ok(ExternalClaudeDiagnostic{account:account.into(),executable_sha256:confirmed_hash.into(),
            workspace:workspace.to_owned(),report,broker_fault,suspension_fault,sampled})
    }
    /// Publish only the already obtained diagnostic over the existing
    /// authenticated inventory transport. No request can trigger a CLI run.
    /// The sample is consumed, the exact native journal is held throughout,
    /// and the lifetime is never extended by reads or refreshes.
    pub async fn serve_external_diagnostic(&mut self,diagnostic:ExternalClaudeDiagnostic,
        inventory:&CredentialInventory)->Result<(),ExternalClaudeError>{
        use ai_ipc::product_credentials as wire;
        use ai_provider_gateway::claude::manual::native::status::{Login,Plan};
        if !std::sync::Arc::ptr_eq(&self.instance,&inventory.instance){return Err(ExternalClaudeError::Denied);}
        let report=diagnostic.current(&diagnostic.account,&diagnostic.workspace,&diagnostic.executable_sha256)
            .ok_or(ExternalClaudeError::Denied)?;
        let fence=&diagnostic.report.as_ref().map_err(|_|ExternalClaudeError::Denied)?.fence;
        let (_,owner,journal)=self.native_catalog_identity().await?;
        let recovery=ExternalRecovery::inspect(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        if recovery.review()!=fence{return Err(ExternalClaudeError::Denied);}
        let mut next=tokio::time::Instant::now();
        while diagnostic.sampled.elapsed()<std::time::Duration::from_secs(30){
            if tokio::time::Instant::now()>=next{
                self.external_idle().await?;
                recovery.revalidate().map_err(ExternalClaudeError::Catalog)?;
                next=tokio::time::Instant::now()+std::time::Duration::from_secs(1);
            }
            let instance=&self.instance;
            let diagnostic=&diagnostic;
            let recovery=&recovery;
            let credentials=&self.credentials;
            let served=inventory.serve_with(move |uid,request|async move{
                let idle=credentials.try_lock().is_ok_and(|broker|!broker.available()&&!broker.dispatch_held());
                if !idle {
                    return wire::Reply{version:wire::VERSION,sequence:request.sequence,
                        state:wire::State::Unavailable as i32,..Default::default()};
                }
                let operation=wire::validate_request(&request).ok();
                if operation==Some(wire::Operation::ClaudeProfiles){
                    let mut reply=wire::Reply{version:wire::VERSION,sequence:request.sequence,
                        state:wire::State::Unavailable as i32,..Default::default()};
                    if ai_ipc::linux::local_uid().ok()!=Some(uid){return reply;}
                    if let Ok((rows,more))=fenced_native_profile_page(recovery,&request.after_id){
                        reply.claude_profiles=rows;reply.more=more;
                        reply.state=wire::State::Suspended as i32;
                    }
                    return reply;
                }
                if operation!=Some(wire::Operation::ClaudeDiagnostic){

                    return super::inventory_reply(instance,super::Summary{recovery_required:false,
                        available:false,dispatch_held:Some(false)},uid,request).await;
                }
                let mut reply=wire::Reply{version:wire::VERSION,sequence:request.sequence,
                    state:wire::State::Unavailable as i32,..Default::default()};
                if ai_ipc::linux::local_uid().ok()!=Some(uid)||request.after_id!=diagnostic.account
                    ||recovery.revalidate().is_err(){return reply;}
                // Leave the transport timeout as a conservative delivery margin.
                let remaining=30_000u128.saturating_sub(diagnostic.sampled.elapsed().as_millis()).saturating_sub(100);
                if remaining==0{return reply;}
                let login=match report.login{
                    Login::SignedOut=>"signed_out",Login::ReportedClaudeAi=>"reported_claude_ai",
                    Login::OtherMethod=>"other_method",Login::Unknown=>"unknown",
                };
                let plan=match report.plan{
                    Plan::Free=>"free",Plan::Pro=>"pro",Plan::Max=>"max",Plan::Ultra=>"ultra",
                    Plan::Team=>"team",Plan::Enterprise=>"enterprise",Plan::Unknown=>"unknown",
                };
                reply.claude_diagnostic=Some(wire::ClaudeDiagnostic{profile_id:diagnostic.account.clone(),
                    login:login.into(),plan:plan.into(),identity_present:report.identity_present,
                    expiry_present:report.expiry_present,remaining_ms:remaining as u32});
                reply.state=wire::State::Suspended as i32;
                reply
            }).await.map_err(|_|ExternalClaudeError::Denied)?;
            if !served{tokio::time::sleep(std::time::Duration::from_millis(20)).await;}
        }
        // External fence intentionally remains; publication never releases it.
        Ok(())
    }
    /// Inspect the exact existing external fence after the child returns
    /// or the product restarts. A token is not physical release evidence.
    pub async fn review_external_claude(&mut self)->Result<ExternalReview,ExternalClaudeError>{
        let (_,owner,journal)=self.native_catalog_identity().await?;
        let recovery=ExternalRecovery::inspect(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        Ok(recovery.review().clone())
    }
    /// Explicit operator reconciliation only. Keep the same journal
    /// lease during confirmation and recheck the exact reviewed token.
    pub async fn release_external_claude(&mut self,review:&ExternalReview,terminal:&mut Terminal)
        ->Result<(),ExternalClaudeError>{
        let (_,owner,journal)=self.native_catalog_identity().await?;
        let recovery=ExternalRecovery::inspect(journal,owner).map_err(ExternalClaudeError::Catalog)?;
        if recovery.review()!=review{return Err(ExternalClaudeError::Denied);}
        let description="Release unmanaged Claude fence only after independently checking that all Claude processes and background sessions have exited. This is operator confirmation, not physical proof.";
        if !terminal.challenge(description,std::time::Duration::from_secs(20)).await
            .map_err(|_|ExternalClaudeError::Denied)?{
            return Err(ExternalClaudeError::Denied);
        }
        self.external_idle().await?;
        let _catalog=recovery.release(&review.token).map_err(ExternalClaudeError::Catalog)?;
        Ok(())
    }
    /// Same owner, same registered account and canonical session. A bind
    /// failure retains the original owner/revocation pair for cleanup.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_supervised_claude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        &self,request:pinned::NativeRequest,account:&ProviderAccountKey,session:&SessionId,
        clock:SessionClock,launcher:L,painter:V,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U,revision:u64,
    )->Result<ProductClaude<L,V,A,U>,pinned::HostedOpenError<Registered<L,V,A,U>,Revoker<U>>>{
        let (host,revocation)=self.open_claude(request,account,session,clock,launcher,painter,
            authority,observer,ui,revision).await?;
        Ok(ProductClaude{host,revocation,ended:false,feed_issued:false,ui_revoked:false,switch_blocked:false,account_revocation_attempted:false})
    }
    /// Register an independently reviewed native login with the already
    /// running product's sole F01/F18 owner. The catalog selection is
    /// reconstructed from this instance, never from another profile root.
    /// No official login flow is implemented here; CLI exit is not proof.
    pub async fn register_idle_claude<A:authorization::Authority>(
        &self,account:&str,session:&SessionId,scope:&ai_provider_gateway::Scope,
        authority:A,terminal:&mut Terminal,native_clock:impl FnMut()->u64,
    )->Result<ProviderAccountKey,IdleAccountFailure>{
        self.register_reviewed_claude(account,session,scope,authority,terminal,native_clock,false,false).await
    }
    /// Register/reconcile an independently verified native profile while
    /// the original F18 owner stays suspended. This cannot launch a model
    /// and never promotes a CLI diagnostic into identity evidence.
    #[allow(clippy::too_many_arguments)]
    pub async fn register_suspended_claude<A:authorization::Authority>(
        &mut self,account:&str,session:&SessionId,scope:&ai_provider_gateway::Scope,
        authority:A,terminal:&mut Terminal,native_clock:impl FnMut()->u64,reconcile:bool,
    )->Result<ProviderAccountKey,IdleAccountFailure>{
        self.external_idle().await.map_err(|_|IdleAccountFailure::review())?;
        self.register_reviewed_claude(account,session,scope,authority,terminal,native_clock,true,reconcile).await
    }
    #[allow(clippy::too_many_arguments)]
    async fn register_reviewed_claude<A:authorization::Authority>(
        &self,account:&str,session:&SessionId,scope:&ai_provider_gateway::Scope,
        authority:A,terminal:&mut Terminal,mut native_clock:impl FnMut()->u64,suspended:bool,reconcile:bool,
    )->Result<ProviderAccountKey,IdleAccountFailure>{
        use ai_provider_gateway::{AccountId,AccountKey,ProviderId};
        use ai_provider_gateway::claude::manual::{journal::Journal,native::catalog::Catalog};
        use crate::claude_accounts as accounts;
        let denied=IdleAccountFailure::review;
        if reconcile&&!suspended{return Err(denied());}
        let uid=ai_ipc::linux::local_uid().map_err(|_|denied())?;
        let owner=self.instance.local_owner_id(uid).await.map_err(|e|
            IdleAccountFailure::new(accounts::Error::Persistence(e)))?.ok_or_else(denied)?;
        if owner!=scope.owner{return Err(denied());}
        let key=AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude").map_err(|_|denied())?,
            account:AccountId::parse(account).map_err(|_|denied())?};
        let journal=Journal::open(self.instance.instance_directory()).map_err(|_|denied())?;
        let catalog=Catalog::open(journal,owner).map_err(|e|
            IdleAccountFailure::new(accounts::Error::Catalog(e)))?;
        let mut selection=catalog.select(&key,scope,authority,||Ok(native_clock())).map_err(|e|
            IdleAccountFailure::new(accounts::Error::Catalog(e)))?;
        let action=if reconcile{"Reconcile existing native registration for"}else{"Register independently reviewed"};
        let description=format!("{} Claude account {} for local conversation {} / session {}. Broker suspended: {}. This is not a launch or provider login.",
            action,account.escape_default(),scope.conversation.as_str().escape_default(),session.as_str().escape_default(),suspended);
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await.map_err(|_|denied())?{
            return Err(denied());
        }
        // No shared broker lock is held during the human confirmation.
        self.maintain_once().await.map_err(|e|IdleAccountFailure{
            error:accounts::Error::Review,product_fault:Some(e),suspension_fault:None})?;
        let mut broker=tokio::time::timeout(std::time::Duration::from_millis(250),self.credentials.lock())
            .await.map_err(|_|denied())?;
        if suspended&&(std::sync::Arc::strong_count(&self.credentials)!=1||broker.available()||broker.dispatch_held()){
            return Err(denied());
        }
        let result=if suspended{
            accounts::register_suspended(&self.instance,uid,session,&mut *broker,&mut selection,true,native_clock,reconcile).await
        }else{
            accounts::register(&self.instance,uid,session,&mut *broker,&mut selection,true,native_clock).await
        };
        let maintained=broker.maintain_once(&super::SystemClock,0).await;
        let wrong_state=broker.available()==suspended||broker.dispatch_held();
        drop(broker);
        let result=match(result,maintained,wrong_state){
            (Ok(_),Err(_),_)|(Ok(_),_,true)=>Err(accounts::Error::ReconciliationRequired),
            (result,_,_)=>result,
        };
        match result{
            Ok(key)=>Ok(key),
            Err(error)=>{
                let suspension_fault=if matches!(&error,accounts::Error::ReconciliationRequired){
                    self.suspend().await.err()
                }else{None};
                Err(IdleAccountFailure{error,product_fault:None,suspension_fault})
            }
        }
    }
    /// Revoke a registered idle Claude account using the existing native
    /// catalog lease and canonical revocation. No second SQLite instance,
    /// token inspection, logout or arbitrary account selection.
    pub async fn revoke_idle_claude(&self,account:&ProviderAccountKey,terminal:&mut Terminal)
        ->Result<(),IdleAccountFailure>{
        self.revoke_reviewed_claude(account,terminal,false,false).await
    }
    /// Offline local revocation or reconciliation of a previously fenced
    /// canonical account. The broker remains suspended throughout.
    pub async fn revoke_suspended_claude(&mut self,account:&ProviderAccountKey,terminal:&mut Terminal,reconcile:bool)
        ->Result<(),IdleAccountFailure>{
        self.external_idle().await.map_err(|_|IdleAccountFailure::review())?;
        self.revoke_reviewed_claude(account,terminal,true,reconcile).await
    }
    async fn revoke_reviewed_claude(&self,account:&ProviderAccountKey,terminal:&mut Terminal,suspended:bool,reconcile:bool)
        ->Result<(),IdleAccountFailure>{
        use ai_provider_gateway::claude::manual::{journal::Journal,native::catalog::Catalog};
        use crate::claude_accounts::{self as accounts,RevokeReview};
        let before=||IdleAccountFailure::review();
        if account.epoch!=1||(!suspended&&reconcile){return Err(before());}
        let uid=ai_ipc::linux::local_uid().map_err(|_|before())?;
        let owner=self.instance.local_owner_id(uid).await.map_err(|e|
            IdleAccountFailure::new(accounts::Error::Persistence(e)))?.ok_or_else(before)?;
        let journal=Journal::open(self.instance.instance_directory()).map_err(|_|before())?;
        let catalog=Catalog::open(journal,owner).map_err(|e|
            IdleAccountFailure::new(accounts::Error::Catalog(e)))?;
        let saved=self.instance.provider_account(uid,account).await.map_err(|e|
            IdleAccountFailure::new(accounts::Error::Persistence(e)))?.ok_or_else(before)?;
        if saved.provider!=ai_persistence::ProviderKind::Claude
            ||saved.billing!=ai_persistence::BillingKind::Subscription||saved.revoked_ms.is_some()!=reconcile
            ||!catalog.accounts().map_err(|e|IdleAccountFailure::new(accounts::Error::Catalog(e)))?
                .iter().any(|a|a.account.as_str()==account.id&&a.provider.as_str()=="claude"){
            return Err(before());
        }
        let observed_ms=accounts::storage_now().map_err(IdleAccountFailure::new)?;
        let expires_ms=observed_ms.checked_add(30_000).ok_or_else(before)?;
        let action=if reconcile{"Finish existing local revocation for"}else{"Revoke local authorization for"};
        let description=format!("{} idle Claude account {} epoch {}. This is not provider logout. No new account or native process is started.",
            action,account.id.escape_default(),account.epoch);
        if !terminal.challenge(&description,std::time::Duration::from_secs(20)).await.map_err(|_|before())?{
            return Err(before());
        }
        let mut bytes=[0u8;16];getrandom::fill(&mut bytes).map_err(|_|before())?;
        let evidence=ai_domain::EvidenceId::parse(&format!("claude-revoke-{:032x}",u128::from_le_bytes(bytes)))
            .map_err(|_|before())?;
        let review=RevokeReview{account:account.clone(),observed_ms,expires_ms,evidence,confirmed:true};
        self.maintain_once().await.map_err(|e|IdleAccountFailure{error:accounts::Error::Review,product_fault:Some(e),suspension_fault:None})?;
        let mut broker=tokio::time::timeout(std::time::Duration::from_millis(250),self.credentials.lock())
            .await.map_err(|_|before())?;
        if suspended&&(std::sync::Arc::strong_count(&self.credentials)!=1||broker.available()||broker.dispatch_held()){
            return Err(before());
        }
        let result=if suspended{
            accounts::revoke_suspended(&self.instance,uid,&catalog,&mut *broker,&review,
                ||accounts::storage_now().unwrap_or(u64::MAX),reconcile).await
        }else{
            accounts::revoke_idle(&self.instance,uid,&catalog,&mut *broker,&review,
                ||accounts::storage_now().unwrap_or(u64::MAX)).await
        };
        let maintained=broker.maintain_once(&super::SystemClock,0).await;
        drop(broker);
        let result=match(result,maintained){
            (Ok(()),Err(_))=>Err(accounts::Error::ReconciliationRequired),
            (result,_)=>result,
        };
        match result{
            Ok(())=>Ok(()),
            Err(error)=>{
                let suspension_fault=if matches!(&error,accounts::Error::ReconciliationRequired){
                    self.suspend().await.err()
                }else{None};
                Err(IdleAccountFailure{error,product_fault:None,suspension_fault})
            }
        }
    }
    /// Explicit second account selection after a released owner. Consume
    /// the handoff even on refusal; no automatic retry or prompt transfer.
    /// The normal registered open rechecks F01/F18 and native authority.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_next_claude<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi>(
        &self,released:ReleasedClaude,request:pinned::NativeRequest,account:&ProviderAccountKey,
        session:&SessionId,clock:SessionClock,launcher:L,painter:V,authority:A,
        observer:Box<dyn config_review::Observer>,ui:U,
    )->Result<ProductClaude<L,V,A,U>,pinned::HostedOpenError<Registered<L,V,A,U>,Revoker<U>>>{
        let denied=||pinned::HostedOpenError::Open(crate::claude_service::Error::Canonical(
            crate::claude_accounts::Error::Review));
        if !released.permits(self,account,session)||account.id!=request.session.account.as_str(){
            return Err(denied());
        }
        // Random lifetime revision; no reuse of the previous UI controls.
        let mut bytes=[0u8;8];
        getrandom::fill(&mut bytes).map_err(|_|denied())?;
        let revision=(u64::from_le_bytes(bytes)>>1).max(1);
        self.maintain_once().await.map_err(|_|denied())?;
        self.open_supervised_claude(request,account,session,clock,launcher,painter,
            authority,observer,ui,revision).await
    }
}
impl<L:AtomicLauncher,V:Painter,A:authorization::Authority,U:NativeUi> ProductClaude<L,V,A,U>{
    /// Issue one local observation publisher/receiver pair for this exact
    /// registered owner before the foreground loop starts. The trusted
    /// native reviewer retains the publisher; supervise consumes the feed.
    /// No account transfer, automated native read or external IPC.
    pub fn review_feed(&mut self)->Result<(claude_observations::ReviewPublisher,claude_observations::ReviewFeed),claude_runtime::Error>{
        if self.ended||self.feed_issued{return Err(claude_runtime::Error::Denied);}
        let pair=self.host.review_feed()?;
        self.feed_issued=true;
        Ok(pair)
    }
    /// Do not hold the broker mutex across the native terminal, observation
    /// or input lifetime. The registered service itself rechecks the exact
    /// F01/F18 account/session on each tick and physical gesture.
    pub async fn supervise(
        &mut self,owner:&SharedProductCredentials,inventory:Option<&CredentialInventory>,
        source:&mut impl claude_observations::Observer,terminal:&mut Terminal,stop:impl Future<Output=()>,
    )->Result<ClaudeEnd,Error>{
        if self.ended||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        self.ended=true;
        let mut broker_fault=None;
        let mut revocation_fault=None;
        let mut inventory_fault=false;
        let revoker=&self.revocation;
        let service=self.host.run_until_terminal_guarded(source,terminal,stop,
            async ||{
                if let Err(e)=owner.maintain_once().await{
                    broker_fault=Some(e);
                    return Err(claude_runtime::Error::Denied);
                }
                if let Some(inventory)=inventory{
                    if inventory.serve_shared_once(owner).await.is_err(){inventory_fault=true;}
                }
                Ok(())
            },||{
                revocation_fault=revoker.revoke().err().map(crate::claude_service::Error::Broker);
            }).await;
        self.ui_revoked=revocation_fault.is_none();
        // On failed supervision/cleanup, fence the same shared broker.
        // Do not infer native release from the broker fence.
        let failed=service.is_err()||broker_fault.is_some()||revocation_fault.is_some()||!self.host.quiescent();
        self.switch_blocked|=failed;
        let suspension_fault=if failed{owner.suspend().await.err()}else{None};
        Ok(ClaudeEnd{service,broker_fault,suspension_fault,revocation_fault,inventory_fault,quiescent:self.host.quiescent()})
    }
    /// Explicit shutdown of this owner, also before the supervisor starts.
    /// Revocation/stop/drain are independently attempted; a failed step
    /// leaves the original owner available to the caller for recovery.
    pub async fn stop_owned(&mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ClaudeEnd,Error>{
        if !confirmed||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        self.ended=true;
        let revocation_fault=self.revocation.revoke().err().map(crate::claude_service::Error::Broker);
        self.ui_revoked=revocation_fault.is_none();
        let cleanup=self.host.drain().await.err();
        let service=if cleanup.is_some(){Err(claude_runtime::RunFailure{cause:None,cleanup})}else{Ok(())};
        let failed=service.is_err()||revocation_fault.is_some()||!self.host.quiescent();
        self.switch_blocked|=failed;
        let suspension_fault=if failed{owner.suspend().await.err()}else{None};
        Ok(ClaudeEnd{service,broker_fault:None,suspension_fault,revocation_fault,inventory_fault:false,quiescent:self.host.quiescent()})
    }
    /// Explicit local account revocation, not provider-side logout. This
    /// uses the existing registered F01/F18 operation, then always drains.
    pub async fn revoke_owned_account(&mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ClaudeEnd,Error>{
        if !confirmed||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(Error::Denied);
        }
        if self.account_revocation_attempted{return Err(Error::Denied);}
        self.account_revocation_attempted=true;
        self.ended=true;
        let revocation_fault=self.revocation.revoke().err().map(crate::claude_service::Error::Broker);
        self.ui_revoked=revocation_fault.is_none();
        let cause=self.host.revoke_and_stop(true).await.err();
        let cleanup=self.host.drain().await.err();
        let service=if cause.is_some()||cleanup.is_some(){
            Err(claude_runtime::RunFailure{cause,cleanup})
        }else{Ok(())};
        let failed=service.is_err()||revocation_fault.is_some()||!self.host.quiescent();
        self.switch_blocked|=failed;
        let suspension_fault=if failed{owner.suspend().await.err()}else{None};
        Ok(ClaudeEnd{service,broker_fault:None,suspension_fault,revocation_fault,inventory_fault:false,quiescent:self.host.quiescent()})
    }
    /// Release the old owner before selecting a different account. No
    /// implicit cross-account native history or context reuse.
    pub async fn release_for_switch(mut self,owner:&SharedProductCredentials,confirmed:bool)
        ->Result<ReleasedClaude,ClaudeReleaseError<L,V,A,U>>{
        if !switch_release_allowed(confirmed,self.ended,self.host.quiescent(),self.switch_blocked)
            ||!self.host.same_product(&owner.instance,&owner.credentials){
            return Err(ClaudeReleaseError::Retained{owner:self,error:claude_runtime::Error::Denied});
        }
        if !self.ui_revoked{
            if let Err(e)=self.revocation.revoke(){
                return Err(ClaudeReleaseError::Retained{owner:self,
                    error:claude_runtime::Error::Service(crate::claude_service::Error::Broker(e))});
            }
            self.ui_revoked=true;
        }
        let (session,account,conversation)=self.host.registered_identity();
        let released=ReleasedClaude{instance:owner.instance.clone(),credentials:owner.credentials.clone(),
            previous_session:session.clone(),previous_account:account.into(),previous_conversation:conversation.clone()};
        let Self{host,revocation,..}=self;
        match host.close().await{
            Ok(())=>Ok(released),
            Err(owner)=>Err(ClaudeReleaseError::Close{owner,revocation}),
        }
    }
    /// The caller retains this owner even when shutdown failed. Physical
    /// reconciliation remains explicit and independent of account validity.
    pub fn recover(&mut self)->Result<(),claude_runtime::Error>{
        if !self.ended{return Err(claude_runtime::Error::Denied);}
        self.host.recover()
    }
    /// Release only through the existing quiescence check; on failure the
    /// caller receives the original native owner and paired revocation.
    pub async fn close(mut self)->Result<(),(Registered<L,V,A,U>,Revoker<U>)>{
        // Even callers which bypass supervise must retire the local UI
        // principal before releasing the underlying registered owner.
        if !self.ui_revoked&&self.revocation.revoke().is_err(){
            let Self{host,revocation,..}=self;
            let mut owner=host.into_owner();
            let _=owner.stop_admission();
            return Err((owner,revocation));
        }
        self.ui_revoked=true;
        // A close request before supervision must still close admission.
        // Never silently release a live worker or pretend drain occurred.
        if !self.host.stopping()&&self.host.stop_admission().is_err(){
            let Self{host,revocation,..}=self;
            return Err((host.into_owner(),revocation));
        }
        let Self{host,revocation,..}=self;
        match host.close().await{
            Ok(())=>Ok(()),Err(owner)=>Err((owner,revocation)),
        }
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn native_profile_commands_require_exact_id_and_arity(){
        use std::ffi::OsString;
        for op in ["create","forget-unregistered"]{
            let args:Vec<OsString>=[op,"profile-one"].into_iter().map(OsString::from).collect();
            assert!(NativeCli::parse(&args).is_some());
            for bad in ["..","/tmp/profile","a/b",""]{
                let args:Vec<OsString>=[op,bad].into_iter().map(OsString::from).collect();
                assert!(NativeCli::parse(&args).is_none());
            }
            assert!(NativeCli::parse(&[op.into(),"profile-one".into(),"extra".into()]).is_none());
        }
    }
    #[test]
    fn local_revocation_cli_requires_exact_epoch_and_operation(){
        use std::ffi::OsString;
        for (op,reconcile) in [("revoke-local",false),("reconcile-local-revoke",true)]{
            let mut args:Vec<OsString>=[op,"profile-one","1"].into_iter().map(OsString::from).collect();
            assert!(matches!(NativeCli::parse(&args),Some(NativeCli::RevokeLocal{epoch:1,reconcile:r,..}) if r==reconcile));
            args[2]="2".into();assert!(NativeCli::parse(&args).is_none());
            args[2]="0".into();assert!(NativeCli::parse(&args).is_none());
            args.pop();assert!(NativeCli::parse(&args).is_none());
        }
    }
    #[test]
    fn account_operations_accept_absent_scope_but_chat_does_not(){
        use std::ffi::OsString;
        let hash="a".repeat(64);
        for mode in ["auth-status","auth-login","auth-logout","open","resume"]{
            let args:Vec<OsString>=["run","account","/bin/claude","-",mode,hash.as_str()]
                .into_iter().map(OsString::from).collect();
            assert_eq!(NativeCli::parse(&args).is_some(),mode.starts_with("auth-"));
            let args:Vec<OsString>=["preview","account","/bin/claude","-",mode]
                .into_iter().map(OsString::from).collect();
            assert_eq!(NativeCli::parse(&args).is_some(),mode.starts_with("auth-"));
        }
        let args:Vec<OsString>=["diagnose-serve","account","/bin/claude","-",hash.as_str()]
            .into_iter().map(OsString::from).collect();
        assert!(NativeCli::parse(&args).is_some());
        let mut bad=args;
        bad[3]="relative".into();
        assert!(NativeCli::parse(&bad).is_none());
    }
    #[test]
    fn native_product_cli_requires_exact_mode_and_hash(){
        use std::ffi::OsString;
        let hash="a".repeat(64);
        let mut args:Vec<OsString>=["run","account","/bin/claude","/workspace","auth-login",hash.as_str()]
            .into_iter().map(OsString::from).collect();
        assert!(matches!(NativeCli::parse(&args),Some(NativeCli::Run{mode:external::Mode::AuthLogin,..})));
        args[0]="run-serve".into();
        assert!(matches!(NativeCli::parse(&args),Some(NativeCli::Run{serve:true,..})));
        args[4]="auth-login --console".into();
        assert!(NativeCli::parse(&args).is_none());
        args[4]="auth-status".into();args[5]="short".into();
        assert!(NativeCli::parse(&args).is_none());
        assert!(NativeCli::parse(&["release".into()]).is_none());
        assert!(matches!(NativeCli::parse(&["review".into()]),Some(NativeCli::Review)));
        assert!(matches!(NativeCli::parse(&["review-release".into()]),Some(NativeCli::ReviewRelease)));
        assert!(NativeCli::parse(&["review-release".into(),"extra".into()]).is_none());
        let diagnose:Vec<OsString>=["diagnose","account","/bin/claude","/workspace",hash.as_str()]
            .into_iter().map(OsString::from).collect();
        assert!(matches!(NativeCli::parse(&diagnose),Some(NativeCli::Diagnose{publish:false,..})));
        let mut publish=diagnose.clone();
        publish[0]="diagnose-serve".into();
        assert!(matches!(NativeCli::parse(&publish),Some(NativeCli::Diagnose{publish:true,..})));
        let mut invalid=diagnose;
        invalid[4]="short".into();
        assert!(NativeCli::parse(&invalid).is_none());
    }
    #[test]
    fn native_diagnostic_is_redacted_and_selection_bound(){
        use ai_provider_gateway::claude::manual::native::status::{Login,Plan,Report};
        use std::{path::Path,time::{Duration,Instant}};
        let workspace=Path::new("/workspace");
        let report=Report{login:Login::ReportedClaudeAi,plan:Plan::Max,identity_present:true,expiry_present:false};
        let mut sample=ExternalClaudeDiagnostic{account:"one".into(),executable_sha256:"hash".into(),
            workspace:workspace.into(),report:Ok(external::DiagnosticExit{report,fence:ExternalReview{token:"test".into()}}),broker_fault:None,suspension_fault:None,
            sampled:Instant::now()};
        assert_eq!(sample.current("one",workspace,"hash"),Some(report));
        assert!(sample.current("two",workspace,"hash").is_none());
        assert!(sample.current("one",Path::new("/other"),"hash").is_none());
        assert!(sample.current("one",workspace,"different").is_none());
        sample.sampled=Instant::now()-Duration::from_secs(31);
        assert!(sample.current("one",workspace,"hash").is_none());
    }
    #[test]
    fn switching_requires_clean_explicit_release(){
        assert!(switch_release_allowed(true,true,true,false));
        assert!(!switch_release_allowed(false,true,true,false));
        assert!(!switch_release_allowed(true,false,true,false));
        assert!(!switch_release_allowed(true,true,false,false));
        assert!(!switch_release_allowed(true,true,true,true));
    }
}
