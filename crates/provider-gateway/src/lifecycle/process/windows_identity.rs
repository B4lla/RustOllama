//! Windows local principal and private-profile ACL review. The only
//! subprocess is a fixed read-only Windows PowerShell probe, not a generic
//! command runner. No elevation, ACL changes, token export or shell input.
//! Trust boundary: installed Windows system binaries, SYSTEM and local
//! Administrators; other code under the same user remains trusted.
use super::{Error,hash_file};
use crate::{lifecycle::Digest,codex::{anchor_store::Protection,profile_journal}};
use sha2::{Digest as _,Sha256};
use std::{fs::{self,File},io::Read,os::windows::fs::MetadataExt,path::{Path,PathBuf},
 process::{Command,Stdio},time::{Duration,Instant}};
use serde::Deserialize;

const REPARSE:u32=0x400;
const PROBE:&str=r#"
$ErrorActionPreference='Stop'
$identity=[System.Security.Principal.WindowsIdentity]::GetCurrent()
$sid=$identity.User.Value
if($identity.IsSystem -or $identity.IsAnonymous){throw 'principal'}
$p=$env:RUST_AI_ACL_PATH
$kind=$env:RUST_AI_ACL_KIND
if($kind -eq 'identity'){[Console]::Write($sid);exit 0}
$item=Get-Item -LiteralPath $p -Force
if(($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0){throw 'reparse'}
$acl=Get-Acl -LiteralPath $p
$owner=$acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
$allowed=@($sid,'S-1-5-18','S-1-5-32-544')
if($owner -ne $sid){throw 'owner'}
if($kind -eq 'root' -and -not $acl.AreAccessRulesProtected){throw 'inheritance'}
$raw=[System.Security.AccessControl.RawSecurityDescriptor]::new($acl.Sddl)
if($null -eq $raw.DiscretionaryAcl){throw 'null dacl'}
$full=$false
foreach($rule in $acl.GetAccessRules($true,$true,[System.Security.Principal.SecurityIdentifier])){
 if($rule.AccessControlType -ne [System.Security.AccessControl.AccessControlType]::Allow){throw 'deny'}
 if($allowed -notcontains $rule.IdentityReference.Value){throw 'other principal'}
 if($rule.IdentityReference.Value -eq $sid -and
   ($rule.FileSystemRights -band [System.Security.AccessControl.FileSystemRights]::FullControl) -eq [System.Security.AccessControl.FileSystemRights]::FullControl -and
   ($rule.PropagationFlags -band [System.Security.AccessControl.PropagationFlags]::InheritOnly) -eq 0){$full=$true}
}
if(-not $full){throw 'rights'}
# Reject object/callback/conditional/unknown ACE types rather than silently
# accepting an access rule that GetAccessRules cannot represent.
foreach($ace in $raw.DiscretionaryAcl){
 if($ace.AceType -ne [System.Security.AccessControl.AceType]::AccessAllowed){throw 'ace type'}
}
[Console]::Write((@{sid=$sid;directory=[bool]$item.PSIsContainer;protected=[bool]$acl.AreAccessRulesProtected}|ConvertTo-Json -Compress))
"#;
fn canonical(p:&Path)->Result<PathBuf,Error>{
    if !p.is_absolute(){return Err(Error::Path);}
    let canon=fs::canonicalize(p).map_err(|_|Error::Path)?;
    if canon!=p || fs::symlink_metadata(p).map_err(|_|Error::Path)?.file_attributes()&REPARSE!=0 {
        return Err(Error::Path);
    }
    Ok(canon)
}
fn ps_path(p:&Path)->Result<String,Error>{
    let s=p.to_str().ok_or(Error::Path)?;
    let s=s.strip_prefix(r"\\?\").unwrap_or(s);
    let b=s.as_bytes();
    if b.len()<3 || !b[0].is_ascii_alphabetic() || b[1]!=b':' || b[2]!=b'\\' || s.contains('\0') {
        return Err(Error::Path);
    }
    Ok(s.into())
}
fn valid_sid(s:&str)->bool{
    if s.len()>184 { return false; }
    let parts:Vec<_>=s.split('-').collect();
    // Local/domain accounts and Entra ID account SIDs. Reject system,
    // built-in groups, incomplete or non-canonical numeric components.
    let prefix=matches!(parts.as_slice(),["S","1","5","21",_,_,_,_] | ["S","1","12","1",_,_,_,_]);
    prefix && parts[2..].iter().all(|v|v.parse::<u32>().is_ok_and(|n|n.to_string()==*v))
}
#[derive(Deserialize)]
struct Report { sid:String,directory:bool,protected:bool }

/// Explicit trusted installation pin; caller must independently verify the
/// system executable and Windows directory against deployment policy.
#[derive(Clone)]
pub struct Principal {
    powershell:PathBuf, system_root:PathBuf, digest:Digest, sid:String,
}
impl Principal {
    pub fn open(system_root:&Path,powershell_digest:Digest,expected_sid:&str)->Result<Self,Error>{
        let root=canonical(system_root)?;
        let powershell=canonical(&root.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe"))?;
        if powershell_digest==[0;32] || !valid_sid(expected_sid) || hash_file(&powershell)?!=powershell_digest{
            return Err(Error::Review);
        }
        let this=Self{powershell,system_root:root,digest:powershell_digest,sid:expected_sid.into()};
        this.revalidate()?;
        Ok(this)
    }
    fn probe(&self,path:Option<&Path>,kind:&str)->Result<String,Error>{
        if canonical(&self.powershell)?!=self.powershell || hash_file(&self.powershell)?!=self.digest{
            return Err(Error::ChangedExecutable);
        }
        let mut cmd=Command::new(&self.powershell);
        cmd.args(["-NoLogo","-NoProfile","-NonInteractive","-Command",PROBE])
            .env_clear().env("SystemRoot",ps_path(&self.system_root)?)
            .env("WINDIR",ps_path(&self.system_root)?)
            .env("PATH",self.system_root.join("System32"))
            .env("RUST_AI_ACL_KIND",kind)
            .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        if let Some(path)=path {cmd.env("RUST_AI_ACL_PATH",ps_path(path)?);}
        let mut child=cmd.spawn().map_err(|_|Error::Io)?;
        let deadline=Instant::now()+Duration::from_secs(5);
        let status=loop{
            match child.try_wait(){
                Ok(Some(s))=>break s,
                Ok(None) if Instant::now()<deadline=>std::thread::sleep(Duration::from_millis(20)),
                _=>{let _=child.kill();let _=child.wait();return Err(Error::Timeout);}
            }
        };
        if !status.success(){return Err(Error::Review);}
        let mut bytes=Vec::new();
        child.stdout.take().ok_or(Error::Io)?.take(1025).read_to_end(&mut bytes).map_err(|_|Error::Io)?;
        if bytes.is_empty()||bytes.len()>1024{return Err(Error::Limit);}
        String::from_utf8(bytes).map_err(|_|Error::Review)
    }
    pub fn sid(&self)->&str{&self.sid}
    /// Stable local application principal derived from the verified SID.
    /// The F01 Windows binding must persist this exact owner, not a Linux UID
    /// or an arbitrary value sent by the UI.
    pub fn owner(&self)->Result<ai_domain::OwnerId,Error>{
        let mut h=Sha256::new();
        h.update(b"rust-ai/windows-owner/v1");
        h.update(self.sid.as_bytes());
        let hash=h.finalize();
        let hex:String=hash.iter().map(|b|format!("{b:02x}")).collect();
        ai_domain::OwnerId::parse(&format!("win-{hex}")).map_err(|_|Error::Review)
    }
    pub fn system_root(&self)->&Path{&self.system_root}
    pub fn revalidate(&self)->Result<(),Error>{
        if self.probe(None,"identity")?.trim()!=self.sid{return Err(Error::Review);}
        Ok(())
    }
    pub fn private(&self,path:&Path,directory:bool,root:bool)->Result<(),Error>{
        canonical(path)?;
        let before=fs::symlink_metadata(path).map_err(|_|Error::Path)?;
        if before.is_dir()!=directory || (!directory&&!before.is_file()){return Err(Error::Path);}
        let report:Report=serde_json::from_str(&self.probe(Some(path),if root{"root"}else{"child"})?).map_err(|_|Error::Review)?;
        canonical(path)?;
        if report.sid!=self.sid || report.directory!=directory || (root&&!report.protected){return Err(Error::Review);}
        Ok(())
    }
    pub fn profile_identity(&self,path:&Path)->Result<Digest,Error>{
        self.private(path,true,true)?;
        let mut h=Sha256::new();h.update(b"rust-ai/codex-windows-profile/v1");
        let mut marker=self.private_file(&path.join(".rustollama-profile"),32)?;
        let mut random=[0u8;32];
        std::io::Read::read_exact(&mut marker,&mut random).map_err(|_|Error::Io)?;
        if marker.metadata().map_err(|_|Error::Io)?.len()!=32 || random==[0;32]{return Err(Error::Review);}
        for x in [self.sid.as_bytes(),path.to_str().ok_or(Error::Path)?.as_bytes(),random.as_slice()]{
            h.update((x.len() as u64).to_le_bytes());h.update(x);
        }
        Ok(h.finalize().into())
    }
    /// Explicit new slot marker, not a way to adopt an existing native
    /// auth directory. The private root must already have reviewed ACLs.
    pub fn initialize_profile(&self,path:&Path,config:&[u8],expected:Digest,confirmed:bool)->Result<Digest,Error>{
        use std::io::Write;
        self.revalidate()?;
        self.private(path,true,true)?;
        let actual:Digest=Sha256::digest(config).into();
        if !confirmed || config.is_empty() || config.len()>64*1024 || actual!=expected
            || fs::read_dir(path).map_err(|_|Error::Io)?.next().is_some(){return Err(Error::Review);}
        let mut random=[0u8;32];
        getrandom::fill(&mut random).map_err(|_|Error::Io)?;
        if random==[0;32]{return Err(Error::Review);}
        for (name,bytes) in [(".rustollama-profile",random.as_slice()),("config.toml",config)]{
            let target=path.join(name);
            let mut file=fs::OpenOptions::new().write(true).create_new(true).open(&target).map_err(|_|Error::Io)?;
            file.write_all(bytes).and_then(|_|file.sync_all()).map_err(|_|Error::Io)?;
            self.private(&target,false,false)?;
        }
        self.profile_identity(path)
    }
    pub fn private_file(&self,path:&Path,limit:u64)->Result<File,Error>{
        self.private(path,false,false)?;
        let file=File::open(path).map_err(|_|Error::Io)?;
        let m=file.metadata().map_err(|_|Error::Io)?;
        if !m.is_file() || m.file_attributes()&REPARSE!=0 || m.len()==0||m.len()>limit{return Err(Error::Path);}
        let a=same_file::Handle::from_file(file.try_clone().map_err(|_|Error::Io)?).map_err(|_|Error::Io)?;
        let b=same_file::Handle::from_path(path).map_err(|_|Error::Io)?;
        if a!=b{return Err(Error::Path);}
        Ok(file)
    }
}
/// Review actual journal file identity and private ACL, not merely the
/// path's reported owner. Private root must be protected from inheritance.
pub struct WindowsProtection { principal:Principal }
impl WindowsProtection{pub fn new(principal:Principal)->Self{Self{principal}}}
impl Protection for WindowsProtection{
 fn review(&mut self,path:&Path,file:&File)->Result<(),profile_journal::Error>{
    let fail=|_|profile_journal::Error::Review;
    self.principal.private(path.parent().ok_or(profile_journal::Error::Path)?,true,true).map_err(fail)?;
    self.principal.private(path,false,false).map_err(fail)?;
    let a=same_file::Handle::from_file(file.try_clone().map_err(|_|profile_journal::Error::Io)?).map_err(|_|profile_journal::Error::Io)?;
    let b=same_file::Handle::from_path(path).map_err(|_|profile_journal::Error::Io)?;
    if a!=b{return Err(profile_journal::Error::Review);}
    Ok(())
 }
}

#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn sid_format_and_path_boundaries(){
        assert!(valid_sid("S-1-5-21-123-456-789-1001"));
        assert!(valid_sid("S-1-12-1-12-34-56-78"));
        assert!(!valid_sid("S-1-5-18"));
        assert!(!valid_sid("S-1-5-21-123-456-789"));
        assert!(!valid_sid("S-1-5-21-01-456-789-1001"));
        assert!(ps_path(Path::new(r"\\?\C:\Users\test")).is_ok());
        assert!(ps_path(Path::new(r"\\server\share")).is_err());
    }
}
