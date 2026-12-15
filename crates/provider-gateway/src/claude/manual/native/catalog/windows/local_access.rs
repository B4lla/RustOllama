//! Native Windows trust and offline maintenance. No shell, admin escalation,
//! automatic consent or provider execution. Administrative volume flushing
//! is deliberately separate from a normal-user provider session.
use super::{Access,Error,ExternalReview,OwnerId,Review,acl,canonical,principal::Principal};
use crate::claude::manual::native::binary_sha256;
use std::{fs::{File,OpenOptions},os::windows::fs::{MetadataExt,OpenOptionsExt},
    path::{Component,Path,PathBuf,Prefix}};
use verifysign::{CodeSignVerifier,Name,Revocation,VerifyPolicy};
use winsafe::{self as w,co,prelude::*};
use std::io::{self,BufRead,IsTerminal,Read,Write};
use sha2::{Digest,Sha256};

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
    fn recheck(&self)->Result<(),Error>{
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
fn drive_letter(path:&Path)->Result<u8,Error>{
    match path.components().next(){
        Some(Component::Prefix(p))=>match p.kind(){
            Prefix::Disk(d)|Prefix::VerbatimDisk(d)=>Ok(d.to_ascii_uppercase()),
            _=>Err(Error::Path),
        },
        _=>Err(Error::Path),
    }
}
fn volume_identity(root:&Path)->Result<(u8,u32),Error>{
    canonical(root,false)?;
    let letter=drive_letter(root)?;
    let plain=format!("{}:\\",char::from(letter));
    let verbatim=format!(r"\\?\{}",plain);
    let name=w::GetVolumePathName(root.to_str().ok_or(Error::Path)?).map_err(|_|Error::Io)?;
    // Refuse nested volume mount points, network drives and ambiguous
    // volume aliases. No arbitrary device path is accepted from a caller.
    if !name.eq_ignore_ascii_case(&plain)&&!name.eq_ignore_ascii_case(&verbatim){
        return Err(Error::Path);
    }
    if w::GetDriveType(Some(&plain))!=co::DRIVE::FIXED{return Err(Error::Path);}
    let mut serial=0;let mut fs=String::new();
    w::GetVolumeInformation(Some(&plain),None,Some(&mut serial),None,None,Some(&mut fs))
        .map_err(|_|Error::Io)?;
    if serial==0||fs!="NTFS"{return Err(Error::Path);}
    Ok((letter,serial))
}
/// Documented FlushFileBuffers on a volume handle (std File::sync_all).
/// Open requires administrative access on Windows. The handle never
/// performs writes; this path is only for explicit offline maintenance.
struct VolumeBarrier{root:PathBuf,identity:(u8,u32),volume:File}
impl VolumeBarrier{
    fn open(root:&Path)->Result<Self,Error>{
        let root=canonical(root,false)?;
        let identity=volume_identity(&root)?;
        let device=format!(r"\\.\{}:",char::from(identity.0));
        let volume=OpenOptions::new().read(true).write(true).share_mode(3)
            .open(device).map_err(|_|Error::Uncertain)?;
        let this=Self{root,identity,volume};
        this.flush(&this.root)?;
        Ok(this)
    }
    fn flush(&self,root:&Path)->Result<(),Error>{
        if root!=self.root||volume_identity(root)?!=self.identity{return Err(Error::Uncertain);}
        self.volume.sync_all().map_err(|_|Error::Uncertain)?;
        if volume_identity(root)?!=self.identity{return Err(Error::Uncertain);}
        Ok(())
    }
}
/// Explicit modes: ordinary local inspection and offline privileged
/// maintenance. Neither can approve a provider launch or fence release.
/// This avoids accidentally running Claude Code with an elevated token.
pub struct LocalAccess{
    principal:Principal,root:PathBuf,volume:Option<VolumeBarrier>,foreground:bool,native_only:bool,
    claude:Option<VerifiedBinary>,cmd:Option<VerifiedBinary>,powershell:Option<VerifiedBinary>,
}
impl LocalAccess{
    /// First-time preparation only, by the normal interactive user. No
    /// elevated launch, automatic adoption, deletion or credential copy.
    /// The caller initializes the existing product database API after
    /// the new protected root has been created and verified.
    pub fn create_store(parent:&Path,name:&str)->Result<PathBuf,Error>{
        require_normal_console()?;
        let principal=Principal::current()?;
        let parent=canonical(parent,false)?;
        volume_identity(&parent)?;
        let target=acl::new_root_path(&parent,name)?;
        println!("Create a NEW private RustOllama store at {:?}",target);
        prompt_exact("To create this empty directory, enter",&format!("CREATE STORE {name}"))?;
        require_normal_console()?;principal.recheck()?;
        let root=acl::create_store_root(&principal,&parent,name)?;
        acl::check_store(&principal,&root)?;
        acl::ensure_journal_lock(&principal,&root)?;
        acl::check_store(&principal,&root)?;
        principal.recheck()?;
        Ok(root)
    }
    pub fn inspect(root:&Path)->Result<Self,Error>{
        Self::inspect_scope(root,false)
    }
    fn inspect_scope(root:&Path,native_only:bool)->Result<Self,Error>{
        let root=canonical(root,false)?;
        let principal=Principal::current()?;
        if native_only{acl::check_native_store(&principal,&root)?;}else{acl::check_store(&principal,&root)?;}
        Ok(Self{principal,root,volume:None,foreground:false,native_only,claude:None,cmd:None,powershell:None})
    }
    #[cfg(feature="claude-windows-tracked-external-lab")]
    pub(super) fn native_inspect(root:&Path,foreground:bool)->Result<Self,Error>{
        if foreground{require_normal_console()?;}
        let mut access=Self::inspect_scope(root,true)?;
        access.foreground=foreground;
        Ok(access)
    }
    pub fn maintenance(root:&Path)->Result<Self,Error>{
        let mut access=Self::inspect(root)?;
        access.volume=Some(VolumeBarrier::open(&access.root)?);
        access.principal.recheck()?;
        Ok(access)
    }
    pub fn owner_id(&self)->&OwnerId{self.principal.owner()}
    /// Normal-user interactive path; no volume handle, no elevation.
    pub fn foreground(root:&Path)->Result<Self,Error>{
        require_normal_console()?;
        let mut access=Self::inspect(root)?;
        access.foreground=true;
        Ok(access)
    }
    /// Correlation metadata, not hardware attestation. Never display the
    /// underlying Windows installation identifier.
    pub(super) fn restart_sample(&mut self)->Result<([u8;8],u64),Error>{
        let owner=self.principal.owner().clone();
        let root=self.root.clone();
        self.store(&root,&owner)?;
        let (drive,serial)=volume_identity(&root)?;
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
        self.principal.recheck()?;
        Ok((binding,w::GetTickCount64()))
    }
    pub(super) fn confirm_maintenance_recovery(&mut self,operation:&str,token:&str)->Result<(),Error>{
        if self.native_only||self.volume.is_none()||self.foreground||
            !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
            return Err(Error::Identity);
        }
        if !matches!(operation,"RESUME PROVISION"|"DISCARD STAGING")||
            token.len()!=64||!token.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')){
            return Err(Error::Identity);
        }
        self.principal.recheck()?;
        println!("Offline maintenance: store={:?}. No session or credential files will be removed.",self.root);
        prompt_exact("To confirm the exact interrupted maintenance operation, enter",&format!("{operation} {token}"))?;
        self.principal.recheck()
    }
    pub(super) fn confirm_restart(&mut self,review:&ExternalReview)->Result<(),Error>{
        if !self.foreground{return Err(Error::Identity);}
        require_normal_console()?;self.principal.recheck()?;
        println!("Recovery requires a full restart of the same Windows installation, no snapshot restore, cloned disk or migrated store. Close any independently started Claude sessions.");
        prompt_exact("To confirm those conditions and release the old fence, enter",&format!("RECOVER {}",review.token))?;
        self.principal.recheck()
    }
    pub(super) fn confirm_finished(&mut self,review:&ExternalReview)->Result<(),Error>{
        if !self.foreground{return Err(Error::Identity);}
        self.principal.recheck()?;
        require_normal_console()?;
        println!("Tracked process tree was observed empty. Close any other independent Claude sessions before releasing.");
        prompt_exact("To release the fixed session fence, enter", &format!("RELEASE {}",review.token))?;
        self.principal.recheck()
    }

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
fn prompt_exact(message:&str,expected:&str)->Result<(),Error>{
    println!("{message}: {expected}");
    io::stdout().flush().map_err(|_|Error::Io)?;
    let mut line=String::new();
    let mut input=io::stdin().lock().take(128);
    input.read_line(&mut line).map_err(|_|Error::Io)?;
    if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=expected{return Err(Error::Identity);}
    Ok(())
}

