//! Explicit offline Linux observation of an established private CAS.
//! No persistent resolver registry, volume reservation, runtime barrier,
//! mount operation, library registration or path accepted over IPC.
use super::{Host,Location,Error,Result,Hash,db};
use ai_model_store::{Store,local_binding};
use std::{fs,os::unix::fs::{FileTypeExt,MetadataExt},path::{Path,PathBuf}};
fn denied<T>(_:T)->Error{Error::Denied}
fn trusted_root_dir(path:&Path)->Result<()>{
    let m=fs::symlink_metadata(path).map_err(denied)?;
    if !m.is_dir()||m.uid()!=0||m.mode()&0o022!=0{return Err(Error::Denied);}
    Ok(())
}
/// Only a real root-managed /dev/disk/by-uuid entry whose target device
/// matches st_dev of the CAS directory is accepted. Overlay, network,
/// unsupported virtual/subvolume mappings and missing UUID fail closed.
fn device(uuid:&str)->Result<u64>{
    if !local_binding::valid_uuid(uuid){return Err(Error::Denied);}
    for path in ["/dev","/dev/disk","/dev/disk/by-uuid"]{trusted_root_dir(Path::new(path))?;}
    let link=Path::new("/dev/disk/by-uuid").join(uuid);
    let meta=fs::symlink_metadata(&link).map_err(denied)?;
    if !meta.file_type().is_symlink()||meta.uid()!=0{return Err(Error::Denied);}
    let target=link.canonicalize().map_err(denied)?;
    if !target.starts_with("/dev"){return Err(Error::Denied);}
    for parent in target.parent().ok_or(Error::Denied)?.ancestors().take_while(|p|p.starts_with("/dev")){
        trusted_root_dir(parent)?;
    }
    let m=fs::symlink_metadata(&target).map_err(denied)?;
    if !m.file_type().is_block_device()||m.uid()!=0||m.rdev()==0{return Err(Error::Denied);}
    Ok(m.rdev())
}
fn observe(uid:u32,owner:&str,library:Hash,root:&Path,uuid:&str)->Result<Location>{
    if ai_ipc::linux::local_uid().map_err(denied)?!=uid{return Err(Error::Denied);}
    let root=ai_ipc::linux::checked_directory(root).map_err(denied)?;
    let root_meta=fs::symlink_metadata(&root).map_err(denied)?;
    if root_meta.dev()!=device(uuid)?{return Err(Error::Denied);}
    // No implicit creation and no CAS subdirectory on another device.
    for name in ["blobs","manifests","tags","staging","model-store.lock"]{
        let m=fs::symlink_metadata(root.join(name)).map_err(denied)?;
        let correct=if name=="model-store.lock"{m.is_file()&&m.nlink()==1}else{m.is_dir()};
        // The original CAS lock may be created with mode 0644 inside a
        // private 0700 root. Its contents are not secret; forbid external
        // writes, and require private permissions on actual directories.
        let forbidden=if name=="model-store.lock"{0o022}else{0o077};
        if !correct||m.uid()!=uid||m.dev()!=root_meta.dev()||m.mode()&forbidden!=0{return Err(Error::Denied);}
    }
    for name in ["downloads","gc"]{
        match fs::symlink_metadata(root.join(name)){
            Ok(m) if m.is_dir()&&m.uid()==uid&&m.dev()==root_meta.dev()&&m.mode()&0o077==0=>{},
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            _=>return Err(Error::Denied),
        }
    }
    let d=local_binding::derive(owner,library,uuid,&root,root_meta.ino())?;
    Ok(Location{identity:d.identity,binding:db::Binding{library,volume:d.volume,locator:d.locator},root})
}
/// Single explicitly selected directory and UUID; no persistent path map.
/// Construction does not claim that the owner name is authenticated.
/// The adapter independently checks it against Instance/OS UID.
pub struct Observer{uid:u32,owner:String,library:Hash,root:PathBuf,uuid:String}
impl Observer{
    pub fn new(uid:u32,owner:&str,library:Hash,root:&Path,uuid:&str)->Result<Self>{
        let l=observe(uid,owner,library,root,uuid)?;
        Ok(Self{uid,owner:owner.to_owned(),library,root:l.root,uuid:uuid.to_owned()})
    }
    /// Candidate binding only. Recheck under the cooperating CAS lock;
    /// does not register anything or prove authority over runtime leases.
    pub fn candidate(&mut self)->Result<Location>{
        let l=observe(self.uid,&self.owner,self.library,&self.root,&self.uuid)?;
        let store=Store::open_existing(&l.root)?;
        let next=observe(self.uid,&self.owner,self.library,&self.root,&self.uuid)?;
        if l.binding!=next.binding||l.identity!=next.identity||!store.matches_root(&next.root)?{return Err(Error::Stale);}
        Ok(next)
    }
}
impl Host for Observer{
    fn resolve(&mut self,uid:u32,owner:&str,binding:db::Binding)->Result<Location>{
        if uid!=self.uid||owner!=self.owner||binding.library!=self.library{return Err(Error::Denied);}
        let l=observe(uid,owner,self.library,&self.root,&self.uuid)?;
        if l.binding!=binding{return Err(Error::Stale);}Ok(l)
    }
    // A DB lease and CAS lock cannot establish absence of other consumers.
    fn quiescent(&mut self,_uid:u32,_owner:&str,_binding:db::Binding)->bool{false}
}
