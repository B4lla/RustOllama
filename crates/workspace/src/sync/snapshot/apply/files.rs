//! Unix-only file operations for an explicitly trusted, quiescent source.
//! Reuse F04 locks; never recurse, create directories or overwrite an
//! unexpected path. Per-file backups precede a durable batch intent.
use super::{ApplyError, Result, lock_roots, hex};
use crate::{Workspace, sync::{Change, Delta, Error, File, Hash, Path as LogicalPath, Revision}};
use crate::sync::snapshot::{Snapshot, source::Source};
use serde::{Deserialize,Serialize};
use std::{collections::{BTreeMap,BTreeSet}, fs, io::{self,Write}, os::unix::fs::PermissionsExt, path::{Path,PathBuf}};

const MAX_BACKUP:usize=8*crate::MAX_FILE;

#[derive(Debug)]
pub enum BatchOutcome {
    Applied{completed:usize},
    Partial{completed:usize,uncertain:LogicalPath,error:ApplyError},
    Unverified{completed:usize,error:ApplyError},
}
#[derive(Serialize,Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    version:u32,
    before_revision:Hash,
    after_revision:Hash,
    root:PathBuf,
    path:LogicalPath,
    old:Option<File>,
    new:Option<File>,
    // Original Unix permission bits; excluded special bits rejected.
    mode:Option<u32>,
    bytes:Vec<u8>,
}
struct Item {
    path:LogicalPath,
    old:Option<File>,
    new:Option<File>,
    original_mode:Option<u32>,
    original:Vec<u8>,
    replacement:Vec<u8>,
}
pub(super) struct Batch {
    locked:BTreeMap<String,Workspace>,
    items:Vec<Item>,
    before:Revision,
    after:Revision,
}
fn io_error(e:io::Error)->ApplyError {crate::Error::from(e).into()}
fn checkpoint_error()->ApplyError{crate::Error::InvalidCheckpoint.into()}
fn id(before:&Revision,after:&Revision,path:&LogicalPath)->String{
    use sha2::{Digest,Sha256};
    let mut h=Sha256::new();
    h.update(b"rustollama-source-file-backup-v1");
    h.update(before.hash());
    h.update(after.hash());
    super::super::super::field(&mut h,path.root.as_bytes());
    super::super::super::field(&mut h,path.relative.as_bytes());
    hex(h.finalize().into())
}
fn backup_path(w:&Workspace,before:&Revision,after:&Revision,path:&LogicalPath)->PathBuf{
    w.control.join(format!("file-{}.json",id(before,after,path)))
}
fn entries(before:&Revision,after:&Revision)->Result<Vec<(LogicalPath,Option<File>,Option<File>)>>{
    let mut entries=Vec::new();
    for change in Delta::between(before,after)?.changes {
        match change{
            Change::Put{before,after}=>entries.push((after.path.clone(),before,Some(after))),
            Change::Remove{before}=>entries.push((before.path.clone(),Some(before),None)),
        }
    }
    Ok(entries)
}
fn destination(w:&Workspace,path:&LogicalPath)->Result<PathBuf>{
    let parts=crate::segments(&path.relative)?;
    let (name,parents)=parts.split_last().ok_or(Error::Path)?;
    let mut parent=w.root.clone();
    for part in parents{parent.push(part);}
    if crate::private_dir(&parent)?!=parent{return Err(Error::Conflict.into());}
    Ok(parent.join(name))
}
fn observed(w:&Workspace,path:&LogicalPath,expected:Option<&File>)->Result<(Option<u32>,Vec<u8>)>{
    let target=destination(w,path)?;
    let meta=match fs::symlink_metadata(&target){
        Ok(meta)=>Some(meta),
        Err(e) if e.kind()==io::ErrorKind::NotFound=>None,
        Err(e)=>return Err(io_error(e)),
    };
    match (meta,expected){
        (None,None)=>Ok((None,vec![])),
        (Some(meta),Some(file))=>{
            crate::plain(&meta)?;
            if !meta.is_file(){return Err(Error::Conflict.into());}
            let mode=meta.permissions().mode()&0o7777;
            if mode&0o7000!=0 || (mode&0o100!=0)!=file.executable{return Err(Error::Conflict.into());}
            let bytes=crate::read_bounded(&target,crate::MAX_FILE)?;
            crate::sync::snapshot::check_bytes(file,&bytes)?;
            Ok((Some(mode),bytes))
        }
        _=>Err(Error::Conflict.into()),
    }
}
fn load_backup(w:&Workspace,before:&Revision,after:&Revision,path:&LogicalPath,
    old:Option<&File>,new:Option<&File>)->Result<Backup>{
    let data=crate::read_bounded(&backup_path(w,before,after,path),MAX_BACKUP)?;
    let backup:Backup=serde_json::from_slice(&data).map_err(crate::Error::from)?;
    if backup.version!=1 || backup.before_revision!=before.hash() || backup.after_revision!=after.hash()
        || backup.root!=w.root || &backup.path!=path || backup.old.as_ref()!=old || backup.new.as_ref()!=new {
        return Err(checkpoint_error());
    }
    match (old,backup.mode){
        (Some(file),Some(mode)) if mode&!0o777==0 && (mode&0o100!=0)==file.executable=>{
            crate::sync::snapshot::check_bytes(file,&backup.bytes)?;
        }
        (None,None) if backup.bytes.is_empty()=>{}
        _=>return Err(checkpoint_error()),
    }
    Ok(backup)
}
fn persist_backup(w:&Workspace,before:&Revision,after:&Revision,item:&Item)->Result<()>{
    let backup=Backup{version:1,before_revision:before.hash(),after_revision:after.hash(),root:w.root.clone(),
        path:item.path.clone(),old:item.old.clone(),new:item.new.clone(),mode:item.original_mode,bytes:item.original.clone()};
    let raw=serde_json::to_vec(&backup).map_err(crate::Error::from)?;
    if raw.len()>MAX_BACKUP{return Err(Error::Limit.into());}
    let path=backup_path(w,before,after,&item.path);
    let mut temp=tempfile::NamedTempFile::new_in(&w.control).map_err(io_error)?;
    temp.write_all(&raw).map_err(io_error)?;
    temp.as_file().sync_all().map_err(io_error)?;
    match temp.persist_noclobber(&path){
        Ok(_)=>{},
        Err(e) if e.error.kind()==io::ErrorKind::AlreadyExists=>{
            if crate::read_bounded(&path,MAX_BACKUP)?!=raw{return Err(checkpoint_error());}
        }
        Err(e)=>return Err(io_error(e.error)),
    }
    crate::sync_directory(&w.control)?;
    Ok(())
}
fn target_mode(item:&Item)->Option<u32>{
    item.new.as_ref().map(|new| {
        let mode=item.original_mode.unwrap_or(0o600);
        if new.executable{mode|0o100}else{mode&!0o100}
    })
}
/// Recheck exact expected file state immediately before mutation. The host
/// must have stopped all writers; a cooperative lock is not containment.
fn write_state(w:&Workspace,path:&LogicalPath,expected:Option<&File>,expected_mode:Option<u32>,
    next:Option<&File>,mode:Option<u32>,bytes:&[u8])->Result<()>{
    let target=destination(w,path)?;
    let parent=target.parent().ok_or(Error::Path)?;
    if observed(w,path,expected)?.0!=expected_mode{return Err(Error::Conflict.into());}
    match (next,mode){
        (Some(file),Some(mode))=>{
            crate::sync::snapshot::check_bytes(file,bytes)?;
            let mut temp=tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
            temp.write_all(bytes).map_err(io_error)?;
            temp.as_file().set_permissions(fs::Permissions::from_mode(mode)).map_err(io_error)?;
            temp.as_file().sync_all().map_err(io_error)?;
            if observed(w,path,expected)?.0!=expected_mode{return Err(Error::Conflict.into());}
            if expected.is_some(){temp.persist(&target).map_err(|e|io_error(e.error))?;}
            else{temp.persist_noclobber(&target).map_err(|e|io_error(e.error))?;}
        }
        (None,None)=>{
            if expected.is_none(){return Err(Error::Invalid.into());}
            fs::remove_file(&target).map_err(io_error)?;
        }
        _=>return Err(Error::Invalid.into()),
    }
    crate::sync_directory(parent)?;
    if observed(w,path,next)?.0!=mode{return Err(Error::Conflict.into());}
    Ok(())
}

