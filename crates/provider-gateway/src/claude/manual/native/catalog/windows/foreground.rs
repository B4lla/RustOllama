//! Local human-operated Claude CLI. No product admission, model input,
//! API-key fallback or managed dispatch. Reconciles the #24 fixed native
//! route with the #30 catalogue, journal, installation pins and Job owner.
use super::{acl,installation::Installation,maintenance::{prompt_exact,volume_identity},principal::Principal,Error};
use super::super::{self as catalog, Catalog, Journal, ExternalReview, fixed_fence, canonical, overlap, within, ProfileStatus};
use crate::{AccountKey,AccountId,ProviderId};
use crate::claude::manual::{native::{binary_sha256,status},windows_atomic::TrackedJob,os_identity::{self,ProcessState}};
use sha2::{Digest,Sha256};
use std::{ffi::OsString,io::{self,IsTerminal},path::{Path,PathBuf},process::{Command,ExitStatus},time::{Duration,Instant}};
use winsafe::{self as w,co,prelude::*};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Mode{Open,ResumePicker,AuthStatus,AuthLogin,AuthLogout,AuthDiagnostic}
impl Mode{
    /// Fixed official CLI arguments. No arbitrary flags, prompts, token,
    /// email address, console billing switch or headless SDK invocation.
    /// The authentication actions are explicitly human-operated in the
    /// separate external console, not an embedded login flow.
    pub fn args(self)->&'static [&'static str]{
        match self{
            Self::Open=>&[],
            Self::ResumePicker=>&["--resume"],
            Self::AuthStatus=>&["auth","status","--text"],
            // Official CLI emits JSON by default; no undocumented format flag.
            Self::AuthDiagnostic=>&["auth","status"],
            Self::AuthLogin=>&["auth","login"],
            Self::AuthLogout=>&["auth","logout"],
        }
    }
    /// Authentication is account-scoped, not a project command.
    pub fn requires_workspace(self)->bool{matches!(self,Self::Open|Self::ResumePicker)}
    fn working_directory<'a>(self,home:&'a Path,workspace:Option<&'a Path>)->Result<&'a Path,Error>{
        if self.requires_workspace(){workspace.ok_or(Error::Path)}else{Ok(home)}
    }
    fn review_tag(self)->u8{
        match self{Self::Open=>0,Self::ResumePicker=>1,
            Self::AuthStatus=>2,Self::AuthLogin=>3,Self::AuthLogout=>4,Self::AuthDiagnostic=>6}
    }
}
#[derive(Clone,PartialEq,Eq)]
pub struct Runtime{
    pub system_root:PathBuf,
    pub git_bash:Option<PathBuf>,
}
/// Exact selected profile, native executable, cwd and bounded environment.
/// Contains private local metadata only; not a credential or grant.
#[derive(Clone,PartialEq,Eq)]
pub struct Review{
    account:AccountKey,exe:PathBuf,workspace:Option<PathBuf>,cwd:PathBuf,mode:Mode,runtime:Runtime,
    env:Vec<(&'static str,OsString)>,sha256:[u8;32],token:String,
    root:PathBuf,catalog_stamp:Option<[u8;32]>,idle_stamp:Option<[u8;32]>,
}
impl Review{
    pub fn account(&self)->&AccountKey{&self.account}
    pub fn executable(&self)->&Path{&self.exe}
    pub fn workspace(&self)->Option<&Path>{self.workspace.as_deref()}
    pub fn working_directory(&self)->&Path{&self.cwd}
    pub fn mode(&self)->Mode{self.mode}
    pub fn args(&self)->&'static [&'static str]{self.mode.args()}
    pub fn runtime(&self)->&Runtime{&self.runtime}
    pub fn token(&self)->&str{&self.token}
    pub fn executable_sha256(&self)->[u8;32]{self.sha256}
    pub(super) fn root(&self)->&Path{&self.root}
    pub fn catalog_stamp(&self)->Option<[u8;32]>{self.catalog_stamp}
    pub fn environment(&self)->&[(&'static str,OsString)]{&self.env}
    fn command(&self)->Command{
        let mut command=Command::new(&self.exe);
        command.current_dir(&self.cwd).env_clear();
        for (key,value) in &self.env{command.env(key,value);}
        command.args(self.args());
        command
    }
}

fn token(review:&Review)->Result<String,Error>{
    // Length-prefixed values avoid delimiter ambiguity. Exact environment
    // and scope are bound in addition to the executable bytes.
    fn field(h:&mut Sha256,value:&str){
        h.update((value.len() as u64).to_le_bytes());h.update(value.as_bytes());
    }
    let mut h=Sha256::new();h.update(b"rustollama-claude-windows-external-v4");
    field(&mut h,review.account.owner.as_str());field(&mut h,review.account.account.as_str());
    for path in [&review.root,&review.exe,&review.cwd]{
        field(&mut h,path.to_str().ok_or(Error::Path)?);
    }
    match &review.workspace{
        Some(path)=>{h.update([1]);field(&mut h,path.to_str().ok_or(Error::Path)?);}
        None=>h.update([0]),
    }
    h.update([review.mode.review_tag()]);
    h.update((review.args().len() as u64).to_le_bytes());
    for arg in review.args(){field(&mut h,arg);}
    h.update(review.sha256);
    for stamp in [review.catalog_stamp,review.idle_stamp]{
        match stamp{Some(stamp)=>{h.update([1]);h.update(stamp);},None=>h.update([0])}
    }
    for (key,value) in &review.env{
        field(&mut h,key);field(&mut h,value.to_str().ok_or(Error::Path)?);
    }
    Ok(h.finalize().iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""))
}

fn require_normal_console()->Result<(),Error>{
    if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
        return Err(Error::Identity);
    }
    require_non_elevated()
}
pub(super) fn require_non_elevated()->Result<(),Error>{
    let token=w::HPROCESS::GetCurrentProcess().OpenProcessToken(co::TOKEN::QUERY).map_err(|_|Error::Identity)?;
    let w::TokenInfo::Elevation(elevation)=token.GetTokenInformation(co::TOKEN_INFORMATION_CLASS::Elevation)
        .map_err(|_|Error::Identity)? else{return Err(Error::Identity);};
    if elevation.TokenIsElevated(){return Err(Error::Identity);}
    Ok(())
}

