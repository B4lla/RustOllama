//! Windows local profile management. A native host MUST supply real
//! token/SID, ACL and durable-store verification. No Linux UID surrogate,
//! implicit owner, environment-based identity, shell, or approval fallback.
use super::{AccountKey,AccountId,Catalog,Error,ExternalReview,Journal,OwnerId,Profile,
    ProfileStatus,ProviderId,canonical,external_review,checked_file,EXTERNAL,overlap,within};
use super::super::{binary_sha256,status};
#[cfg(feature="claude-windows-principal-lab")]
pub mod principal;
#[cfg(feature="claude-windows-acl-lab")]
pub mod acl;
#[cfg(feature="claude-windows-local-access-lab")]
pub mod local_access;
#[cfg(all(feature="claude-windows-local-access-lab",feature="claude-windows-tracked-external-lab"))]
pub mod desktop;
#[cfg(feature="claude-windows-ipc-lab")]
pub mod pipe_peer;
#[cfg(feature="claude-windows-ipc-lab")]
pub mod secure_pipe;
use sha2::{Digest,Sha256};
use std::{ffi::OsString,io::{self,IsTerminal},path::{Path,PathBuf},process::{Command,ExitStatus}};

/// Trusted in-process OS implementation, not exposed to IPC. The caller must
/// bind OwnerId to the actual Windows access token/SID and enforce protected
/// ACLs on the store, its files and private profile directories. Verifying a
/// path, user name, environment value or caller flag is insufficient.
/// No concrete verifier is provided here; no default activation.
pub trait Access{
    fn owner(&mut self)->Result<OwnerId,Error>;
    fn store(&mut self,root:&Path,owner:&OwnerId)->Result<(),Error>;
    fn private_directory(&mut self,path:&Path,owner:&OwnerId)->Result<(),Error>;
    /// Verify the actual trusted installation, including executable publisher
    /// and protection from substitution, not merely the reviewed hash.
    fn installation(&mut self,exe:&Path,system_root:&Path,git_bash:Option<&Path>)
        ->Result<(),Error>;
    /// Flush the external marker's directory entry durably. A no-op is
    /// invalid: the shared Windows Journal cannot establish this itself.
    fn flush_store(&mut self,root:&Path)->Result<(),Error>;
    /// Genuine local explicit approval of exact review; no wire/automation.
    fn confirm_run(&mut self,review:&Review)->Result<(),Error>;
    /// Independently establish that all external sessions have ended and
    /// obtain an explicit local release confirmation of this exact token.
    fn confirm_release(&mut self,review:&ExternalReview)->Result<(),Error>;
}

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
    pub fn environment(&self)->&[(&'static str,OsString)]{&self.env}
    fn command(&self)->Command{
        let mut command=Command::new(&self.exe);
        command.current_dir(&self.cwd).env_clear();
        for (key,value) in &self.env{command.env(key,value);}
        command.args(self.args());
        command
    }
}
fn account(owner:&OwnerId,id:AccountId)->Result<AccountKey,Error>{
    Ok(AccountKey{owner:owner.clone(),provider:ProviderId::parse("claude").map_err(|_|Error::Identity)?,account:id})
}
fn store<A:Access>(access:&mut A,root:&Path,owner:&OwnerId)->Result<(),Error>{
    store_scoped(access,root,owner,false)
}
fn store_scoped<A:Access>(access:&mut A,root:&Path,owner:&OwnerId,native_only:bool)->Result<(),Error>{
    #[cfg(not(feature="claude-windows-acl-lab"))]
    if native_only{return Err(Error::Identity);}
    if access.owner()?!=*owner{return Err(Error::Identity);}
    #[cfg(feature="claude-windows-principal-lab")]
    let before=principal::Principal::current()?;
    #[cfg(feature="claude-windows-principal-lab")]
    if before.owner()!=owner{return Err(Error::Identity);}
    #[cfg(feature="claude-windows-acl-lab")]
    if native_only{acl::check_native_store(&before,root)?;}else{acl::check_store(&before,root)?;}
    access.store(root,owner)?;
    #[cfg(feature="claude-windows-acl-lab")]
    if native_only{acl::check_native_store(&before,root)?;}else{acl::check_store(&before,root)?;}
    if access.owner()?!=*owner{return Err(Error::Identity);}
    #[cfg(feature="claude-windows-principal-lab")]
    before.recheck()?;
    Ok(())
}
fn private<A:Access>(access:&mut A,p:&Profile,owner:&OwnerId)->Result<(),Error>{
    p.check()?;
    for path in [&p.home,&p.config,&p.temp]{
        #[cfg(feature="claude-windows-acl-lab")]
        acl::check_private_directory(owner,path)?;
        access.private_directory(path,owner)?;
        #[cfg(feature="claude-windows-acl-lab")]
        acl::check_private_directory(owner,path)?;
    }
    // The catalog must not advertise a profile that would immediately
    // fail the reviewed Windows launcher because AppData is incomplete.
    private_appdata(access,p,owner)?;
    p.check()?;
    Ok(())
}
fn private_appdata<A:Access>(access:&mut A,p:&Profile,owner:&OwnerId)
    ->Result<(PathBuf,PathBuf),Error>{
    let appdata=canonical(&p.home.join("AppData"),false)?;
    let roaming=canonical(&appdata.join("Roaming"),false)?;
    let local=canonical(&appdata.join("Local"),false)?;
    if !within(&appdata,&p.home)||!within(&roaming,&appdata)||!within(&local,&appdata)||
        overlap(&roaming,&local)||overlap(&appdata,&p.config)||overlap(&appdata,&p.temp){
        return Err(Error::Path);
    }
    for path in [&appdata,&roaming,&local]{
        #[cfg(feature="claude-windows-acl-lab")]
        acl::check_private_directory(owner,path)?;
        access.private_directory(path,owner)?;
        #[cfg(feature="claude-windows-acl-lab")]
        acl::check_private_directory(owner,path)?;
    }
    Ok((roaming,local))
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
#[cfg(feature="claude-windows-acl-lab")]
fn profile_directory_name(account:&AccountId,nonce:[u8;32])->Result<String,Error>{
    if nonce==[0;32]{return Err(Error::Uncertain);}
    let mut digest=Sha256::new();
    digest.update(b"rustollama-claude-windows-profile-v2\0");
    digest.update((account.as_str().len() as u64).to_le_bytes());
    digest.update(account.as_str().as_bytes());
    digest.update(nonce);
    Ok(format!("profile-{}",digest.finalize().iter().map(|b|format!("{b:02x}"))
        .collect::<Vec<_>>().join("")))
}
fn runtime_paths(runtime:&Runtime)->Result<(PathBuf,PathBuf,PathBuf,Option<PathBuf>),Error>{
    let root=canonical(&runtime.system_root,false)?;
    let system=canonical(&root.join("System32"),false)?;
    let cmd=canonical(&system.join("cmd.exe"),true)?;
    let bash=runtime.git_bash.as_ref().map(|p|canonical(p,true)).transpose()?;
    if bash.as_ref().is_some_and(|p|!p.extension().and_then(|x|x.to_str()).is_some_and(|x|x.eq_ignore_ascii_case("exe"))){
        return Err(Error::Path);
    }
    Ok((root,system,cmd,bash))
}
/// Standard in-box PowerShell installation; never search the inherited PATH.
fn windows_powershell(system_root:&Path)->Result<(PathBuf,PathBuf),Error>{
    let dir=canonical(&system_root.join("System32").join("WindowsPowerShell").join("v1.0"),false)?;
    let executable=canonical(&dir.join("powershell.exe"),true)?;
    if !within(&executable,&dir){return Err(Error::Path);}
    Ok((dir,executable))
}
pub struct WindowsCatalog<A:Access>{catalog:Catalog,access:A,native_only:bool,
    #[cfg(feature="claude-windows-principal-lab")]
    principal:principal::Principal,
}
impl<A:Access> WindowsCatalog<A>{
    /// Caller retains the application's exclusive instance lease, in
    /// addition to the Journal held here. Access authenticates the real SID.
    pub fn open(root:&Path,access:A)->Result<Self,Error>{
        #[cfg(feature="claude-windows-acl-lab")]
        {
            Self::open_with(root,access,false,|root|{
                let principal=principal::Principal::current().map_err(|_|super::journal::Error::Path)?;
                acl::ensure_journal_lock(&principal,root).map_err(|_|super::journal::Error::Path)?;
                Journal::open_existing(root)
            })
        }
        #[cfg(not(feature="claude-windows-acl-lab"))]
        {Self::open_with(root,access,false,Journal::open)}
    }
    fn open_with(root:&Path,mut access:A,native_only:bool,
        open:impl FnOnce(&Path)->Result<Journal,super::journal::Error>)->Result<Self,Error>{
        let root=canonical(root,false)?;
        let owner=access.owner()?;
        store_scoped(&mut access,&root,&owner,native_only)?;
        #[allow(unused_mut)]
        let mut catalog=Catalog::open(open(&root).map_err(|e|match e{
            super::journal::Error::Busy=>Error::Busy,
            super::journal::Error::Path=>Error::Path,
            _=>Error::Uncertain,
        })?,owner)?;
        #[cfg(feature="claude-windows-acl-lab")]
        {catalog.windows_private=true;}
        store_scoped(&mut access,&root,&catalog.owner,native_only)?;
        #[cfg(feature="claude-windows-principal-lab")]
        let principal=principal::Principal::current()?;
        #[cfg(feature="claude-windows-principal-lab")]
        if principal.owner()!=&catalog.owner{return Err(Error::Identity);}
        Ok(Self{catalog,access,native_only,
            #[cfg(feature="claude-windows-principal-lab")]
            principal,
        })
    }
    /// Check the real owner/ACL before opening the database or journal.
    #[cfg(feature="claude-windows-acl-lab")]
    pub fn check_store_before_open(root:&Path,access:&mut A,owner:&OwnerId)->Result<(),Error>{
        store(access,root,owner)
    }
    fn check(&mut self)->Result<(),Error>{
        #[cfg(feature="claude-windows-principal-lab")]
        self.principal.recheck()?;
        store_scoped(&mut self.access,self.catalog.journal.root(),&self.catalog.owner,self.native_only)?;
        self.catalog.ready()
    }
    fn profile(&mut self,id:AccountId)->Result<Profile,Error>{
        self.check()?;
        let key=account(&self.catalog.owner,id)?;
        let p=self.catalog.profiles.select(&key)?.clone();
        private(&mut self.access,&p,&self.catalog.owner)?;
        self.check()?;
        Ok(p)
    }
    /// A legacy catalogue without a durable fixed record cannot launch
    /// via the normal-user foreground route.
    pub fn fixed_fence_ready(&mut self)->Result<bool,Error>{
        self.check()?;
        let ready=super::fixed_fence::provisioned_idle(self.catalog.journal.root())?;
        self.check()?;
        Ok(ready)
    }
    pub fn status(&mut self)->Result<Vec<ProfileStatus>,Error>{
        self.check()?;
        let mut statuses=self.catalog.status()?;
        for entry in &mut statuses{
            if entry.paths_available{
                entry.paths_available=self.profile(entry.account.account.clone()).is_ok();
            }
        }
        self.check()?;
        Ok(statuses)
    }
    /// Import existing private directories; provisioning and ACL assignment
    /// belong to the authenticated native host, not generic mkdir.
    pub fn register(&mut self,id:AccountId,home:&Path,config:&Path,temp:&Path)->Result<(),Error>{
        if self.native_only{return Err(Error::Identity);}
        self.check()?;
        let p=Profile::new(account(&self.catalog.owner,id)?,home,config,temp)?;
        private(&mut self.access,&p,&self.catalog.owner)?;
        self.check()?;
        self.catalog.register(p)?;
        if let Err(e)=self.access.flush_store(self.catalog.journal.root()){self.catalog.fault=true;return Err(e);}
        self.check()
    }
    /// Provision a genuinely new Windows profile below the private store.
    /// No copying of native credentials, reusing an existing home or
    /// altering its permissions. The trusted local UI must obtain explicit
    /// creation consent before calling this method.
    #[cfg(feature="claude-windows-acl-lab")]
    pub fn create(&mut self,id:AccountId)->Result<(),Error>{
        if self.native_only{return Err(Error::Identity);}
        self.check()?;
        let key=account(&self.catalog.owner,id)?;
        if self.catalog.accounts()?.contains(&key){return Err(Error::Identity);}
        // Check the existing registry limit before creating any directories.
        if self.catalog.profiles.values.len()>=super::MAX_PROFILES{
            return Err(Error::Native(super::NativeError::Limit));
        }
        let root=self.catalog.journal.root().to_owned();
        let parent=root.join("claude-profile-homes");
        // Parent may contain registered profiles but must not be a profile
        // itself or lie inside an existing or retired profile.
        if self.catalog.profiles.values.iter().any(|p|within(&parent,&p.home))||
            self.catalog.retired_homes.iter().any(|home|within(&parent,home)){
            return Err(Error::Path);
        }
        let parent=match std::fs::symlink_metadata(&parent){
            Ok(_)=>{acl::check_private_directory(&self.catalog.owner,&parent)?;parent},
            Err(e) if e.kind()==io::ErrorKind::NotFound=>
                acl::create_private_directory(&self.principal,&root,"claude-profile-homes")?,
            Err(_)=>return Err(Error::Io),
        };
        // A new physical profile generation even when a retired account
        // ID is explicitly registered again. Never adopt the old home or
        // a partially provisioned directory, even if its ID matches.
        let mut nonce=[0u8;32];
        getrandom::fill(&mut nonce).map_err(|_|Error::Io)?;
        let name=profile_directory_name(&key.account,nonce)?;
        let proposed=parent.join(&name);
        if self.catalog.profiles.values.iter().any(|p|overlap(&proposed,&p.home))||
            self.catalog.retired_homes.iter().any(|home|overlap(&proposed,home)){
            return Err(Error::Path);
        }
        let home=acl::create_private_directory(&self.principal,&parent,&name)?;
        let config=acl::create_private_directory(&self.principal,&home,"config")?;
        let temp=acl::create_private_directory(&self.principal,&home,"temp")?;
        let appdata=acl::create_private_directory(&self.principal,&home,"AppData")?;
        let roaming=acl::create_private_directory(&self.principal,&appdata,"Roaming")?;
        let local=acl::create_private_directory(&self.principal,&appdata,"Local")?;
        for path in [&parent,&home,&config,&temp,&appdata,&roaming,&local]{
            acl::check_private_directory(&self.catalog.owner,path)?;
            self.access.private_directory(path,&self.catalog.owner)?;
        }
        self.check()?;
        let profile=Profile::new(key,&home,&config,&temp)?;
        self.catalog.register(profile)?;
        if let Err(e)=self.access.flush_store(&root){self.catalog.fault=true;return Err(e);}
        self.check()
    }
    /// Forget registration only. Missing native paths do not prevent removal.
    pub fn remove(&mut self,id:AccountId)->Result<(),Error>{
        if self.native_only{return Err(Error::Identity);}
        self.check()?;
        self.catalog.remove(&account(&self.catalog.owner,id)?)?;
        if let Err(e)=self.access.flush_store(self.catalog.journal.root()){self.catalog.fault=true;return Err(e);}
        self.check()
    }
    pub fn auth_report(&mut self,id:AccountId,raw:&[u8],exit:i32)->Result<status::Report,Error>{
        let p=self.profile(id)?;
        let report=self.catalog.inspect_auth_report(p.account(),raw,exit)?;
        private(&mut self.access,&p,&self.catalog.owner)?;
        self.check()?;
        Ok(report)
    }
    pub fn preview(&mut self,id:AccountId,executable:&Path,workspace:&Path,mode:Mode,runtime:Runtime)
        ->Result<Review,Error>{
        self.preview_scoped(id,executable,Some(workspace),mode,runtime)
    }
    pub fn preview_scoped(&mut self,id:AccountId,executable:&Path,workspace:Option<&Path>,mode:Mode,runtime:Runtime)
        ->Result<Review,Error>{
        if mode.requires_workspace()&&workspace.is_none(){return Err(Error::Path);}
        let p=self.profile(id)?;
        let (exe,workspace)=match workspace{
            Some(workspace)=>{
                let (exe,path)=self.catalog.check_external_target(executable,workspace)?;
                (exe,Some(path))
            }
            None=>(self.catalog.check_external_executable(executable)?,None),
        };
        let (system_root,system32,cmd,git_bash)=runtime_paths(&runtime)?;
        // Runtime paths must not resolve inside a workspace, catalog or
        // another profile, including retired homes. Never inherit PATH.
        for path in [&system_root,&system32,&cmd].into_iter().chain(git_bash.iter()){
            if workspace.as_ref().is_some_and(|workspace|overlap(path,workspace))||overlap(path,self.catalog.journal.root())||
                self.catalog.profiles.values.iter().any(|p|overlap(path,&p.home))||
                self.catalog.retired_homes.iter().any(|home|overlap(path,home)){
                return Err(Error::Path);
            }
        }
        self.access.installation(&exe,&system_root,git_bash.as_deref())?;
        let (roaming,local)=private_appdata(&mut self.access,&p,&self.catalog.owner)?;
        let (powershell_dir,_)=windows_powershell(&system_root)?;
        let path=std::env::join_paths([&system32,&system_root,&powershell_dir]).map_err(|_|Error::Path)?;
        let mut env=vec![
            ("SystemRoot",system_root.as_os_str().to_owned()),("WINDIR",system_root.as_os_str().to_owned()),
            ("ComSpec",cmd.into_os_string()),("PATH",path),
            ("HOME",p.home.as_os_str().to_owned()),("USERPROFILE",p.home.as_os_str().to_owned()),
            ("APPDATA",roaming.into_os_string()),("LOCALAPPDATA",local.into_os_string()),
            ("CLAUDE_CONFIG_DIR",p.config.as_os_str().to_owned()),
            ("TEMP",p.temp.as_os_str().to_owned()),("TMP",p.temp.as_os_str().to_owned()),
            ("CLAUDE_CODE_TMPDIR",p.temp.as_os_str().to_owned()),
            ("CLAUDE_CODE_USE_POWERSHELL_TOOL","1".into()),
            // The executable is pinned for the reviewed foreground run.
            // Update it separately, then obtain a fresh review.
            ("DISABLE_UPDATES","1".into()),
        ];
        if let Some(bash)=&git_bash{env.push(("CLAUDE_CODE_GIT_BASH_PATH",bash.as_os_str().to_owned()));}
        let cwd=mode.working_directory(&p.home,workspace.as_deref())?.to_owned();
        let mut review=Review{account:p.account.clone(),sha256:binary_sha256(&exe)?,exe,workspace,cwd,mode,
            runtime:Runtime{system_root,git_bash},env,token:String::new(),
            root:self.catalog.journal.root().to_owned(),catalog_stamp:self.catalog.committed,
            idle_stamp:super::fixed_fence::idle_stamp(self.catalog.journal.root())?};
        review.token=token(&review)?;
        private(&mut self.access,&p,&self.catalog.owner)?;
        self.check()?;
        Ok(review)
    }
    /// Explicit operator-only unmanaged foreground route. Must not be used
    /// by model/scheduler/remote routes. No shell, capture, or auto-login.
    /// The catalog lease stays held during the direct child's wait. The
    /// persistent marker stays after exit, spawn error or wrapper death.
    fn confirm_external(&mut self,review:&Review,confirmed:&str)->Result<(),Error>{
        if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
            return Err(Error::Identity);
        }
        if confirmed!=review.token()||review.account.owner!=self.catalog.owner{return Err(Error::Identity);}
        let current=self.preview_scoped(review.account.account.clone(),&review.exe,review.workspace(),review.mode,review.runtime.clone())?;
        if &current!=review{return Err(Error::Uncertain);}
        let consent_started=std::time::Instant::now();
        self.access.confirm_run(review)?;
        // A blocked console read cannot be cancelled by this synchronous
        // path, but a late reply never authorizes process creation.
        if consent_started.elapsed()>=std::time::Duration::from_secs(120){return Err(Error::Uncertain);}
        let current=self.preview_scoped(review.account.account.clone(),&review.exe,review.workspace(),review.mode,review.runtime.clone())?;
        if &current!=review||consent_started.elapsed()>=std::time::Duration::from_secs(120){
            return Err(Error::Uncertain);
        }
        Ok(())
    }
    fn begin_external(&mut self,review:&Review,confirmed:&str)->Result<ExternalReview,Error>{
        if self.native_only||review.mode==Mode::AuthDiagnostic{return Err(Error::Identity);}
        self.confirm_external(review,confirmed)?;
        self.catalog.write_external_fence()?;
        let root=self.catalog.journal.root();
        self.access.flush_store(root)?;
        store(&mut self.access,root,&self.catalog.owner)?;
        let fence=external_review(&self.catalog.journal,&self.catalog.owner)?;
        self.check_external_fence(review,&fence)?;
        Ok(fence)
    }
    fn check_external_fence(&mut self,review:&Review,fence:&ExternalReview)->Result<(),Error>{
        let root=self.catalog.journal.root();
        if review.root!=root||review.catalog_stamp!=self.catalog.committed||
            super::read_catalog(root)?.as_deref().map(super::fingerprint)!=review.catalog_stamp{
            return Err(Error::Uncertain);
        }
        // Recheck the selected profile and runtime after publication,
        // without using the now deliberately fenced Catalog::ready().
        let profile=self.catalog.profiles.select(&review.account)?.clone();
        private(&mut self.access,&profile,&self.catalog.owner)?;
        let (system_root,_,_,git_bash)=runtime_paths(&review.runtime)?;
        self.access.installation(&review.exe,&system_root,git_bash.as_deref())?;
        match review.workspace(){
            Some(workspace) if canonical(workspace,false)?!=workspace=>return Err(Error::Uncertain),
            None if review.mode.requires_workspace()=>return Err(Error::Uncertain),
            _=>{},
        }
        if canonical(&review.cwd,false)?!=review.cwd||
            review.mode.working_directory(&profile.home,review.workspace())?!=review.cwd||
            binary_sha256(&review.exe)?!=review.sha256{return Err(Error::Uncertain);}
        store_scoped(&mut self.access,root,&self.catalog.owner,self.native_only)?;
        if &external_review(&self.catalog.journal,&self.catalog.owner)?!=fence{return Err(Error::Uncertain);}
        #[cfg(feature="claude-windows-principal-lab")]
        self.principal.recheck()?;
        Ok(())
    }
    /// Legacy explicit unmanaged route. Never used as fallback from tracked
    /// launch. A shared credential store is not isolated by env variables.
    pub fn run_external(&mut self,review:&Review,confirmed:&str)->Result<ExitStatus,Error>{
        self.begin_external(review,confirmed)?;
        review.command().status().map_err(|_|Error::Io)
    }
    /// Actual official CLI in the existing human-owned Windows console.
    /// The external fence is published before creation and remains even if
    /// the Job becomes empty. No model input, output capture or ConPTY claim.
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub fn run_external_tracked(&mut self,review:&Review,confirmed:&str)->Result<ExitStatus,Error>{
        let fence=self.begin_external(review,confirmed)?;
        self.run_tracked_reviewed(review,&fence).map(|(status,_job)|status)
    }
    #[cfg(feature="claude-windows-tracked-external-lab")]
    fn spawn_tracked_reviewed(&mut self,review:&Review,fence:&ExternalReview,capture:bool)
        ->Result<(windows_spawn::Child,crate::claude::manual::windows_atomic::TrackedJob),Error>{
        use crate::claude::manual::{windows_atomic::TrackedJob,os_identity::{self,ProcessState}};
        use windows_spawn::{Command,SpawnOptions,Stdio};
        self.check_external_fence(review,fence)?;
        let mut job=TrackedJob::create().map_err(|_|Error::Io)?;
        let mut command=Command::new(&review.exe);
        if capture!=(review.mode==Mode::AuthDiagnostic){return Err(Error::Identity);}
        command.current_dir(&review.cwd).env_clear();
        if capture{
            command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        }else{
            command.stdin(Stdio::inherit()).stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }
        for (key,value) in &review.env{command.env(key,value);}
        command.args(review.args());
        let child=command.spawn_suspended_with(SpawnOptions::new().job(job.outer()))
            .map_err(|_|Error::Uncertain)?;
        let observed=os_identity::sample_executable(child.id(),&review.exe).map_err(|_|Error::Uncertain)?;
        if observed.state==ProcessState::ZombieOrDead{return Err(Error::Uncertain);}
        job.attach(&child).map_err(|_|Error::Uncertain)?;
        // No instructions from the model or inherited credentials. Recheck
        // the exact account/workspace/binary/fence while child is suspended.
        self.check_external_fence(review,fence)?;
        self.principal.verify_process(&observed.process).map_err(|_|Error::Uncertain)?;
        job.require_single_root(child.id()).map_err(|_|Error::Uncertain)?;
        let fresh=os_identity::sample_executable(child.id(),&review.exe).map_err(|_|Error::Uncertain)?;
        if fresh!=observed{return Err(Error::Uncertain);}
        let child=child.resume().map_err(|_|Error::Uncertain)?;
        Ok((child,job))
    }
    #[cfg(feature="claude-windows-tracked-external-lab")]
    fn run_tracked_reviewed(&mut self,review:&Review,fence:&ExternalReview)
        ->Result<(ExitStatus,crate::claude::manual::windows_atomic::TrackedJob),Error>{
        let (mut child,job)=self.spawn_tracked_reviewed(review,fence,false)?;
        // This is the explicitly confirmed foreground operation, not a
        // daemon tick: the user interacts directly with the official CLI.
        let result=child.wait();
        // Always terminate remaining Job members, even when waiting failed.
        job.terminate().map_err(|_|Error::Uncertain)?;
        job.wait_empty(std::time::Duration::from_secs(5)).map_err(|_|Error::Uncertain)?;
        self.check_external_fence(review,fence)?;
        Ok((result.map_err(|_|Error::Uncertain)?,job))
    }
}

/// Native local maintenance may provision the stable fence once. The
/// normal-user foreground route never creates or deletes that file.
#[cfg(feature="claude-windows-local-access-lab")]
impl WindowsCatalog<local_access::LocalAccess>{
    pub fn provision_fixed_fence(&mut self)->Result<(),Error>{
        if self.native_only{return Err(Error::Identity);}
        self.check()?;
        let root=self.catalog.journal.root().to_owned();
        self.access.flush_store(&root)?;
        self.catalog.fault=true;
        let file=acl::create_native_file(&self.principal,&root,super::fixed_fence::NAME)?;
        let guard=super::fixed_fence::Guard::provision_with(&root,file,||{
            self.access.flush_store(&root)
        })?;
        drop(guard);
        store(&mut self.access,&root,&self.catalog.owner)?;
        // A successful explicit provisioning is the only reset here.
        self.catalog.fault=false;
        self.check()
    }
    /// Non-elevated human-only tracked foreground route. No namespace
    /// mutation while launching, waiting, or releasing a completed run.
    /// Any interruption leaves Pending; no crash-recovery shortcut.
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub fn run_external_fixed(&mut self,review:&Review,confirmed:&str)->Result<ExitStatus,Error>{
        if review.mode==Mode::AuthDiagnostic{return Err(Error::Identity);}
        self.with_fixed_run(review,confirmed,Self::run_tracked_reviewed)
    }
    /// Explicit local invocation of the documented auth-status command,
    /// not inference or terminal scraping. Only the redacted projection
    /// leaves the bounded reader. No credentials or raw JSON persist.
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub fn run_diagnostic_fixed(&mut self,review:&Review,confirmed:&str)->Result<status::Report,Error>{
        if review.mode!=Mode::AuthDiagnostic{return Err(Error::Identity);}
        self.with_fixed_run(review,confirmed,Self::run_tracked_diagnostic)?
    }
    #[cfg(feature="claude-windows-tracked-external-lab")]
    fn run_tracked_diagnostic(&mut self,review:&Review,fence:&ExternalReview)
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
    #[cfg(feature="claude-windows-tracked-external-lab")]
    fn with_fixed_run<T>(&mut self,review:&Review,confirmed:&str,
        run:impl FnOnce(&mut Self,&Review,&ExternalReview)
            ->Result<(T,crate::claude::manual::windows_atomic::TrackedJob),Error>)->Result<T,Error>{
        self.confirm_external(review,confirmed)?;
        let root=self.catalog.journal.root().to_owned();
        let mut guard=super::fixed_fence::Guard::open_idle(&root)?;
        guard.require_idle_stamp(review.idle_stamp.ok_or(Error::Missing)?)?;
        self.catalog.fault=true;
        let (binding,uptime)=self.access.restart_sample()?;
        guard.begin_recoverable(binding,uptime)?;
        self.catalog.journal.check_root().map_err(|_|Error::Uncertain)?;
        let fence=external_review(&self.catalog.journal,&self.catalog.owner)?;
        let (result,job)=run(self,review,&fence)?;
        // The Job stays owned across the user's separate release decision.
        // No release after crash, failed launch or unknown process/job.
        // A diagnostic failure may reach this point only after separate
        // proof of root exit, empty Job and completion of its reader.
        self.access.confirm_finished(&fence)?;
        job.wait_empty(std::time::Duration::from_secs(5)).map_err(|_|Error::Uncertain)?;
        self.check_external_fence(review,&fence)?;
        guard.check()?;
        guard.finish()?;
        // Keep this catalog faulted even after successful release. A new
        // process/selection must re-open the durable idle record.
        Ok(result)
    }
}

#[cfg(feature="claude-windows-tracked-external-lab")]
fn diagnostic_outcome(code:Option<i32>,signed_in:Result<status::Report,status::Error>,
    signed_out:Result<status::Report,status::Error>)->Result<status::Report,Error>{
    match code{
        Some(0)=>signed_in.map_err(|_|Error::Corrupt),
        Some(1)=>signed_out.map_err(|_|Error::Corrupt),
        _=>Err(Error::Uncertain),
    }
}

/// Narrow native-only lease. All Claude paths share claude-manual.lock;
/// no SQLite connection, product account registration, mutation of the
/// profile catalogue, managed dispatcher or administrative recovery API.
/// Trusted local desktop/foreground only. Requires existing lock from
/// offline preparation; missing or uncertain state never creates it.
#[cfg(all(feature="claude-windows-local-access-lab",feature="claude-windows-tracked-external-lab"))]
pub struct LocalCatalog{
    catalog:WindowsCatalog<local_access::LocalAccess>,
}
#[cfg(all(feature="claude-windows-local-access-lab",feature="claude-windows-tracked-external-lab"))]
impl LocalCatalog{
    pub fn inspect(root:&Path)->Result<Self,Error>{
        let access=local_access::LocalAccess::native_inspect(root,false)?;
        Ok(Self{catalog:WindowsCatalog::open_with(root,access,true,Journal::open_existing)?})
    }
    pub fn foreground(root:&Path)->Result<Self,Error>{
        let access=local_access::LocalAccess::native_inspect(root,true)?;
        let mut catalog=WindowsCatalog::open_with(root,access,true,Journal::open_existing)?;
        if !catalog.fixed_fence_ready()?{return Err(Error::Missing);}
        Ok(Self{catalog})
    }
    /// Opaque version of the committed profile metadata, not credentials.
    /// Used only to invalidate previously observed desktop diagnostics.
    pub fn catalog_stamp(&mut self)->Result<Option<[u8;32]>,Error>{
        self.catalog.check()?;
        Ok(self.catalog.catalog.committed)
    }
    pub fn fixed_fence_ready(&mut self)->Result<bool,Error>{self.catalog.fixed_fence_ready()}
    pub fn status(&mut self)->Result<Vec<ProfileStatus>,Error>{self.catalog.status()}
    pub fn preview(&mut self,id:AccountId,executable:&Path,workspace:&Path,mode:Mode,runtime:Runtime)
        ->Result<Review,Error>{self.catalog.preview(id,executable,workspace,mode,runtime)}
    pub fn preview_scoped(&mut self,id:AccountId,executable:&Path,workspace:Option<&Path>,mode:Mode,runtime:Runtime)
        ->Result<Review,Error>{self.catalog.preview_scoped(id,executable,workspace,mode,runtime)}
    pub fn auth_report(&mut self,id:AccountId,raw:&[u8],exit:i32)->Result<status::Report,Error>{
        self.catalog.auth_report(id,raw,exit)
    }
    pub fn run(mut self,review:&Review,confirmed:&str)->Result<ExitStatus,Error>{
        self.catalog.run_external_fixed(review,confirmed)
    }
    pub fn run_diagnostic(mut self,review:&Review,confirmed:&str)->Result<status::Report,Error>{
        self.catalog.run_diagnostic_fixed(review,confirmed)
    }
}

/// Read-only inventory retaining the selected store's native owner.
#[cfg(feature="claude-windows-acl-lab")]
pub struct ManagedInventory{
    owner:OwnerId,profiles:super::Profiles,root:PathBuf,principal:principal::Principal,
}
#[cfg(feature="claude-windows-acl-lab")]
impl ManagedInventory{
    pub fn check(&self,key:&AccountKey)->Result<(),Error>{
        self.principal.recheck()?;
        if key.owner!=self.owner||key.provider.as_str()!="claude"{return Err(Error::Identity);}
        acl::check_store(&self.principal,&self.root)?;
        self.profiles.select(key)?;
        self.principal.recheck()
    }
    pub fn status(&self)->Vec<ProfileStatus>{
        self.profiles.values.iter().map(|p|ProfileStatus{account:p.account.clone(),
            paths_available:self.check(&p.account).is_ok()}).collect()
    }
}
#[cfg(feature="claude-windows-acl-lab")]
impl<A:Access+Send+'static> WindowsCatalog<A>{
    /// Move the catalog into a strict managed selection, retaining the
    /// durable-store authority in the journal for its entire lifetime.
    pub fn select_managed<B:super::Authority>(mut self,key:&AccountKey,scope:&crate::Scope,
        authority:B,clock:impl FnMut()->Result<u64,Error>)
        ->Result<(super::Selection<B>,ManagedInventory),Error>{
        if self.native_only{return Err(Error::Identity);}
        self.check()?;
        if key.owner!=self.catalog.owner||scope.owner!=self.catalog.owner{return Err(Error::Identity);}
        self.profile(key.account.clone())?;
        self.catalog.profiles.require_windows_private(self.catalog.owner.clone());
        let inventory=ManagedInventory{owner:self.catalog.owner.clone(),
            profiles:self.catalog.profiles.clone(),root:self.catalog.journal.root().to_owned(),
            principal:self.principal};
        inventory.check(key)?;
        let owner=inventory.owner.clone();
        let access=std::sync::Mutex::new(self.access);
        self.catalog.journal.require_windows_flush(move |root|{
            let mut access=access.lock().map_err(|_|super::journal::Error::Io)?;
            store(&mut *access,root,&owner).map_err(|_|super::journal::Error::Io)?;
            access.flush_store(root).map_err(|_|super::journal::Error::Io)?;
            store(&mut *access,root,&owner).map_err(|_|super::journal::Error::Io)
        }).map_err(|_|Error::Uncertain)?;
        let selection=self.catalog.select(key,scope,authority,clock)?;
        inventory.check(key)?;
        Ok((selection,inventory))
    }
}

