//! Official executable verification from #24. Holds the disk file against
//! write/delete; no network, spawn, inherited PATH or credential access.
use super::{Error};
use super::super::canonical;
use crate::claude::manual::native::binary_sha256;
use std::{fs::{File,OpenOptions},os::windows::fs::{MetadataExt,OpenOptionsExt},path::{Path,PathBuf}};
use verifysign::{CodeSignVerifier,Name,Revocation,VerifyPolicy};
use winsafe as w;

const ANTHROPIC:&str="Anthropic, PBC";
const MICROSOFT:&str="Microsoft Corporation";
fn claude_publisher(name:&Name)->bool{
    name.common_name.as_deref()==Some(ANTHROPIC)&&name.organization.as_deref()==Some(ANTHROPIC)
}
fn microsoft_publisher(name:&Name)->bool{
    name.organization.as_deref()==Some(MICROSOFT)&&
        matches!(name.common_name.as_deref(),Some("Microsoft Windows"|"Microsoft Corporation"|"Microsoft Windows Publisher"))
}
/// Hold the existing regular file against write/delete during hashing and
/// OS trust verification. This is a disk-file pin, not a loaded-image proof.
pub struct VerifiedBinary{
    path:PathBuf,hash:[u8;32],_file:File,
}
impl VerifiedBinary{
    fn verify(path:&Path,accept:fn(&Name)->bool)->Result<Self,Error>{
        let path=canonical(path,true)?;
        let mut options=OpenOptions::new();
        // FILE_SHARE_READ only; fail closed if an updater already owns
        // write/delete access. No reparse target or inherited path lookup.
        let file=options.read(true).share_mode(1).custom_flags(0x0020_0000)
            .open(&path).map_err(|_|Error::Path)?;
        let meta=file.metadata().map_err(|_|Error::Io)?;
        if !meta.is_file()||meta.file_attributes()&0x400!=0{return Err(Error::Path);}
        let before=binary_sha256(&path)?;
        // Cache-only chain revocation check. Missing cached evidence is
        // failure; do not silently downgrade policy or allow network calls.
        let verifier=CodeSignVerifier::new(VerifyPolicy::new()
            .revocation(Revocation::Chain).allow_network(false)).map_err(|_|Error::Identity)?;
        let context=verifier.verify_file(&path).map_err(|_|Error::Identity)?;
        if !accept(&context.subject_name()){return Err(Error::Identity);}
        if binary_sha256(&path)?!=before{return Err(Error::Uncertain);}
        Ok(Self{path,hash:before,_file:file})
    }
    pub fn claude(path:&Path)->Result<Self,Error>{Self::verify(path,claude_publisher)}
    pub fn sha256(&self)->[u8;32]{self.hash}
    pub fn path(&self)->&Path{&self.path}
    pub fn recheck(&self)->Result<(),Error>{
        if binary_sha256(&self.path)?!=self.hash{return Err(Error::Uncertain);}
        Ok(())
    }
}
/// OS system directory, not %WINDIR%, PATH, registry input or a caller flag.
pub fn system_root()->Result<PathBuf,Error>{
    let system=std::fs::canonicalize(w::GetSystemDirectory().map_err(|_|Error::Identity)?)
        .map_err(|_|Error::Path)?;
    if !system.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.eq_ignore_ascii_case("System32")){
        return Err(Error::Path);
    }
    let root=system.parent().ok_or(Error::Path)?;
    canonical(root,false).map_err(Into::into)
}

/// Pin all binaries required by the reviewed native launch. No shell
/// execution and no unsigned optional Bash fallback.
pub struct Installation {
    pub claude: VerifiedBinary,
    cmd: VerifiedBinary,
    powershell: VerifiedBinary,
    root: PathBuf,
}
impl Installation {
    pub fn verify(executable: &Path) -> Result<Self,Error> {
        let root=system_root()?;
        let cmd=VerifiedBinary::verify(&root.join("System32").join("cmd.exe"),microsoft_publisher)?;
        let powershell=VerifiedBinary::verify(&root.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"),microsoft_publisher)?;
        let claude=VerifiedBinary::claude(executable)?;
        let result=Self{claude,cmd,powershell,root};
        result.recheck()?;
        Ok(result)
    }
    pub fn system_root(&self)->&Path{&self.root}
    pub fn recheck(&self)->Result<(),Error>{
        if system_root()?!=self.root{return Err(Error::Uncertain);}
        self.claude.recheck()?;self.cmd.recheck()?;self.powershell.recheck()
    }
}