fn restart_sample(root:&Path,principal:&Principal)->Result<([u8;8],u64),Error>{
    principal.recheck()?;
    acl::check_native_store(principal,root)?;
    let owner=principal.owner();
        let (drive,serial)=volume_identity(root)?;
        let w::RegistryValue::Sz(machine)=w::HKEY::LOCAL_MACHINE.RegGetValue(
            Some(r"SOFTWARE\Microsoft\Cryptography"),Some("MachineGuid"),
            co::RRF::RT_REG_SZ|co::RRF::SUBKEY_WOW6464KEY).map_err(|_|Error::Identity)?
            else{return Err(Error::Identity);};
        if machine.len()!=36||!machine.bytes().all(|b|b.is_ascii_hexdigit()||b==b'-'){
            return Err(Error::Identity);
        }
        let mut hash=Sha256::new();
        hash.update(b"rustollama-fixed-fence-restart-v1\0");
        hash.update(machine.to_ascii_lowercase().as_bytes());
        hash.update([drive]);hash.update(serial.to_le_bytes());
        hash.update(owner.as_str().as_bytes());
        hash.update(root.to_str().ok_or(Error::Path)?.as_bytes());
        let digest=hash.finalize();
        let binding=digest[..8].try_into().map_err(|_|Error::Identity)?;
        principal.recheck()?;
        Ok((binding,w::GetTickCount64()))
    }

fn journal(root:&Path)->Result<(PathBuf,Principal,Journal),Error>{
    let root=canonical(root,false)?;
    let principal=Principal::current()?;
    acl::check_native_store(&principal,&root)?;
    let journal=Journal::open_existing(&root).map_err(|e|match e{
        catalog::journal::Error::Busy=>Error::Busy,_=>Error::Uncertain
    })?;
    acl::check_native_store(&principal,&root)?;
    principal.recheck()?;
    Ok((root,principal,journal))
}