/// Recovery of existing offline maintenance operations. The caller must
/// retain the product lease. These paths never release a Pending session,
/// promote staged content, or accept an invalid committed catalogue.
#[cfg(feature="claude-windows-local-access-lab")]
pub struct MaintenanceRecovery;
#[cfg(feature="claude-windows-local-access-lab")]
impl MaintenanceRecovery{
    fn open(root:&Path,access:&mut local_access::LocalAccess)->Result<(Journal,OwnerId),Error>{
        let root=canonical(root,false)?;
        let owner=access.owner()?;
        store(access,&root,&owner)?;
        let journal=Journal::open_existing(&root).map_err(|_|Error::Busy)?;
        super::available(&journal)?;
        if checked_file(&root,&root.join(EXTERNAL))?{return Err(Error::Busy);}
        store(access,&root,&owner)?;
        journal.check_root().map_err(|_|Error::Uncertain)?;
        Ok((journal,owner))
    }
    /// Resume only an exact, intact Provisioning record. It has never
    /// admitted a fixed foreground launch. An interrupted or failed
    /// volume barrier is repeated before publishing Idle.
    pub fn resume_provisioning(root:&Path,mut access:local_access::LocalAccess)->Result<(),Error>{
        let (journal,owner)=Self::open(root,&mut access)?;
        let root=journal.root().to_owned();
        if checked_file(&root,&root.join(super::STAGING))?{return Err(Error::Uncertain);}
        let committed=super::read_catalog(&root)?;
        super::decode_catalog(&root,&owner,committed.as_deref())?;
        let mut guard=super::fixed_fence::Guard::open_provisioning(&root)?;
        let stamp=guard.provisioning_stamp();
        let mut hash=Sha256::new();
        hash.update(b"rustollama-resume-windows-provision-v1");
        hash.update(stamp);
        for value in [owner.as_str(),root.to_str().ok_or(Error::Path)?]{
            hash.update((value.len() as u64).to_le_bytes());hash.update(value.as_bytes());
        }
        if let Some(raw)=&committed{hash.update([1]);hash.update(super::fingerprint(raw));}
        else{hash.update([0]);}
        let token=hash.finalize().iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        access.confirm_maintenance_recovery("RESUME PROVISION",&token)?;
        let mut recheck=||->Result<(),Error>{
            journal.check_root().map_err(|_|Error::Uncertain)?;
            super::available(&journal)?;
            if checked_file(&root,&root.join(EXTERNAL))?||
                checked_file(&root,&root.join(super::STAGING))?||
                super::read_catalog(&root)?!=committed{return Err(Error::Uncertain);}
            store(&mut access,&root,&owner)
        };
        recheck()?;
        drop(recheck);
        guard.resume_provisioning(stamp,||access.flush_store(&root))?;
        drop(guard);
        store(&mut access,&root,&owner)?;
        Catalog::open(journal,owner)?;
        Ok(())
    }
    pub fn staging_review(root:&Path,mut access:local_access::LocalAccess)->Result<super::DiscardReview,Error>{
        let (journal,owner)=Self::open(root,&mut access)?;
        super::fixed_fence::check_idle(journal.root())?;
        let recovery=super::StagingRecovery::inspect(journal,owner)?;
        Ok(recovery.review().clone())
    }
    /// Reuse existing StagingRecovery and its exact staged/committed
    /// byte review. Install the existing durable journal callback so
    /// removal cannot be reported successful without a volume barrier.
    pub fn discard_staging(root:&Path,mut access:local_access::LocalAccess,token:&str)->Result<(),Error>{
        let (mut journal,owner)=Self::open(root,&mut access)?;
        let root=journal.root().to_owned();
        super::fixed_fence::check_idle(&root)?;
        let review=super::review_discard(&journal,&owner)?;
        if token!=review.token{return Err(Error::Identity);}
        access.confirm_maintenance_recovery("DISCARD STAGING",token)?;
        store(&mut access,&root,&owner)?;
        if checked_file(&root,&root.join(EXTERNAL))?{return Err(Error::Busy);}
        super::fixed_fence::check_idle(&root)?;
        if super::review_discard(&journal,&owner)?!=review{return Err(Error::Uncertain);}
        let callback_owner=owner.clone();
        let access=std::sync::Mutex::new(access);
        journal.require_windows_flush(move|root|{
            let mut access=access.lock().map_err(|_|super::journal::Error::Io)?;
            store(&mut *access,root,&callback_owner).map_err(|_|super::journal::Error::Io)?;
            access.flush_store(root).map_err(|_|super::journal::Error::Io)?;
            store(&mut *access,root,&callback_owner).map_err(|_|super::journal::Error::Io)
        }).map_err(|_|Error::Uncertain)?;
        let recovery=super::StagingRecovery::inspect(journal,owner)?;
        if recovery.review()!=&review{return Err(Error::Uncertain);}
        recovery.discard(token)?;
        Ok(())
    }
}

