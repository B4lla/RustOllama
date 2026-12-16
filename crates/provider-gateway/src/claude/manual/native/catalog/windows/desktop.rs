//! Native human console handoff for a trusted installed desktop. This is
//! not ConPTY, an SDK transport, a provider login grant, or a scheduler.
//! The child wrapper repeats its entire review, prompts locally, and owns
//! the persistent fence before launching the official CLI.
use super::{Error,principal::Principal,OwnerId,foreground::{Mode,Review,require_non_elevated},installation::system_root};
use super::super::{canonical,overlap,within};
use crate::claude::manual::native::{binary_sha256,status::{Report,Login,Plan}};
use std::{fs::{File,OpenOptions},os::windows::fs::{MetadataExt,OpenOptionsExt},
    path::{Path,PathBuf},time::{Duration,Instant}};
use winsafe::{self as w,co,prelude::*};

pub const REVIEW_TTL:Duration=Duration::from_secs(60);
/// Conservative age bound from console creation, not when the UI polls.
pub const DIAGNOSTIC_TTL:Duration=Duration::from_secs(120);
pub const REPORT_FLAG:&str="--confirm-interactive-report-v1";
/// Closed v1 exit-code projection. Only the pinned wrapper uses these
/// codes after native Job cleanup and local release confirmation. They
/// are neither provider exit codes nor an authorization/identity grant.
pub fn diagnostic_exit(report:Report)->Option<u8>{
    match report.login{
        Login::ReportedClaudeAi=>{
            let plan=match report.plan{
                Plan::Unknown=>0,Plan::Free=>1,Plan::Pro=>2,Plan::Max=>3,
                Plan::Ultra=>4,Plan::Team=>5,Plan::Enterprise=>6,
            };
            Some(144+plan*4+u8::from(report.identity_present)+2*u8::from(report.expiry_present))
        }
        login if report.plan==Plan::Unknown&&!report.identity_present&&!report.expiry_present=>
            match login{Login::SignedOut=>Some(128),Login::OtherMethod=>Some(129),
                Login::Unknown=>Some(130),Login::ReportedClaudeAi=>None},
        _=>None,
    }
}
fn decode_diagnostic_exit(code:u32)->Option<Report>{
    match code{
        128..=130=>Some(Report{login:match code{128=>Login::SignedOut,129=>Login::OtherMethod,_=>Login::Unknown},
            plan:Plan::Unknown,identity_present:false,expiry_present:false}),
        144..=171=>{
            let bits=code-144;
            let plan=match bits/4{
                0=>Plan::Unknown,1=>Plan::Free,2=>Plan::Pro,3=>Plan::Max,
                4=>Plan::Ultra,5=>Plan::Team,6=>Plan::Enterprise,_=>return None,
            };
            Some(Report{login:Login::ReportedClaudeAi,plan,
                identity_present:bits&1!=0,expiry_present:bits&2!=0})
        }
        _=>None,
    }
}