/// Retains the sole native journal and signed executable handles while a
/// review or foreground operation exists. The controller is single-use
/// for execution; it cannot start or rotate another account afterward.
pub struct LocalCatalog{
    catalog:Catalog,
    principal:Principal,
    installation:Installation,
}
impl LocalCatalog{
    pub fn inspect(root:&Path,executable:&Path)->Result<Self,Error>{
        let (root,principal,journal)=journal(root)?;
        let mut catalog=Catalog::open(journal,principal.owner().clone())?;
        catalog.profiles.require_windows_private(principal.owner().clone());
        let installation=Installation::verify(executable)?;
        let result=Self{catalog,principal,installation};
        result.check()?;
        Ok(result)
    }
    fn check(&self)->Result<(),Error>{
        self.principal.recheck()?;
        acl::check_native_store(&self.principal,self.catalog.journal.root())?;
        self.catalog.ready()?;
        self.installation.recheck()
    }
    pub fn status(&self)->Result<Vec<ProfileStatus>,Error>{
        self.check()?;
        let mut rows=self.catalog.status()?;
        for row in &mut rows{row.paths_available=self.catalog.profiles.select(&row.account).is_ok();}
        self.check()?;
        Ok(rows)
    }
    pub fn fixed_fence_ready(&self)->Result<bool,Error>{
        self.check()?;
        fixed_fence::provisioned_idle(self.catalog.journal.root())
    }
    pub fn preview_scoped(&self,id:AccountId,workspace:Option<&Path>,mode:Mode)->Result<Review,Error>{
        self.check()?;
        if mode.requires_workspace()&&workspace.is_none(){return Err(Error::Path);}
        let key=AccountKey{owner:self.principal.owner().clone(),provider:ProviderId::parse("claude").map_err(|_|Error::Identity)?,account:id};
        let profile=self.catalog.profiles.select(&key)?;
        let root=self.catalog.journal.root();
        let exe=canonical(self.installation.claude.path(),true)?;
        let workspace=workspace.map(|p|canonical(p,false)).transpose()?;
        if within(&exe,root)||self.catalog.profiles.values.iter().any(|p|within(&exe,&p.home))||
            self.catalog.retired_homes.iter().any(|p|within(&exe,p)){return Err(Error::Path);}
        if let Some(path)=&workspace{
            if overlap(path,root)||within(&exe,path)||
                self.catalog.profiles.values.iter().any(|p|overlap(path,&p.home))||
                self.catalog.retired_homes.iter().any(|p|overlap(path,p)){return Err(Error::Path);}
        }
        let system_root=self.installation.system_root().to_owned();
        let system32=canonical(&system_root.join("System32"),false)?;
        let cmd=canonical(&system32.join("cmd.exe"),true)?;
        let powershell_dir=canonical(&system32.join("WindowsPowerShell").join("v1.0"),false)?;
        for path in [&system_root,&system32,&cmd,&powershell_dir]{
            if workspace.as_ref().is_some_and(|p|overlap(path,p))||overlap(path,root)||
                self.catalog.profiles.values.iter().any(|p|overlap(path,&p.home))||
                self.catalog.retired_homes.iter().any(|p|overlap(path,p)){return Err(Error::Path);}
        }
        let roaming=canonical(&profile.home.join("AppData").join("Roaming"),false)?;
        let local=canonical(&profile.home.join("AppData").join("Local"),false)?;
        let path=std::env::join_paths([&system32,&system_root,&powershell_dir]).map_err(|_|Error::Path)?;
        let env=vec![
            ("SystemRoot",system_root.as_os_str().to_owned()),("WINDIR",system_root.as_os_str().to_owned()),
            ("ComSpec",cmd.into_os_string()),("PATH",path),
            ("HOME",profile.home.as_os_str().to_owned()),("USERPROFILE",profile.home.as_os_str().to_owned()),
            ("APPDATA",roaming.into_os_string()),("LOCALAPPDATA",local.into_os_string()),
            ("CLAUDE_CONFIG_DIR",profile.config.as_os_str().to_owned()),
            ("TEMP",profile.temp.as_os_str().to_owned()),("TMP",profile.temp.as_os_str().to_owned()),
            ("CLAUDE_CODE_TMPDIR",profile.temp.as_os_str().to_owned()),
            ("CLAUDE_CODE_USE_POWERSHELL_TOOL","1".into()),("DISABLE_UPDATES","1".into()),
        ];
        let cwd=mode.working_directory(&profile.home,workspace.as_deref())?.to_owned();
        let mut review=Review{account:key,exe,workspace,cwd,mode,runtime:Runtime{system_root,git_bash:None},env,
            sha256:self.installation.claude.sha256(),token:String::new(),root:root.to_owned(),
            catalog_stamp:self.catalog.committed,idle_stamp:fixed_fence::idle_stamp(root)?};
        review.token=token(&review)?;
        self.check()?;
        Ok(review)
    }
    fn check_external_fence(&self,review:&Review,fence:&ExternalReview)->Result<(),Error>{
        let root=self.catalog.journal.root();
        self.principal.recheck()?;
        acl::check_native_store(&self.principal,root)?;
        self.installation.recheck()?;
        if review.root!=root||review.catalog_stamp!=self.catalog.committed||
            catalog::read_catalog(root)?.as_deref().map(catalog::fingerprint)!=review.catalog_stamp{
            return Err(Error::Uncertain);
        }
        let profile=self.catalog.profiles.select(&review.account)?;
        if let Some(workspace)=review.workspace(){if canonical(workspace,false)?!=workspace{return Err(Error::Uncertain);}}
        if canonical(&review.cwd,false)?!=review.cwd||
            review.mode.working_directory(&profile.home,review.workspace())?!=review.cwd||
            binary_sha256(&review.exe)?!=review.sha256{return Err(Error::Uncertain);}
        if &catalog::external_review(&self.catalog.journal,&self.catalog.owner)?!=fence{return Err(Error::Uncertain);}
        self.principal.recheck()
    }
    fn confirm(&self,review:&Review,confirmed:&str)->Result<(),Error>{
        require_normal_console()?;
        if confirmed!=review.token()||review.account.owner!=*self.principal.owner(){return Err(Error::Identity);}
        if self.preview_scoped(review.account.account.clone(),review.workspace(),review.mode)?!=*review{return Err(Error::Uncertain);}
        println!("Account={} executable={:?} workspace={:?} cwd={:?} args={:?}",
            review.account.account.as_str(),review.exe,review.workspace(),review.cwd,review.args());
        println!("Verify the account and subscription in the official CLI. Shared credential-store isolation is not established.");
        let start=Instant::now();
        prompt_exact("Confirm exact native foreground action",&format!("RUN {}",review.token()))?;
        require_normal_console()?;
        if start.elapsed()>=Duration::from_secs(120)||self.preview_scoped(review.account.account.clone(),review.workspace(),review.mode)?!=*review||start.elapsed()>=Duration::from_secs(120){return Err(Error::Uncertain);}
        Ok(())
    }
    fn spawn_tracked_reviewed(&self,review:&Review,fence:&ExternalReview,capture:bool)
        ->Result<(windows_spawn::Child,TrackedJob),Error>{
        use windows_spawn::{Command,SpawnOptions,Stdio};
        self.check_external_fence(review,fence)?;
        let mut job=TrackedJob::create().map_err(|_|Error::Io)?;
        let mut command=Command::new(&review.exe);
        if capture!=(review.mode==Mode::AuthDiagnostic){return Err(Error::Identity);}
        command.current_dir(&review.cwd).env_clear();
        if capture{command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());}
        else{command.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());}
        for (key,value) in &review.env{command.env(key,value);}
        command.args(review.args());
        let child=command.spawn_suspended_with(SpawnOptions::new().job(job.outer())).map_err(|_|Error::Uncertain)?;
        let observed=os_identity::sample_executable(child.id(),&review.exe).map_err(|_|Error::Uncertain)?;
        if observed.state==ProcessState::ZombieOrDead{return Err(Error::Uncertain);}
        job.attach(&child).map_err(|_|Error::Uncertain)?;
        self.check_external_fence(review,fence)?;
        self.principal.verify_process(&observed.process)?;
        job.require_single_root(child.id()).map_err(|_|Error::Uncertain)?;
        if os_identity::sample_executable(child.id(),&review.exe).map_err(|_|Error::Uncertain)?!=observed{return Err(Error::Uncertain);}
        Ok((child.resume().map_err(|_|Error::Uncertain)?,job))
    }
    fn with_fixed_run<T>(self,review:&Review,confirmed:&str,run:impl FnOnce(&Self,&Review,&ExternalReview)->Result<(T,TrackedJob),Error>)->Result<T,Error>{
        self.confirm(review,confirmed)?;
        let root=self.catalog.journal.root();
        let mut guard=fixed_fence::Guard::open_idle(root)?;
        guard.require_idle_stamp(review.idle_stamp.ok_or(Error::Missing)?)?;
        let (binding,uptime)=restart_sample(root,&self.principal)?;
        guard.begin_recoverable(binding,uptime)?;
        let fence=catalog::external_review(&self.catalog.journal,&self.catalog.owner)?;
        let (result,job)=run(&self,review,&fence)?;
        require_normal_console()?;
        println!("Tracked process tree was observed empty. Close any independently started Claude sessions before releasing.");
        prompt_exact("Confirm exact fence release",&format!("RELEASE {}",fence.token))?;
        require_normal_console()?;
        job.wait_empty(Duration::from_secs(5)).map_err(|_|Error::Uncertain)?;
        self.check_external_fence(review,&fence)?;
        guard.check()?;
        guard.finish()?;
        Ok(result)
    }
    pub fn run(self,review:&Review,confirmed:&str)->Result<ExitStatus,Error>{
        if review.mode==Mode::AuthDiagnostic{return Err(Error::Identity);}
        self.with_fixed_run(review,confirmed,|this,review,fence|{
            let (mut child,job)=this.spawn_tracked_reviewed(review,fence,false)?;
            let result=child.wait();
            job.terminate().map_err(|_|Error::Uncertain)?;
            job.wait_empty(Duration::from_secs(5)).map_err(|_|Error::Uncertain)?;
            this.check_external_fence(review,fence)?;
            Ok((result.map_err(|_|Error::Uncertain)?,job))
        })
    }
    pub fn run_diagnostic(self,review:&Review,confirmed:&str)->Result<status::Report,Error>{
        if review.mode!=Mode::AuthDiagnostic{return Err(Error::Identity);}
        self.with_fixed_run(review,confirmed,Self::run_tracked_diagnostic)?
    }
    fn run_tracked_diagnostic(&self,review:&Review,fence:&ExternalReview)
        ->Result<(Result<status::Report,Error>,crate::claude::manual::windows_atomic::TrackedJob),Error>{
        use std::{io::Read,sync::mpsc,time::{Duration,Instant}};
        let expected=self.catalog.profiles.select(&review.account)?.config.clone();
        let (mut child,job)=self.spawn_tracked_reviewed(review,fence,true)?;
        let stdout=child.stdout.take().ok_or(Error::Uncertain)?;
        let (tx,rx)=mpsc::sync_channel(1);
        // Drain concurrently to avoid blocking the child on a full pipe.
        // Bound memory and the owner's wait; never send raw JSON over a channel.
        let _reader=std::thread::Builder::new().name("claude-auth-report".into()).spawn(move||{
            let mut raw=Vec::new();
            let read=stdout.take((status::MAX_REPORT_BYTES+1) as u64).read_to_end(&mut raw);
            let projected=if read.is_ok(){
                (status::decode(&raw,0,&expected),status::decode(&raw,1,&expected))
            }else{
                (Err(status::Error::Malformed),Err(status::Error::Malformed))
            };
            raw.fill(0);
            let _=tx.send(projected);
        }).map_err(|_|Error::Uncertain)?;
        let until=Instant::now()+Duration::from_secs(30);
        let exit=loop{
            match child.try_wait(){
                Ok(Some(exit))=>break Some(exit),
                Ok(None) if Instant::now()<until=>std::thread::sleep(Duration::from_millis(20)),
                _=>break None,
            }
        };
        // Terminate remaining members even on timeout. An escaped or
        // unobserved handle does not justify an unbounded reader join.
        job.terminate().map_err(|_|Error::Uncertain)?;
        job.wait_empty(Duration::from_secs(5)).map_err(|_|Error::Uncertain)?;
        // A deadline or failed initial wait is a diagnostic failure, not
        // necessarily an unknown process lifecycle. Keep the reservation
        // unless the retained root handle now confirms exit AND the
        // bounded reader has completed. Never interpret a termination
        // exit code as an official auth-status result.
        if exit.is_none(){
            if !matches!(child.try_wait(),Ok(Some(_))){return Err(Error::Uncertain);}
        }
        let (signed_in,signed_out)=rx.recv_timeout(Duration::from_secs(2)).map_err(|_|Error::Uncertain)?;
        self.check_external_fence(review,fence)?;
        let report=diagnostic_outcome(exit.and_then(|status|status.code()),signed_in,signed_out);
        // Return a failed diagnostic separately from the independently
        // proven process cleanup. Explicit RELEASE and a fresh empty Job
        // sample are still mandatory; the result never reports login.
        Ok((report,job))
    }

}
fn diagnostic_outcome(code:Option<i32>,signed_in:Result<status::Report,status::Error>,
    signed_out:Result<status::Report,status::Error>)->Result<status::Report,Error>{
    match code{
        Some(0)=>signed_in.map_err(|_|Error::Corrupt),
        Some(1)=>signed_out.map_err(|_|Error::Corrupt),
        _=>Err(Error::Uncertain),
    }
}


