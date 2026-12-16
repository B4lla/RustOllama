//! Explicit offline fixed-record provisioning and recovery of provisioning.
//! No provider launch, session release, credential access, or automatic retry.
//! Reuses the #24 volume barrier and fixed record; existing F01/native locks
//! must be held by the trusted offline host before entering this operation.
use super::{acl, canonical, principal::Principal, Error};
use super::super::{self as catalog, fixed_fence, Journal};
use std::{fs::{File, OpenOptions}, os::windows::fs::OpenOptionsExt,
    path::{Component, Path, PathBuf, Prefix}, io::{self, BufRead, IsTerminal, Read, Write}};
use sha2::{Digest,Sha256};
use winsafe::{self as w,co,prelude::*};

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

fn prompt_exact(message:&str,expected:&str)->Result<(),Error>{
    println!("{message}: {expected}");
    io::stdout().flush().map_err(|_|Error::Io)?;
    let mut line=String::new();
    let mut input=io::stdin().lock().take(128);
    input.read_line(&mut line).map_err(|_|Error::Io)?;
    if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=expected{return Err(Error::Identity);}
    Ok(())
}

fn open(root: &Path) -> Result<(PathBuf, Principal, Journal), Error> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() || !io::stderr().is_terminal() {
        return Err(Error::Identity);
    }
    let root = canonical(root, false)?;
    let principal = Principal::current()?;
    acl::check_store(&principal, &root)?;
    let journal = Journal::open_existing(&root).map_err(|e| match e {
        catalog::journal::Error::Busy => Error::Busy,
        _ => Error::Uncertain,
    })?;
    acl::check_store(&principal, &root)?;
    check(&root, &principal, &journal)?;
    Ok((root, principal, journal))
}
fn check(root: &Path, principal: &Principal, journal: &Journal) -> Result<(), Error> {
    principal.recheck()?;
    acl::check_store(principal, root)?;
    journal.check_root().map_err(|_| Error::Uncertain)?;
    catalog::reservation_available(journal)?;
    if catalog::checked_file(root, &root.join(catalog::EXTERNAL))? ||
        catalog::checked_file(root, &root.join(catalog::STAGING))? {
        return Err(Error::Uncertain);
    }
    Ok(())
}
fn token(root: &Path, principal: &Principal, committed: Option<&[u8]>, stamp: Option<[u8;32]>) -> Result<String,Error> {
    let mut hash=Sha256::new();
    hash.update(b"rustollama-windows-fixed-provision-v1");
    for value in [principal.owner().as_str(),root.to_str().ok_or(Error::Path)?] {
        hash.update((value.len() as u64).to_le_bytes());hash.update(value.as_bytes());
    }
    if let Some(raw)=committed{hash.update([1]);hash.update(catalog::fingerprint(raw));}else{hash.update([0]);}
    if let Some(stamp)=stamp{hash.update([1]);hash.update(stamp);}else{hash.update([0]);}
    Ok(hash.finalize().iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""))
}
/// Offline host entry. Requires the caller to retain the product instance
/// lease independently; this function never acquires or replaces it.
/// New fixed records require an actual NTFS volume flush, not a no-op.
pub fn provision_fixed_fence(root: &Path) -> Result<(),Error> {
    let (root,principal,journal)=open(root)?;
    let committed=catalog::read_catalog(&root)?;
    catalog::decode_catalog(&root,principal.owner(),committed.as_deref())?;
    if catalog::checked_file(&root,&root.join(fixed_fence::NAME))? { return Err(Error::Uncertain); }
    let confirmation=token(&root,&principal,committed.as_deref(),None)?;
    println!("Offline provision: store={:?}. No provider or credential operation.",root);
    prompt_exact("Confirm exact fixed-record provisioning",&format!("PROVISION {confirmation}"))?;
    check(&root,&principal,&journal)?;
    if catalog::read_catalog(&root)?!=committed || catalog::checked_file(&root,&root.join(fixed_fence::NAME))? { return Err(Error::Uncertain); }
    let barrier=VolumeBarrier::open(&root)?;
    let file=acl::create_native_file(&principal,&root,fixed_fence::NAME)?;
    let guard=fixed_fence::Guard::provision_with(&root,file,||{
        check(&root,&principal,&journal)?;
        if catalog::read_catalog(&root)?!=committed { return Err(Error::Uncertain); }
        barrier.flush(&root)
    })?;
    drop(guard);
    check(&root,&principal,&journal)?;
    if !fixed_fence::provisioned_idle(&root)? { return Err(Error::Uncertain); }
    Ok(())
}
/// Resume only a valid Provisioning record that could never admit a run.
/// A Pending, corrupt, missing or replaced record is never released here.
pub fn resume_provisioning(root: &Path) -> Result<(),Error> {
    let (root,principal,journal)=open(root)?;
    let committed=catalog::read_catalog(&root)?;
    catalog::decode_catalog(&root,principal.owner(),committed.as_deref())?;
    let mut guard=fixed_fence::Guard::open_provisioning(&root)?;
    let stamp=guard.provisioning_stamp();
    let confirmation=token(&root,&principal,committed.as_deref(),Some(stamp))?;
    println!("Offline resume: store={:?}. Pending sessions cannot be released here.",root);
    prompt_exact("Confirm exact interrupted provisioning",&format!("RESUME PROVISION {confirmation}"))?;
    check(&root,&principal,&journal)?;
    if catalog::read_catalog(&root)?!=committed { return Err(Error::Uncertain); }
    let barrier=VolumeBarrier::open(&root)?;
    guard.resume_provisioning(stamp,||{
        check(&root,&principal,&journal)?;
        if catalog::read_catalog(&root)?!=committed { return Err(Error::Uncertain); }
        barrier.flush(&root)
    })?;
    drop(guard);
    check(&root,&principal,&journal)?;
    if !fixed_fence::provisioned_idle(&root)? { return Err(Error::Uncertain); }
    Ok(())
}
