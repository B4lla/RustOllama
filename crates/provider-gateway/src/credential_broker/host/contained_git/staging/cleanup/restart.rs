//! Same-boot recovery of an anchored, original HTTPS credential
//! inventory. No credential read or replay. Device/inode values can be
//! reused after process death: independent continuous directory custody,
//! mount/namespace identity and stopped-writer evidence are mandatory.
//! Reboot, changed mount, missing custody or ambiguous aliases fail closed.
use super::{Lease, Artifact, Error, private_dir, private_file, directory,
    still_directory, tmpfs, absent, same, list, check_time, BUDGET};
use crate::credential_broker::{Operation, recovery::{Effect,LinuxGitInventory}};
use std::{fs::{self, File}, io::Read, os::unix::fs::MetadataExt,
    path::Path, ffi::OsString, time::{Duration,Instant}};

fn boot_id() -> Result<String,Error> {
    let mut text=String::new();
    File::open("/proc/sys/kernel/random/boot_id").map_err(|_|Error::Recovery)?
        .take(128).read_to_string(&mut text).map_err(|_|Error::Recovery)?;
    Ok(text.trim_end_matches('\n').to_owned())
}

pub(super) fn capture(lease:&Lease)->Result<LinuxGitInventory,Error>{
    lease.check_inventory(Instant::now()+BUDGET)?;
    let Operation::Git(op)=&lease.access.operation else {return Err(Error::Configuration);};
    let record=LinuxGitInventory {
        boot_id:boot_id()?,
        root:lease.root.to_str().ok_or(Error::Configuration)?.to_owned(),
        mount_id:lease.mount.0, device:lease.mount.1,
        directory_inode:lease.directory.metadata().map_err(|_|Error::Recovery)?.ino(),
        uid:lease.uid,
        credential_inode:lease.files.get(&Artifact::Credential).ok_or(Error::Recovery)?
            .file.metadata().map_err(|_|Error::Recovery)?.ino(),
        marker_inode:lease.files.get(&Artifact::SessionMarker).ok_or(Error::Recovery)?
            .file.metadata().map_err(|_|Error::Recovery)?.ino(),
        staging:lease.staging, repository:op.repository,
    };
    if !record.valid(){return Err(Error::Configuration);}
    Ok(record)
}

/// Independently authenticated daemon/operator observation for THIS
/// exact recovered effect. Inode matching alone cannot exclude reuse,
/// bind aliases, leaked handles, a surviving helper or external copies.
/// The observer must prove continuous custody since the original launch,
/// including already absent artifacts, before authorizing any unlink.
pub struct Evidence {
    pub effect: Effect,
    pub inventory: LinuxGitInventory,
    pub continuous_original_directory_custody: bool,
    pub missing_originals_have_no_links_or_handles: bool,
    pub all_writers_and_helpers_stopped: bool,
    pub no_external_credential_copies: bool,
    pub no_pending_external_effects: bool,
}
pub trait Observer {
    fn observe<'a>(&'a mut self,effect:&'a Effect,inventory:&'a LinuxGitInventory)
        -> impl std::future::Future<Output=Result<Evidence,Error>> + 'a;
}
fn matches(e:&Evidence,effect:&Effect,inventory:&LinuxGitInventory)->bool{
    e.effect==*effect && e.inventory==*inventory
        && e.continuous_original_directory_custody
        && e.missing_originals_have_no_links_or_handles
        && e.all_writers_and_helpers_stopped && e.no_external_credential_copies
        && e.no_pending_external_effects
}

struct Pinned {
    kind:Artifact,
    file:File,
}
fn root_check(record:&LinuxGitInventory,dir:&File,deadline:Instant)->Result<(),Error>{
    check_time(deadline)?;
    let root=Path::new(&record.root);
    still_directory(root,dir)?;
    let meta=dir.metadata().map_err(|_|Error::Recovery)?;
    if boot_id()?!=record.boot_id || !private_dir(&meta,record.uid)
        || meta.dev()!=record.device || meta.ino()!=record.directory_inode
        || tmpfs(root)?!=(record.mount_id,record.device)
    {return Err(Error::Recovery);}
    check_time(deadline)
}
fn snapshot(record:&LinuxGitInventory,dir:&File,deadline:Instant)->Result<Vec<Pinned>,Error>{
    root_check(record,dir,deadline)?;
    let root=Path::new(&record.root);
    let mut files=Vec::new();
    let mut names=Vec::new();
    for (kind,ino) in [(Artifact::Credential,record.credential_inode),
        (Artifact::SessionMarker,record.marker_inode)] {
        check_time(deadline)?;
        let path=root.join(kind.name());
        if absent(&path)? {continue;}
        let meta=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
        if !private_file(&meta,record.uid,record.device)||meta.ino()!=ino{
            return Err(Error::Recovery);
        }
        let file=File::open(&path).map_err(|_|Error::Recovery)?;
        let pinned=file.metadata().map_err(|_|Error::Recovery)?;
        if !same(&meta,&pinned)||!private_file(&pinned,record.uid,record.device){
            return Err(Error::Recovery);
        }
        files.push(Pinned{kind,file});
        names.push(OsString::from(kind.name()));
    }
    names.sort();
    if list(root,deadline)?!=names{return Err(Error::Recovery);}
    Ok(files)
}

/// Explicit physical recovery, called only after anchor/revision and
/// approval checks. No generic filesystem walk or deletion of foreign
/// inodes. Partial cleanup can be reviewed again, never replay Git.
pub(crate) async fn clear(effect:&Effect,record:&LinuxGitInventory,observer:&mut impl Observer)
    ->Result<(),Error>{
    if effect.git_inventory.as_ref()!=Some(record)||!record.valid()
        || boot_id()?!=record.boot_id{return Err(Error::Recovery);}
    let before=tokio::time::timeout(Duration::from_secs(2),observer.observe(effect,record))
        .await.map_err(|_|Error::Recovery)??;
    if !matches(&before,effect,record){return Err(Error::Recovery);}
    let root=Path::new(&record.root);
    let dir=directory(root)?;
    let deadline=Instant::now()+BUDGET;
    let files=snapshot(record,&dir,deadline)?;
    for pinned in &files{
        root_check(record,&dir,deadline)?;
        let path=root.join(pinned.kind.name());
        let meta=fs::symlink_metadata(&path).map_err(|_|Error::Recovery)?;
        if !same(&meta,&pinned.file.metadata().map_err(|_|Error::Recovery)?)
            || !private_file(&meta,record.uid,record.device){return Err(Error::Recovery);}
        fs::remove_file(&path).map_err(|_|Error::Recovery)?;
        if !absent(&path)?||pinned.file.metadata().map_err(|_|Error::Recovery)?.nlink()!=0{
            return Err(Error::Recovery);
        }
    }
    drop(files);
    if !snapshot(record,&dir,deadline)?.is_empty(){return Err(Error::Recovery);}
    let after=tokio::time::timeout(Duration::from_secs(2),observer.observe(effect,record))
        .await.map_err(|_|Error::Recovery)??;
    if !matches(&after,effect,record){return Err(Error::Recovery);}
    if !snapshot(record,&dir,Instant::now()+BUDGET)?.is_empty(){return Err(Error::Recovery);}
    Ok(())
}