/// Local restart recovery; does not accept a missing, legacy, provisioning,
/// same-boot or ambiguous marker. The exact native journal remains held.
pub fn recover_after_restart(root:&Path,confirmed:&str)->Result<(),Error>{
    require_normal_console()?;
    let (root,principal,journal)=journal(root)?;
    if catalog::checked_file(&root,&root.join(catalog::EXTERNAL))?{return Err(Error::Uncertain);}
    let review=catalog::external_review(&journal,principal.owner())?;
    if review.token!=confirmed{return Err(Error::Identity);}
    let (binding,uptime)=restart_sample(&root,&principal)?;
    let mut guard=fixed_fence::Guard::open_recovery(&root,binding,uptime)?;
    println!("Confirm a full restart of the same installation, no snapshot restore, cloned disk or migrated store. Close independently started Claude sessions.");
    prompt_exact("Confirm exact restart recovery",&format!("RECOVER {}",review.token))?;
    require_normal_console()?;
    journal.check_root().map_err(|_|Error::Uncertain)?;
    acl::check_native_store(&principal,&root)?;
    if catalog::external_review(&journal,principal.owner())?!=review||
        catalog::checked_file(&root,&root.join(catalog::EXTERNAL))?{return Err(Error::Uncertain);}
    let (fresh_binding,fresh_uptime)=restart_sample(&root,&principal)?;
    if fresh_binding!=binding||fresh_uptime<uptime{return Err(Error::Uncertain);}
    guard.finish_recovery(fresh_binding,fresh_uptime)?;
    drop(guard);
    principal.recheck()?;
    acl::check_native_store(&principal,&root)?;
    Catalog::open(journal,principal.owner().clone())?;
    Ok(())
}