/// The installed application supplies the expected digest from its trusted
/// distribution metadata, never a hash entered by the model/provider.
pub struct InstalledDaemon{path:PathBuf,digest:[u8;32],_pin:File}
impl InstalledDaemon{
    pub fn open(path:&Path,digest:[u8;32])->Result<Self,Error>{
        if digest==[0;32]{return Err(Error::Identity);}
        let path=canonical(path,true)?;
        if !path.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.eq_ignore_ascii_case("ai-daemon.exe")){
            return Err(Error::Path);
        }
        let pin=OpenOptions::new().read(true).share_mode(1).custom_flags(0x0020_0000)
            .open(&path).map_err(|_|Error::Io)?;
        let meta=pin.metadata().map_err(|_|Error::Io)?;
        if !meta.is_file()||meta.file_attributes()&0x400!=0||binary_sha256(&path)?!=digest{
            return Err(Error::Identity);
        }
        Ok(Self{path,digest,_pin:pin})
    }
    fn check(&self)->Result<(),Error>{
        if binary_sha256(&self.path)?!=self.digest{return Err(Error::Uncertain);}
        Ok(())
    }
}
/// MSVC command-line argument escaping. No cmd.exe, PowerShell, batch
/// wrapper, or raw user-supplied command line. Reject control characters.
fn quote(arg:&str)->Result<String,Error>{
    if arg.chars().any(char::is_control){return Err(Error::Path);}
    let mut out=String::from("\"");
    let mut backslashes=0usize;
    for ch in arg.chars(){
        match ch{
            '\\'=>backslashes+=1,
            '"'=>{out.extend(std::iter::repeat('\\').take(backslashes*2+1));out.push('"');backslashes=0;}
            _=>{out.extend(std::iter::repeat('\\').take(backslashes));out.push(ch);backslashes=0;}
        }
    }
    out.extend(std::iter::repeat('\\').take(backslashes*2));
    out.push('"');
    Ok(out)
}
pub fn mode_name(mode:Mode)->&'static str{
    match mode{Mode::Open=>"open",Mode::ResumePicker=>"resume",Mode::AuthStatus=>"status",
        Mode::AuthLogin=>"login",Mode::AuthLogout=>"logout",Mode::AuthDiagnostic=>"diagnostic"}
}
/// One use by ownership. No Clone, no raw command builder or automatic
/// retry. This review is local metadata, not permission to skip RUN.
pub struct ConsoleRequest{root:PathBuf,review:Review,created:Instant}
impl ConsoleRequest{
    pub fn new(root:&Path,review:Review)->Result<Self,Error>{
        let root=canonical(root,false)?;
        if root!=review.root()||review.workspace().is_some_and(|path|overlap(&root,path))||within(review.executable(),&root){return Err(Error::Path);}
        let principal=Principal::current()?;
        if principal.owner()!=&review.account().owner{return Err(Error::Identity);}
        Ok(Self{root,review,created:Instant::now()})
    }
    pub fn account(&self)->&str{self.review.account().account.as_str()}
    pub fn mode(&self)->Mode{self.review.mode()}
    pub fn executable(&self)->&Path{self.review.executable()}
    pub fn workspace(&self)->Option<&Path>{self.review.workspace()}
    pub fn working_directory(&self)->&Path{self.review.working_directory()}
    pub fn args(&self)->&'static [&'static str]{self.review.args()}
    pub fn executable_sha256(&self)->[u8;32]{self.review.executable_sha256()}
    pub fn catalog_stamp(&self)->Option<[u8;32]>{self.review.catalog_stamp()}
    pub fn expired(&self)->bool{self.created.elapsed()>=REVIEW_TTL}
    /// Trusted desktop calls only from its explicit local launch action.
    /// The separate console is still inert until the user types RUN.
    /// No inherited stdin/out/err, environment credentials, handles, shell
    /// interpolation or elevation. Return immediately with the retained
    /// wrapper handle; its exit is not proof of provider authentication.
    pub fn open_console(self,daemon:&InstalledDaemon)->Result<ConsoleProcess,Error>{
        if self.expired(){return Err(Error::Uncertain);}
        require_non_elevated()?;
        let principal=Principal::current()?;
        if principal.owner()!=&self.review.account().owner{return Err(Error::Identity);}
        if within(&daemon.path,&self.root)||self.review.workspace().is_some_and(|path|within(&daemon.path,path))||
            daemon.path==self.review.executable(){return Err(Error::Path);}
        daemon.check()?;
        let exe=daemon.path.to_str().ok_or(Error::Path)?;
        let root=self.root.to_str().ok_or(Error::Path)?;
        let provider=self.review.executable().to_str().ok_or(Error::Path)?;
        let workspace=match self.review.workspace(){Some(path)=>path.to_str().ok_or(Error::Path)?,None=>"-"};
        let mode=self.mode();
        let flag=if mode==Mode::AuthDiagnostic{REPORT_FLAG}else{"--confirm-interactive"};
        let args=[exe,"lab-claude-win-run",root,self.account(),provider,workspace,
            mode_name(mode),self.review.token(),flag];
        open_wrapper(daemon,&args,Some(mode),self.created,&principal)
    }
}

