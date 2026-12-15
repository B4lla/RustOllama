//! Native human console handoff for a trusted installed desktop. This is
//! not ConPTY, an SDK transport, a provider login grant, or a scheduler.
//! The child wrapper repeats its entire review, prompts locally, and owns
//! the persistent fence before launching the official CLI.
use super::{Error,Mode,Review,canonical,overlap,within,principal::Principal,
    local_access::{require_non_elevated,system_root}};
use crate::claude::manual::native::binary_sha256;
use std::{fs::{File,OpenOptions},os::windows::fs::{MetadataExt,OpenOptionsExt},
    path::{Path,PathBuf},time::{Duration,Instant}};
use winsafe::{self as w,co,prelude::*};

pub const REVIEW_TTL:Duration=Duration::from_secs(60);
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
        if overlap(&root,review.workspace())||within(review.executable(),&root){return Err(Error::Path);}
        let principal=Principal::current()?;
        if principal.owner()!=&review.account().owner{return Err(Error::Identity);}
        Ok(Self{root,review,created:Instant::now()})
    }
    pub fn account(&self)->&str{self.review.account().account.as_str()}
    pub fn mode(&self)->Mode{self.review.mode()}
    pub fn executable(&self)->&Path{self.review.executable()}
    pub fn workspace(&self)->&Path{self.review.workspace()}
    pub fn args(&self)->&'static [&'static str]{self.review.args()}
    pub fn executable_sha256(&self)->[u8;32]{self.review.executable_sha256()}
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
        if within(&daemon.path,&self.root)||within(&daemon.path,self.review.workspace())||
            daemon.path==self.review.executable(){return Err(Error::Path);}
        daemon.check()?;
        let exe=daemon.path.to_str().ok_or(Error::Path)?;
        let root=self.root.to_str().ok_or(Error::Path)?;
        let provider=self.review.executable().to_str().ok_or(Error::Path)?;
        let workspace=self.review.workspace().to_str().ok_or(Error::Path)?;
        let args=[exe,"lab-claude-win-run",root,self.account(),provider,workspace,
            mode_name(self.mode()),self.review.token(),"--confirm-interactive"];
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
        if self.expired(){return Err(Error::Uncertain);}
        let mut startup=w::STARTUPINFO::default();
        let process=w::CreateProcess(Some(exe),Some(&line),None,None,false,
            co::CREATE::NEW_CONSOLE,Some(env),Some(cwd),&mut startup).map_err(|_|Error::Io)?;
        Ok(ConsoleProcess{process})
    }
}
/// Only a retained native process handle, no PID-based adoption, kill,
/// terminal access, or session success inference.
pub struct ConsoleProcess{process:w::guard::CloseHandlePiGuard}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum ConsoleState{WaitingForExit,WrapperExited(u32)}
impl ConsoleProcess{
    pub fn poll(&self)->Result<ConsoleState,Error>{
        match self.process.hProcess.WaitForSingleObject(Some(0)).map_err(|_|Error::Io)?{
            co::WAIT::TIMEOUT=>Ok(ConsoleState::WaitingForExit),
            co::WAIT::OBJECT_0=>Ok(ConsoleState::WrapperExited(
                self.process.hProcess.GetExitCodeProcess().map_err(|_|Error::Io)?)),
            _=>Err(Error::Uncertain),
        }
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
    fn fixed_modes_match_existing_cli(){
        assert_eq!(mode_name(Mode::AuthLogin),"login");
        assert_eq!(mode_name(Mode::AuthLogout),"logout");
        assert_eq!(mode_name(Mode::AuthStatus),"status");
        assert_eq!(mode_name(Mode::AuthDiagnostic),"diagnostic");
    }
}