/// Inventory under one native lease, independent of executable selection.
pub fn inventory(root:&Path)->Result<(Vec<ProfileStatus>,bool,Option<[u8;32]>),Error>{
    let (root,principal,journal)=journal(root)?;
    let mut c=Catalog::open(journal,principal.owner().clone())?;
    c.profiles.require_windows_private(principal.owner().clone());
    let mut rows=c.status()?;
    for row in &mut rows{row.paths_available=c.profiles.select(&row.account).is_ok();}
    let fixed=fixed_fence::provisioned_idle(&root)?;
    acl::check_native_store(&principal,&root)?;
    principal.recheck()?;
    c.ready()?;
    Ok((rows,fixed,c.committed))
}
/// Exact existing native profile only; imported report is not authorization.
pub fn auth_report(root:&Path,id:AccountId,raw:&[u8],exit:i32)->Result<status::Report,Error>{
    let (root,principal,journal)=journal(root)?;
    let mut c=Catalog::open(journal,principal.owner().clone())?;
    c.profiles.require_windows_private(principal.owner().clone());
    let key=AccountKey{owner:principal.owner().clone(),provider:ProviderId::parse("claude").map_err(|_|Error::Identity)?,account:id};
    let p=c.profiles.select(&key)?;
    let report=status::decode(raw,exit,&p.config).map_err(|_|Error::Corrupt)?;
    c.profiles.select(&key)?;
    acl::check_native_store(&principal,&root)?;
    c.ready()?;
    Ok(report)
}
pub fn prepare_recovery(root:&Path)->Result<super::desktop::RecoveryRequest,Error>{
    let (root,principal,journal)=journal(root)?;
    if catalog::checked_file(&root,&root.join(catalog::EXTERNAL))?{return Err(Error::Uncertain);}
    let review=catalog::external_review(&journal,principal.owner())?;
    let (binding,uptime)=restart_sample(&root,&principal)?;
    let guard=fixed_fence::Guard::open_recovery(&root,binding,uptime)?;
    if catalog::external_review(&journal,principal.owner())?!=review{return Err(Error::Uncertain);}
    drop(guard);
    super::desktop::RecoveryRequest::new(root,principal.owner().clone(),review.token)
}
/// Read-only ACL check for the host, before and after the product lock.
pub fn check_product_store(root:&Path)->Result<(),Error>{
    let principal=Principal::current()?;
    let root=canonical(root,false)?;
    super::verify_product_store(&principal,&root)
}
/// First-time normal-user provisioning. Exclusive new directory only.
pub fn create_store(parent:&Path,name:&str)->Result<PathBuf,Error>{
    require_normal_console()?;
    let principal=Principal::current()?;
    let parent=canonical(parent,false)?;
    volume_identity(&parent)?;
    let target=acl::new_root_path(&parent,name)?;
    println!("Create new private store at {:?}",target);
    prompt_exact("Confirm exact store creation",&format!("CREATE STORE {name}"))?;
    require_normal_console()?;
    principal.recheck()?;
    let root=acl::create_store_root(&principal,&parent,name)?;
    acl::check_store(&principal,&root)?;
    acl::ensure_journal_lock(&principal,&root)?;
    acl::check_store(&principal,&root)?;
    principal.recheck()?;
    Ok(root)
}