/// A reviewed store-level recovery, deliberately independent of a provider
/// account selection. Cannot run the provider or remove a legacy marker.
pub struct RecoveryRequest{root:PathBuf,owner:OwnerId,token:String,created:Instant}
impl RecoveryRequest{
    pub(super) fn new(root:PathBuf,owner:OwnerId,token:String)->Result<Self,Error>{
        if token.len()!=64||!token.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){
            return Err(Error::Identity);
        }
        let principal=Principal::current()?;
        if principal.owner()!=&owner||canonical(&root,false)?!=root{return Err(Error::Identity);}
        Ok(Self{root,owner,token,created:Instant::now()})
    }
    pub fn store(&self)->&Path{&self.root}
    pub fn token(&self)->&str{&self.token}
    pub fn expired(&self)->bool{self.created.elapsed()>=REVIEW_TTL}
    pub fn open_console(self,daemon:&InstalledDaemon)->Result<ConsoleProcess,Error>{
        if self.expired(){return Err(Error::Uncertain);}
        require_non_elevated()?;
        let principal=Principal::current()?;
        if principal.owner()!=&self.owner{return Err(Error::Identity);}
        if within(&daemon.path,&self.root){return Err(Error::Path);}
        let exe=daemon.path.to_str().ok_or(Error::Path)?;
        let root=self.root.to_str().ok_or(Error::Path)?;
        let args=[exe,"lab-claude-win-fence-recover",root,&self.token,"--confirm-restart"];
        open_wrapper(daemon,&args,None,self.created,&principal)
    }
}
/// Common pinned wrapper launch; only closed reviewed request types can
/// reach this helper. Recovery never decodes provider diagnostic codes.
fn open_wrapper(daemon:&InstalledDaemon,args:&[&str],mode:Option<Mode>,created:Instant,principal:&Principal)
    ->Result<ConsoleProcess,Error>{
        require_non_elevated()?;
        principal.recheck()?;daemon.check()?;
        let exe=daemon.path.to_str().ok_or(Error::Path)?;
        let line=args.iter().map(|arg|quote(arg)).collect::<Result<Vec<_>,_>>()?.join(" ");
        if line.encode_utf16().count()>=32767{return Err(Error::Path);}
        // Fresh environment of the wrapper, not of Claude. The wrapper
        // independently builds the reviewed provider environment.
        let system=system_root()?;
        let system_str=system.to_str().ok_or(Error::Path)?;
        let system32=system.join("System32");
        let system_path=std::env::join_paths([&system32,&system]).map_err(|_|Error::Path)?;
        let system_path=system_path.to_str().ok_or(Error::Path)?;
        let env=vec![("PATH",system_path),("SystemRoot",system_str),("WINDIR",system_str)];
        let cwd=daemon.path.parent().and_then(Path::to_str).ok_or(Error::Path)?;
        principal.recheck()?;daemon.check()?;
        if created.elapsed()>=REVIEW_TTL{return Err(Error::Uncertain);}
        let mut startup=w::STARTUPINFO::default();
        let started=Instant::now();
        let process=w::CreateProcess(Some(exe),Some(&line),None,None,false,
            co::CREATE::NEW_CONSOLE,Some(env),Some(cwd),&mut startup).map_err(|_|Error::Io)?;
        Ok(ConsoleProcess{process,mode,started})
}
/// Only a retained native process handle, no PID-based adoption, kill,
/// terminal access, or session success inference.
pub struct ConsoleProcess{process:w::guard::CloseHandlePiGuard,mode:Option<Mode>,started:Instant}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ConsoleState{
    WaitingForExit,WrapperExited(u32),
    /// Remaining lifetime measured from original launch. UI must expire
    /// the projection and invalidate it on any account/selection change.
    DiagnosticCompleted{report:Report,remaining:Duration},
    DiagnosticUnavailable,
}
impl ConsoleProcess{
    pub fn poll(&self)->Result<ConsoleState,Error>{
        match self.process.hProcess.WaitForSingleObject(Some(0)).map_err(|_|Error::Io)?{
            co::WAIT::TIMEOUT=>Ok(ConsoleState::WaitingForExit),
            co::WAIT::OBJECT_0=>{
                let code=self.process.hProcess.GetExitCodeProcess().map_err(|_|Error::Io)?;
                if self.mode!=Some(Mode::AuthDiagnostic){return Ok(ConsoleState::WrapperExited(code));}
                Ok(diagnostic_completion(code,self.started.elapsed()))
            }
            _=>Err(Error::Uncertain),
        }
    }
}
fn diagnostic_completion(code:u32,age:Duration)->ConsoleState{
    match (decode_diagnostic_exit(code),DIAGNOSTIC_TTL.checked_sub(age)){
        (Some(report),Some(remaining)) if !remaining.is_zero()=>ConsoleState::DiagnosticCompleted{report,remaining},
        _=>ConsoleState::DiagnosticUnavailable,
    }
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn exact_windows_argument_encoding(){
        assert_eq!(quote("").unwrap(),"\"\"");
        assert_eq!(quote(r"C:\Program Files\Rust AI\").unwrap(), "\"C:\\Program Files\\Rust AI\\\\\"");
        assert_eq!(quote("a\"b").unwrap(),"\"a\\\"b\"");
        assert!(quote("a\nb").is_err());
    }
    #[test]
    fn diagnostic_exit_projection_is_closed_and_canonical(){
        for code in 0..=255u32{
            if let Some(report)=decode_diagnostic_exit(code){
                assert_eq!(diagnostic_exit(report),Some(code as u8));
            }else{
                assert!(!(128..=130).contains(&code)&&!(144..=171).contains(&code));
            }
        }
        assert_eq!(decode_diagnostic_exit(0xC0000005),None);
        assert_eq!(diagnostic_exit(Report{login:Login::SignedOut,plan:Plan::Max,
            identity_present:false,expiry_present:false}),None);
        assert_eq!(diagnostic_completion(128,DIAGNOSTIC_TTL),ConsoleState::DiagnosticUnavailable);
        assert!(matches!(diagnostic_completion(128,Duration::from_secs(1)),
            ConsoleState::DiagnosticCompleted{report:Report{login:Login::SignedOut,..},..}));
    }
    #[test]
    fn fixed_modes_match_existing_cli(){
        assert_eq!(mode_name(Mode::AuthLogin),"login");
        assert_eq!(mode_name(Mode::AuthLogout),"logout");
        assert_eq!(mode_name(Mode::AuthStatus),"status");
        assert_eq!(mode_name(Mode::AuthDiagnostic),"diagnostic");
    }
}

/// One-shot product catalogue child, not an interactive Claude console.
/// Uses the same installed-daemon hash/file pin as the native wrapper.
/// No provider command, shell, inherited credential environment or elevation.
#[cfg(feature="windows-product-ipc")]
impl InstalledDaemon{
    pub fn path(&self)->&Path{&self.path}
    pub fn recheck(&self)->Result<(),Error>{self.check()}
    pub fn start_catalogue_child(&self,root:&Path,installation:[u8;32],boundary_confirmed:bool)
        ->Result<tokio::process::Child,Error>{
        use std::{process::{Command,Stdio},os::windows::process::CommandExt};
        use crate::claude::manual::os_identity;
        if installation==[0;32]||!boundary_confirmed{return Err(Error::Identity);}
        require_non_elevated()?;
        let principal=Principal::current()?;
        let root=super::canonical_product_store(&principal,root)?;
        let ui=canonical(&std::env::current_exe().map_err(|_|Error::Io)?,true)?;
        if within(&self.path,&root)||within(&ui,&root){return Err(Error::Path);}
        let expected=os_identity::sample_executable(std::process::id(),&ui).map_err(|_|Error::Identity)?.process;
        principal.verify_process(&expected)?;
        let installation=installation.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let system=system_root()?;
        let path=std::env::join_paths([system.join("System32"),system.clone()]).map_err(|_|Error::Path)?;
        let mut cmd=Command::new(&self.path);
        cmd.arg("lab-win-product-catalogue-child").arg(&root).arg(installation)
            .arg(expected.pid.to_string()).arg(expected.start_identity.to_string()).arg(&ui)
            .arg("--confirm-independent-backup-boundary-v1")
            .current_dir(self.path.parent().ok_or(Error::Path)?)
            .env_clear().env("SystemRoot",&system).env("WINDIR",&system).env("PATH",path)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
            .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        principal.recheck()?;self.check()?;
        // Never force-kill a child during credential anchor startup. The
        // child consumes one request, with a bounded listener lifetime.
        tokio::process::Command::from(cmd).kill_on_drop(false).spawn().map_err(|_|Error::Io)
    }
}

/// Local maintenance review. The wrapper reopens the suspended product
/// host and checks canonical history before any native mutation.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ProfileMaintenance{Create,Forget}
pub struct MaintenanceRequest{
    root:PathBuf,owner:OwnerId,account:crate::AccountId,kind:ProfileMaintenance,created:Instant,
}
impl MaintenanceRequest{
    pub(super) fn new(root:&Path,account:crate::AccountId,kind:ProfileMaintenance)->Result<Self,Error>{
        let principal=Principal::current()?;
        let root=super::canonical_product_store(&principal,root)?;
        Ok(Self{root,owner:principal.owner().clone(),account,kind,created:Instant::now()})
    }
    pub fn store(&self)->&Path{&self.root}
    pub fn account(&self)->&str{self.account.as_str()}
    pub fn kind(&self)->ProfileMaintenance{self.kind}
    pub fn expired(&self)->bool{self.created.elapsed()>=REVIEW_TTL}
    pub fn open_console(self,daemon:&InstalledDaemon,installation:[u8;32])->Result<ConsoleProcess,Error>{
        if self.expired()||installation==[0;32]{return Err(Error::Uncertain);}
        let principal=Principal::current()?;
        if principal.owner()!=&self.owner||within(&daemon.path,&self.root){return Err(Error::Identity);}
        super::verify_product_store(&principal,&self.root)?;
        let install=installation.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("");
        let command=match self.kind{ProfileMaintenance::Create=>"lab-win-product-create-profile",ProfileMaintenance::Forget=>"lab-win-product-forget-profile"};
        let args=[daemon.path.to_str().ok_or(Error::Path)?,command,self.root.to_str().ok_or(Error::Path)?,&install,self.account(),"--confirm-independent-backup-boundary-v1"];
        open_wrapper(daemon,&args,None,self.created,&principal)
    }
}