/// Separate recovery owner, never clears a marker on normal child exit.
pub struct WindowsRecovery<A:Access>{journal:Journal,owner:OwnerId,access:A,review:ExternalReview,native_only:bool}
impl<A:Access> WindowsRecovery<A>{
    pub fn inspect(root:&Path,access:A)->Result<Self,Error>{
        Self::inspect_scope(root,access,false)
    }
    fn inspect_scope(root:&Path,mut access:A,native_only:bool)->Result<Self,Error>{
        let root=canonical(root,false)?;
        let owner=access.owner()?;
        store_scoped(&mut access,&root,&owner,native_only)?;
        #[cfg(feature="claude-windows-acl-lab")]
        let journal=Journal::open_existing(&root).map_err(|_|Error::Busy)?;
        #[cfg(not(feature="claude-windows-acl-lab"))]
        let journal=Journal::open(&root).map_err(|_|Error::Busy)?;
        if native_only&&(checked_file(&root,&root.join(EXTERNAL))?||
            super::fixed_fence::pending_bytes(&root)?.is_none()){return Err(Error::Uncertain);}
        let review=external_review(&journal,&owner)?;
        store_scoped(&mut access,&root,&owner,native_only)?;
        Ok(Self{journal,owner,access,review,native_only})
    }
    pub fn review(&self)->&ExternalReview{&self.review}
    pub fn release(mut self,confirmed:&str)->Result<WindowsCatalog<A>,Error>{
        if self.native_only||confirmed!=self.review.token{return Err(Error::Identity);}
        let root=self.journal.root();
        // This legacy release API cannot clear a stable-file Pending record.
        // Crash recovery requires independent native reconciliation.
        if super::fixed_fence::pending_bytes(root)?.is_some(){return Err(Error::Uncertain);}
        store(&mut self.access,root,&self.owner)?;
        self.access.confirm_release(&self.review)?;
        if external_review(&self.journal,&self.owner)?!=self.review{return Err(Error::Uncertain);}
        store(&mut self.access,root,&self.owner)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        std::fs::remove_file(root.join(EXTERNAL)).map_err(|_|Error::Uncertain)?;
        self.access.flush_store(root)?;
        store(&mut self.access,root,&self.owner)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        if checked_file(root,&root.join(EXTERNAL))?{return Err(Error::Uncertain);}
        #[allow(unused_mut)]
        let mut catalog=Catalog::open(self.journal,self.owner)?;
        #[cfg(feature="claude-windows-acl-lab")]
        {catalog.windows_private=true;}
        #[cfg(feature="claude-windows-principal-lab")]
        let principal=principal::Principal::current()?;
        #[cfg(feature="claude-windows-principal-lab")]
        if principal.owner()!=&catalog.owner{return Err(Error::Identity);}
        Ok(WindowsCatalog{catalog,access:self.access,native_only:false,
            #[cfg(feature="claude-windows-principal-lab")]
            principal,
        })
    }
}