/// F01 registration preflight. Keeps the same native journal, verified
/// executable, SID and existing Authority pin; never exposes a dispatcher.
pub struct NativeAccountReview<A: crate::claude::manual::authorization::Authority> {
    selection: catalog::Selection<A>,
    principal: Principal,
    root: PathBuf,
    installation: Installation,
    idle_stamp: [u8;32],
}
impl<A: crate::claude::manual::authorization::Authority> NativeAccountReview<A> {
    pub fn workspace(&self)->&Path{self.selection.pin.verified().target.workspace()}
    /// This is identity evidence for a future canonical write, not a grant.
    /// No diagnostic/CLI report is sufficient to construct the review.
    pub fn revalidate(&mut self, clock: impl FnMut() -> Result<u64, Error>) -> Result<[u8;32], Error> {
        self.principal.recheck()?;
        acl::check_native_store(&self.principal,&self.root)?;
        self.installation.recheck()?;
        self.selection.revalidate(clock)?;
        if fixed_fence::idle_stamp(&self.root)? != Some(self.idle_stamp) {
            return Err(Error::Uncertain);
        }
        let proof=self.selection.observation_pin().native_account_proof()?;
        acl::check_native_store(&self.principal,&self.root)?;
        self.principal.recheck()?;
        Ok(proof)
    }
}
/// Reuse canonical native account observation/selection validation, not
/// the redacted status projection. Source must be independently trusted.
pub fn review_native_account<A: crate::claude::manual::authorization::Authority>(
    root:&Path, key:&AccountKey, scope:&crate::Scope, authority:A,
    mut clock:impl FnMut()->Result<u64,Error>,
)->Result<NativeAccountReview<A>,Error>{
    let (root,principal,journal)=journal(root)?;
    if &key.owner!=principal.owner() || scope.owner!=key.owner || key.provider.as_str()!="claude" {
        return Err(Error::Identity);
    }
    let idle_stamp=fixed_fence::idle_stamp(&root)?.ok_or(Error::Missing)?;
    let mut c=Catalog::open(journal,principal.owner().clone())?;
    c.profiles.require_windows_private(principal.owner().clone());
    let retired=c.retired_homes.clone();
    let selection=c.select(key,scope,authority,&mut clock)?;
    let pin=selection.observation_pin();
    let target=&pin.verified().target;
    let exe=canonical(target.executable(),true)?;
    let workspace=canonical(target.workspace(),false)?;
    if within(&exe,&root)||overlap(&workspace,&root)||
        retired.iter().any(|home|within(&exe,home)||overlap(&workspace,home)){
        return Err(Error::Path);
    }
    let installation=Installation::verify(&exe)?;
    let mut result=NativeAccountReview{selection,principal,root,installation,idle_stamp};
    result.revalidate(&mut clock)?;
    Ok(result)
}