impl Access for LocalAccess{
    fn owner(&mut self)->Result<OwnerId,Error>{
        self.principal.recheck()?;Ok(self.principal.owner().clone())
    }
    fn store(&mut self,root:&Path,owner:&OwnerId)->Result<(),Error>{
        if root!=self.root||owner!=self.principal.owner(){return Err(Error::Identity);}
        self.principal.recheck()?;
        if self.native_only{acl::check_native_store(&self.principal,root)}else{acl::check_store(&self.principal,root)}
    }
    fn private_directory(&mut self,path:&Path,owner:&OwnerId)->Result<(),Error>{
        if owner!=self.principal.owner(){return Err(Error::Identity);}
        self.principal.recheck()?;acl::check_private_directory(owner,path)
    }
    fn installation(&mut self,exe:&Path,root:&Path,git_bash:Option<&Path>)->Result<(),Error>{
        self.principal.recheck()?;
        // An arbitrary Bash executable is not part of this verified
        // installation policy. Do not silently run an unsigned helper.
        if git_bash.is_some()||system_root()?!=root{return Err(Error::Identity);}
        let cmd=canonical(&root.join("System32").join("cmd.exe"),true)?;
        let (_,powershell)=super::windows_powershell(root)?;
        if self.powershell.as_ref().is_some_and(|p|p.path()!=powershell.as_path()){return Err(Error::Identity);}
        if self.claude.as_ref().is_some_and(|p|p.path()!=exe)||
            self.cmd.as_ref().is_some_and(|p|p.path()!=cmd.as_path()){return Err(Error::Identity);}
        if self.claude.is_none(){self.claude=Some(VerifiedBinary::claude(exe)?);}
        if self.cmd.is_none(){self.cmd=Some(VerifiedBinary::verify(&cmd,microsoft_publisher)?);}
        if self.powershell.is_none(){self.powershell=Some(VerifiedBinary::verify(&powershell,microsoft_publisher)?);}
        self.claude.as_ref().ok_or(Error::Identity)?.recheck()?;
        self.cmd.as_ref().ok_or(Error::Identity)?.recheck()?;
        self.powershell.as_ref().ok_or(Error::Identity)?.recheck()?;
        self.principal.recheck()
    }
    fn flush_store(&mut self,root:&Path)->Result<(),Error>{
        if self.native_only{return Err(Error::Identity);}
        let owner=self.principal.owner().clone();
        self.store(root,&owner)?;
        self.volume.as_ref().ok_or(Error::Uncertain)?.flush(root)?;
        self.store(root,&owner)
    }
    fn confirm_run(&mut self,review:&Review)->Result<(),Error>{
        if !self.foreground||review.account().owner!=*self.principal.owner(){return Err(Error::Identity);}
        require_normal_console()?;self.principal.recheck()?;
        println!("Account={} executable={:?} workspace={:?} cwd={:?} args={:?}",
            review.account().account.as_str(),review.executable(),review.workspace(),review.working_directory(),review.args());
        println!("Verify the account and subscription in the official CLI. Shared credential-store isolation is not established.");
        prompt_exact("To start the reviewed native foreground action, enter",&format!("RUN {}",review.token()))?;
        self.principal.recheck()
    }
    fn confirm_release(&mut self,_:&ExternalReview)->Result<(),Error>{Err(Error::Identity)}
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn exact_publisher_not_substring(){
        let mut name=Name{common_name:Some(ANTHROPIC.into()),organization:Some(ANTHROPIC.into()),..Name::default()};
        assert!(claude_publisher(&name));
        name.common_name=Some("Anthropic, PBC fake".into());assert!(!claude_publisher(&name));
        name.common_name=Some(ANTHROPIC.into());name.organization=None;assert!(!claude_publisher(&name));
    }
    #[test]
    fn only_drive_paths_can_select_volume(){
        assert_eq!(drive_letter(Path::new(r"C:\private")),Ok(b'C'));
        assert!(drive_letter(Path::new(r"\\server\share")).is_err());
        assert!(drive_letter(Path::new(r"\\.\PhysicalDrive0")).is_err());
    }
}