#[cfg(feature="claude-windows-local-access-lab")]
impl WindowsRecovery<local_access::LocalAccess>{
    /// Native-only review of the existing fixed Pending record. May run
    /// alongside product serve; does not open SQLite or authorize release.
    /// No legacy marker, managed reservation, corrupt record or staging.
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub fn inspect_fixed_native(root:&Path,foreground:bool)->Result<Self,Error>{
        let access=local_access::LocalAccess::native_inspect(root,foreground)?;
        Self::inspect_scope(root,access,true)
    }
    /// Prepare a desktop recovery handoff only after checking the actual
    /// v3 record against the current installation and uptime. The child
    /// repeats all checks and requires its own local RECOVER confirmation.
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub fn prepare_fixed_recovery(mut self)->Result<desktop::RecoveryRequest,Error>{
        if !self.native_only{return Err(Error::Identity);}
        let root=self.journal.root().to_owned();
        store_scoped(&mut self.access,&root,&self.owner,true)?;
        let (binding,uptime)=self.access.restart_sample()?;
        let guard=super::fixed_fence::Guard::open_recovery(&root,binding,uptime)?;
        if external_review(&self.journal,&self.owner)?!=self.review{return Err(Error::Uncertain);}
        drop(guard);
        desktop::RecoveryRequest::new(root,self.owner.clone(),self.review.token.clone())
    }
    /// Only a new-format fixed Pending record with demonstrably lower OS
    /// uptime on the same local installation can be recovered.
    pub fn recover_after_restart(mut self,confirmed:&str)->Result<(),Error>{
        if confirmed!=self.review.token{return Err(Error::Identity);}
        let root=self.journal.root().to_owned();
        store_scoped(&mut self.access,&root,&self.owner,self.native_only)?;
        if checked_file(&root,&root.join(EXTERNAL))?{return Err(Error::Uncertain);}
        let (binding,uptime)=self.access.restart_sample()?;
        let mut guard=super::fixed_fence::Guard::open_recovery(&root,binding,uptime)?;
        if external_review(&self.journal,&self.owner)?!=self.review{return Err(Error::Uncertain);}
        self.access.confirm_restart(&self.review)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        store_scoped(&mut self.access,&root,&self.owner,self.native_only)?;
        if external_review(&self.journal,&self.owner)?!=self.review||
            checked_file(&root,&root.join(EXTERNAL))?{return Err(Error::Uncertain);}
        let (fresh_binding,fresh_uptime)=self.access.restart_sample()?;
        if fresh_binding!=binding||fresh_uptime<uptime{return Err(Error::Uncertain);}
        guard.finish_recovery(fresh_binding,fresh_uptime)?;
        store_scoped(&mut self.access,&root,&self.owner,self.native_only)?;
        self.journal.check_root().map_err(|_|Error::Uncertain)?;
        drop(guard);
        Catalog::open(self.journal,self.owner)?;
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    fn review()->Review{
        let owner=OwnerId::parse("owner").unwrap();
        let account=account(&owner,AccountId::parse("first").unwrap()).unwrap();
        let mut r=Review{account,exe:PathBuf::from(r"C:\install\claude.exe"),
            workspace:Some(PathBuf::from(r"C:\projects\first")),cwd:PathBuf::from(r"C:\projects\first"),mode:Mode::Open,
            runtime:Runtime{system_root:PathBuf::from(r"C:\Windows"),git_bash:None},
            env:vec![("CLAUDE_CONFIG_DIR",r"C:\profiles\first\config".into())],
            sha256:[1;32],token:String::new(),root:PathBuf::from(r"C:\store"),
            catalog_stamp:Some([3;32]),idle_stamp:Some([4;32])};
        r.token=token(&r).unwrap();r
    }
    #[cfg(feature="claude-windows-tracked-external-lab")]
    #[test]
    fn diagnostic_failure_cannot_turn_termination_into_signed_out(){
        let signed_in=status::Report{login:status::Login::ReportedClaudeAi,plan:status::Plan::Max,
            identity_present:true,expiry_present:false};
        let signed_out=status::Report{login:status::Login::SignedOut,plan:status::Plan::Unknown,
            identity_present:false,expiry_present:false};
        assert_eq!(diagnostic_outcome(None,Ok(signed_in),Ok(signed_out)),Err(Error::Uncertain));
        assert_eq!(diagnostic_outcome(Some(2),Ok(signed_in),Ok(signed_out)),Err(Error::Uncertain));
        assert_eq!(diagnostic_outcome(Some(0),Ok(signed_in),Ok(signed_out)),Ok(signed_in));
        assert_eq!(diagnostic_outcome(Some(1),Ok(signed_in),Ok(signed_out)),Ok(signed_out));
        assert_eq!(diagnostic_outcome(Some(0),Err(status::Error::Malformed),Ok(signed_out)),Err(Error::Corrupt));
    }
    #[test]
    fn authentication_uses_profile_home_not_workspace(){
        let mut r=review();
        let home=Path::new(r"C:\profiles\first\home");
        assert_eq!(Mode::Open.working_directory(home,r.workspace()).unwrap(),r.workspace().unwrap());
        assert_eq!(Mode::ResumePicker.working_directory(home,r.workspace()).unwrap(),r.workspace().unwrap());
        assert!(Mode::Open.working_directory(home,None).is_err());
        assert!(Mode::ResumePicker.working_directory(home,None).is_err());
        for mode in [Mode::AuthStatus,Mode::AuthLogin,Mode::AuthLogout,Mode::AuthDiagnostic]{
            assert_eq!(mode.working_directory(home,r.workspace()).unwrap(),home);
            assert_eq!(mode.working_directory(home,None).unwrap(),home);
            r.mode=mode;
            r.cwd=home.to_owned();
            assert_eq!(r.command().get_current_dir(),Some(home));
            let original=token(&r).unwrap();
            r.cwd=r.workspace.clone().unwrap();
            assert_ne!(token(&r).unwrap(),original);
            r.cwd=home.to_owned();
            let mut account_only=r.clone();account_only.workspace=None;
            assert_ne!(token(&account_only).unwrap(),original);
        }
    }
    #[test]
    fn authentication_is_explicit_and_never_uses_api_billing_flags(){
        let base=review();
        let cases=[
            (Mode::AuthStatus,&["auth","status","--text"][..]),
            (Mode::AuthDiagnostic,&["auth","status"][..]),
            (Mode::AuthLogin,&["auth","login"][..]),
            (Mode::AuthLogout,&["auth","logout"][..]),
        ];
        let mut receipts=vec![base.token.clone()];
        for (mode,expected) in cases{
            let mut selected=base.clone();selected.mode=mode;
            selected.cwd=mode.working_directory(Path::new(r"C:\profiles\first\home"),selected.workspace()).unwrap().to_owned();
            let actual=selected.command();
            let argv=actual.get_args().collect::<Vec<_>>();
            assert_eq!(argv,expected.iter().map(|arg|std::ffi::OsStr::new(arg)).collect::<Vec<_>>());
            assert_eq!(selected.args(),expected);
            let receipt=token(&selected).unwrap();
            assert!(!receipts.contains(&receipt));
            receipts.push(receipt);
        }
    }
    #[test]
    fn exact_review_binds_account_workspace_mode_environment_and_binary(){
        let r=review();
        let mut changed=r.clone();changed.account.account=AccountId::parse("second").unwrap();
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.workspace=Some(PathBuf::from(r"C:\projects\second"));
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.mode=Mode::ResumePicker;
        assert_ne!(token(&changed).unwrap(),r.token);
        assert_eq!(changed.command().get_args().collect::<Vec<_>>(),vec![std::ffi::OsStr::new("--resume")]);
        changed=r.clone();changed.env[0].1=r"C:\profiles\second\config".into();
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.sha256=[2;32];
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.root=PathBuf::from(r"C:\other-store");
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.catalog_stamp=Some([5;32]);
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.idle_stamp=Some([6;32]);
        assert_ne!(token(&changed).unwrap(),r.token);
        changed=r.clone();changed.idle_stamp=None;
        assert_ne!(token(&changed).unwrap(),r.token);
        assert_eq!(r.command().get_args().count(),0);
    }
    #[cfg(feature="claude-windows-acl-lab")]
    #[test]
    fn recreated_account_gets_distinct_private_generation(){
        let id=AccountId::parse("first").unwrap();
        let other=AccountId::parse("second").unwrap();
        let a=profile_directory_name(&id,[7;32]).unwrap();
        assert_eq!(a.len(),72);
        assert_ne!(a,profile_directory_name(&id,[8;32]).unwrap());
        assert_ne!(a,profile_directory_name(&other,[7;32]).unwrap());
        assert!(profile_directory_name(&id,[0;32]).is_err());
    }
}