/// Fixed product-owned registry. Explicit creation only; never adopt an
/// existing directory by rewriting its ACL.
pub fn initialize_workspace_registry(root:&Path)->Result<PathBuf,Error>{
    let principal=Principal::current()?;
    let root=canonical(root,false)?;
    super::verify_product_store(&principal,&root)?;
    let dir=acl::create_private_directory(&principal,&root,"workspace-bindings")?;
    acl::check_workspace_registry(&principal,&root)?;
    Ok(dir)
}
pub fn workspace_registry(root:&Path)->Result<PathBuf,Error>{
    let principal=Principal::current()?;
    let root=canonical(root,false)?;
    acl::check_workspace_registry(&principal,&root)?;
    Ok(root.join("workspace-bindings"))
}
/// Strict same-principal local directories, with case-insensitive overlap
/// checks shared with the native catalogue. Metadata only, no file access grant.
pub fn verify_workspace_directories(root:&Path,workspace:&Path,control:&Path,admin:Option<&Path>)->Result<(),Error>{
    let principal=Principal::current()?;
    let root=canonical(root,false)?;
    super::verify_product_store(&principal,&root)?;
    let mut paths=vec![workspace,control];
    if let Some(admin)=admin{paths.push(admin);}
    for (i,path) in paths.iter().enumerate(){
        if canonical(path,false)?.as_path()!=*path||overlap(path,&root)||
            paths[..i].iter().any(|other|overlap(path,other)){return Err(Error::Path);}
        volume_identity(path)?;
        acl::check_private_directory(principal.owner(),path)?;
    }
    principal.recheck()
}
pub fn verify_workspace_native_overlap(root:&Path,workspace:&Path,control:&Path,admin:Option<&Path>)->Result<(),Error>{
    verify_workspace_directories(root,workspace,control,admin)?;
    let (root,principal,journal)=journal(root)?;
    let c=Catalog::open(journal,principal.owner().clone())?;
    if !fixed_fence::provisioned_idle(&root)?{return Err(Error::Missing);}
    for path in [Some(workspace),Some(control),admin].into_iter().flatten(){
        if c.profiles.values.iter().any(|p|overlap(path,&p.home))||
            c.retired_homes.iter().any(|p|overlap(path,p)){return Err(Error::Path);}
    }
    c.ready()?;
    principal.recheck()
}
