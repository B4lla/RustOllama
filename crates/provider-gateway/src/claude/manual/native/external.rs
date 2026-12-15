//! Linux operator-only preview and direct foreground invocation of the external CLI.
//! Not the managed native session launcher. No shell execution of preview text,
//! prompt forwarding, credentials, capture, automatic retry or routing.
//! The offline CLI and shared product use the same foreground owner.
use super::{Error,binary_sha256,status::ExternalPaths};
use std::{io::{self,IsTerminal},path::{Path,PathBuf},process::{Child,Command}};
use super::catalog::{self,Catalog};
use crate::AccountKey;

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum Mode{Open,ResumePicker,AuthStatus,AuthLogin,AuthLogout}
impl Mode{
    /// Closed official CLI grammar; no caller-supplied flags, prompts or tokens.
    pub fn parse(value:&str)->Option<Self>{
        match value{
            "open"=>Some(Self::Open),"resume"=>Some(Self::ResumePicker),
            "auth-status"=>Some(Self::AuthStatus),"auth-login"=>Some(Self::AuthLogin),
            "auth-logout"=>Some(Self::AuthLogout),_=>None,
        }
    }
    fn args(self)->&'static [&'static str]{
        match self{
            Self::Open=>&[],Self::ResumePicker=>&["--resume"],
            Self::AuthStatus=>&["auth","status","--text"],
            Self::AuthLogin=>&["auth","login"],Self::AuthLogout=>&["auth","logout"],
        }
    }
    fn suffix(self)->&'static str{
        match self{
            Self::Open=>"",Self::ResumePicker=>" --resume",
            Self::AuthStatus=>" auth status --text",
            Self::AuthLogin=>" auth login",Self::AuthLogout=>" auth logout",
        }
    }
    /// Code 1 for auth status is a native signed-out report, not a
    /// launcher failure. Neither code constitutes verified identity.
    pub fn completed(self,code:Option<i32>)->bool{
        code==Some(0)||(self==Self::AuthStatus&&code==Some(1))
    }
}
pub struct Preview{command:String,sha256:[u8;32],paths:ExternalPaths,exe:PathBuf,workspace:PathBuf,mode:Mode}
fn quote(path:&Path)->Result<String,Error>{
    let s=path.to_str().ok_or(Error::Path)?;
    if s.is_empty()||s.chars().any(char::is_control){return Err(Error::Path);}
    // POSIX single-quote concatenation; no substitution, shell metacharacter
    // interpretation or user-provided flags. Non-UTF8 paths fail closed.
    Ok(format!("'{}'",s.replace('\'',"'\\''")))
}
impl Preview{
    pub(super) fn new(paths:ExternalPaths,exe:&Path,workspace:&Path,mode:Mode)->Result<Self,Error>{
        let sha256=binary_sha256(exe)?;
        let cmd=format!(
            r#"(cd -- {} && /usr/bin/env -i PATH=/usr/local/bin:/usr/bin:/bin TERM="${{TERM:-xterm}}" HOME={} CLAUDE_CONFIG_DIR={} TMPDIR={} {}{})"#,
            quote(workspace)?,quote(&paths.home)?,quote(&paths.config)?,quote(&paths.temp)?,quote(exe)?,
            mode.suffix());
        Ok(Self{command:cmd,sha256,paths,exe:exe.to_owned(),workspace:workspace.to_owned(),mode})
    }
    /// Only an explicit foreground operator path may construct this command.
    /// No stdin/stdout redirection, shell, prompt, login options or automatic
    /// request. Official auth commands run in the user's own terminal.
    /// Caller retains catalog/instance leases for the direct child.
    /// This does not contain descendants or prove release after child exit.
    pub fn foreground_command(&self,confirmed_hash:&str)->Result<Command,Error>{
        if self.sha256_hex()!=confirmed_hash||binary_sha256(&self.exe)?!=self.sha256{
            return Err(Error::Changed);
        }
        let mut command=Command::new(&self.exe);
        command.current_dir(&self.workspace).env_clear()
            .env("PATH","/usr/local/bin:/usr/bin:/bin")
            .env("TERM",std::env::var_os("TERM").filter(|s|!s.is_empty()).unwrap_or_else(||"xterm".into()))
            .env("HOME",&self.paths.home).env("CLAUDE_CONFIG_DIR",&self.paths.config)
            .env("TMPDIR",&self.paths.temp);
        command.args(self.mode.args());
        Ok(command)
    }
    /// Private operator output, not a model-facing tool or automatic command.
    pub fn command(&self)->&str{&self.command}
    pub fn sha256_hex(&self)->String{
        self.sha256.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")
    }
}
/// The exact native catalog lease is retained across review, fence
/// publication and direct child observation. No new launcher or broker.
#[derive(Debug)]
pub enum RunError{
    Catalog(catalog::Error),
    Native(Error),
    NotTerminal,
    /// Fence publication may have taken effect even if it reported failure.
    Fence(catalog::Error),
    Spawn(io::Error),
    Wait(io::Error),
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub struct DirectExit{
    pub mode:Mode,
    pub code:Option<i32>,
}
impl DirectExit{
    pub fn completed(&self)->bool{self.mode.completed(self.code)}
}
pub struct PreparedRun{
    catalog:Catalog,
    account:AccountKey,
    preview:Preview,
}
impl PreparedRun{
    pub fn new(catalog:Catalog,account:AccountKey,executable:&Path,workspace:&Path,mode:Mode)
        ->Result<Self,RunError>{
        let preview=catalog.external_launch_preview(&account,executable,workspace,mode)
            .map_err(RunError::Catalog)?;
        Ok(Self{catalog,account,preview})
    }
    pub fn sha256_hex(&self)->String{self.preview.sha256_hex()}
    pub fn mode(&self)->Mode{self.preview.mode}
    pub fn start(mut self,confirmed_hash:&str)->Result<ForegroundRun,RunError>{
        if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
            return Err(RunError::NotTerminal);
        }
        let mut command=self.preview.foreground_command(confirmed_hash).map_err(RunError::Native)?;
        self.catalog.begin_external_run(&self.account).map_err(RunError::Fence)?;
        let child=command.spawn().map_err(RunError::Spawn)?;
        Ok(ForegroundRun{_catalog:self.catalog,child,mode:self.preview.mode})
    }
}
/// Dropping this value does not prove child or descendant release. The
/// durable external fence remains even after wait, error or cancellation.
pub struct ForegroundRun{
    _catalog:Catalog,
    child:Child,
    mode:Mode,
}
impl ForegroundRun{
    pub fn try_wait(&mut self)->Result<Option<DirectExit>,RunError>{
        self.child.try_wait().map(|status|status.map(|s|DirectExit{mode:self.mode,code:s.code()}))
            .map_err(RunError::Wait)
    }
    pub fn wait(mut self)->Result<DirectExit,RunError>{
        self.child.wait().map(|s|DirectExit{mode:self.mode,code:s.code()}).map_err(RunError::Wait)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    #[test]
    fn foreground_command_has_fixed_args_and_no_inherited_credentials(){
        use std::{fs,os::unix::fs::PermissionsExt};
        let d=tempfile::tempdir().unwrap();
        let base=fs::canonicalize(d.path()).unwrap();
        let exe=base.join("claude fixture");fs::write(&exe,b"fixture").unwrap();
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700)).unwrap();
        let paths=ExternalPaths{home:base.join("home"),config:base.join("home/config"),temp:base.join("home/temp")};
        let preview=Preview::new(paths,&exe,&base,Mode::ResumePicker).unwrap();
        assert!(preview.foreground_command(&"0".repeat(64)).is_err());
        let command=preview.foreground_command(&preview.sha256_hex()).unwrap();
        assert_eq!(command.get_program(),exe.as_os_str());
        assert_eq!(command.get_current_dir(),Some(base.as_path()));
        assert_eq!(command.get_args().collect::<Vec<_>>(),vec![std::ffi::OsStr::new("--resume")]);
        let env=command.get_envs().map(|(k,_)|k.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(env.len(),5);
        for key in ["PATH","TERM","HOME","CLAUDE_CONFIG_DIR","TMPDIR"]{assert!(env.iter().any(|k|k==key));}
        fs::write(&exe,b"changed").unwrap();
        assert!(preview.foreground_command(&preview.sha256_hex()).is_err());
    }
    #[test]
    fn official_auth_commands_are_closed_and_status_one_is_not_identity(){
        use std::{fs,os::unix::fs::PermissionsExt};
        let d=tempfile::tempdir().unwrap();
        let base=fs::canonicalize(d.path()).unwrap();
        let exe=base.join("claude");fs::write(&exe,b"fixture").unwrap();
        fs::set_permissions(&exe,fs::Permissions::from_mode(0o700)).unwrap();
        for (mode,argv) in [
            (Mode::AuthStatus,vec!["auth","status","--text"]),
            (Mode::AuthLogin,vec!["auth","login"]),
            (Mode::AuthLogout,vec!["auth","logout"]),
        ]{
            let paths=ExternalPaths{home:base.join("home"),config:base.join("home/config"),temp:base.join("home/temp")};
            let preview=Preview::new(paths,&exe,&base,mode).unwrap();
            let command=preview.foreground_command(&preview.sha256_hex()).unwrap();
            assert_eq!(command.get_args().collect::<Vec<_>>(),
                argv.iter().map(|s|std::ffi::OsStr::new(s)).collect::<Vec<_>>());
            assert!(mode.completed(Some(0)));
            assert_eq!(mode.completed(Some(1)),mode==Mode::AuthStatus);
            assert!(!mode.completed(None));
        }
        assert_eq!(Mode::parse("auth-login"),Some(Mode::AuthLogin));
        assert!(Mode::parse("auth-login --console").is_none());
        assert!(Mode::parse("--print").is_none());
    }
    #[test]
    fn shell_quote_does_not_interpret_path_characters(){
        assert_eq!(quote(Path::new("/a b/o'neil/$HOME")).unwrap(),r"'/a b/o'\''neil/$HOME'");
        assert!(quote(Path::new("/a\nb")).is_err());
    }
}