impl Batch{
    pub(super) fn prepare(source:&Source,before:&Revision,candidate:&Snapshot,
        controls:&BTreeMap<String,PathBuf>,evidence:Hash)->Result<Self>{
        candidate.verify()?;
        let after=candidate.revision();
        let changes=entries(before,after)?;
        let roots:BTreeSet<_>=changes.iter().map(|(p,_,_)|p.root.clone()).collect();
        let locked=lock_roots(source,before,&roots,controls,Some(candidate.path()))?;
        if !source.capture(Some(before),evidence,true)?.unchanged(){return Err(Error::Conflict.into());}
        let mut items=Vec::new();
        for (path,old,new) in changes{
            if !source.allows(&path){return Err(Error::Scope.into());}
            let w=locked.get(&path.root).ok_or(Error::Scope)?;
            let (original_mode,original)=observed(w,&path,old.as_ref())?;
            let replacement=match &new{
                Some(file)=>{
                    let bytes=crate::read_bounded(&candidate.path().join(&path.root).join(&path.relative),crate::MAX_FILE)?;
                    crate::sync::snapshot::check_bytes(file,&bytes)?;
                    bytes
                }
                None=>vec![],
            };
            items.push(Item{path,old,new,original_mode,original,replacement});
        }
        // Every path, including structural conflicts, was checked before
        // writing backups; no source writes occur in prepare.
        for item in &items{
            persist_backup(locked.get(&item.path.root).ok_or(Error::Scope)?,before,after,item)?;
        }
        Ok(Self{locked,items,before:before.clone(),after:after.clone()})
    }
    pub(super) fn recover(source:&Source,before:&Revision,after:&Revision,
        controls:&BTreeMap<String,PathBuf>,evidence:Hash)->Result<Self>{
        let changes=entries(before,after)?;
        let roots:BTreeSet<_>=changes.iter().map(|(p,_,_)|p.root.clone()).collect();
        let locked=lock_roots(source,before,&roots,controls,None)?;
        let observation=source.capture(Some(before),evidence,true)?;
        let actual:BTreeMap<_,_>=observation.revision().manifest().files().map(|f|(&f.path,f)).collect();
        let old_index:BTreeMap<_,_>=before.manifest().files().map(|f|(&f.path,f)).collect();
        let new_index:BTreeMap<_,_>=after.manifest().files().map(|f|(&f.path,f)).collect();
        let paths:BTreeSet<_>=actual.keys().chain(old_index.keys()).chain(new_index.keys()).copied().collect();
        for path in paths{
            let file=actual.get(path).copied();
            if file!=old_index.get(path).copied() && file!=new_index.get(path).copied(){return Err(Error::Conflict.into());}
        }
        let mut items=Vec::new();
        for (path,old,new) in changes{
            if !source.allows(&path){return Err(Error::Scope.into());}
            let w=locked.get(&path.root).ok_or(Error::Scope)?;
            let backup=load_backup(w,before,after,&path,old.as_ref(),new.as_ref())?;
            let item=Item{path,old,new,original_mode:backup.mode,original:backup.bytes,replacement:vec![]};
            let file=actual.get(&item.path).copied();
            if file==item.old.as_ref(){
                if observed(w,&item.path,item.old.as_ref())?.0!=item.original_mode{return Err(Error::Conflict.into());}
                continue;
            }
            if file!=item.new.as_ref() || observed(w,&item.path,item.new.as_ref())?.0!=target_mode(&item){
                return Err(Error::Conflict.into());
            }
            items.push(item);
        }
        Ok(Self{locked,items,before:before.clone(),after:after.clone()})
    }
    pub(super) fn apply(self,source:&Source,evidence:Hash)->BatchOutcome{self.execute(source,evidence,false)}
    pub(super) fn rollback(self,source:&Source,evidence:Hash)->BatchOutcome{self.execute(source,evidence,true)}
    fn execute(mut self,source:&Source,evidence:Hash,reverse:bool)->BatchOutcome{
        if reverse{self.items.reverse();}
        let mut completed=0;
        for item in &self.items{
            let result=self.locked.get(&item.path.root).ok_or_else(||ApplyError::from(Error::Scope)).and_then(|w|{
                if reverse{
                    write_state(w,&item.path,item.new.as_ref(),target_mode(item),item.old.as_ref(),item.original_mode,&item.original)
                }else{
                    write_state(w,&item.path,item.old.as_ref(),item.original_mode,item.new.as_ref(),target_mode(item),&item.replacement)
                }
            });
            if let Err(error)=result{return BatchOutcome::Partial{completed,uncertain:item.path.clone(),error};}
            completed+=1;
        }
        let target=if reverse{&self.before}else{&self.after};
        match source.capture(Some(target),evidence,true){
            Ok(capture) if capture.unchanged()=>BatchOutcome::Applied{completed},
            Ok(_)=>BatchOutcome::Unverified{completed,error:Error::Conflict.into()},
            Err(error)=>BatchOutcome::Unverified{completed,error:error.into()},
        }
    }
}
