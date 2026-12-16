//! Observe an actual Windows security descriptor via GetSecurityInfo on
//! the opened object. Strict opt-in policy; never rewrite existing ACLs.
//! No path-name/user-name assertion, elevation or unsafe in this workspace.
use super::{Error,OwnerId,canonical,principal::Principal};
use std::{fs::{self,File,OpenOptions},os::windows::{fs::{MetadataExt,OpenOptionsExt},io::AsRawHandle},path::Path};
use windows_permissions::{LocalBox,SecurityDescriptor,Sid,
    constants::{AceType,SecurityInformation,SeObjectType},wrappers::{
        ConvertSecurityDescriptorToStringSecurityDescriptor,GetSecurityInfo,SetSecurityInfo}};

const READ_CONTROL:u32=0x0002_0000;
const WRITE_DAC:u32=0x0004_0000;
const WRITE_OWNER:u32=0x0008_0000;
const READ_ATTRIBUTES:u32=0x80;
const REPARSE:u32=0x400;
const OPEN_REPARSE_POINT:u32=0x0020_0000;
const BACKUP_SEMANTICS:u32=0x0200_0000;
const MAX_ACES:u32=32;

fn validate(sd:&SecurityDescriptor,user:&Sid,protected:bool,pipe:bool)->Result<(),Error>{
    if sd.owner()!=Some(user){return Err(Error::Identity);}
    validate_dacl(sd,user,protected,pipe)
}
fn validate_dacl(sd:&SecurityDescriptor,user:&Sid,protected:bool,pipe:bool)->Result<(),Error>{
    validate_dacl_scope(sd,user,protected,pipe,false)
}
// Administrators may be inherited only while creating a fresh empty
// root under an explicitly chosen private user directory. The final
// store and all ordinary control checks still prohibit that ACE.
fn validate_dacl_scope(sd:&SecurityDescriptor,user:&Sid,protected:bool,pipe:bool,bootstrap:bool)->Result<(),Error>{
    let acl=sd.dacl().ok_or(Error::Path)?;
    if acl.len()==0||acl.len()>MAX_ACES{return Err(Error::Path);}
    let sddl=ConvertSecurityDescriptorToStringSecurityDescriptor(sd,SecurityInformation::Dacl)
        .map_err(|_|Error::Path)?;
    let sddl=sddl.to_str().ok_or(Error::Path)?;
    let (flags,entries)=sddl.strip_prefix("D:").and_then(|s|s.split_once('('))
        .ok_or(Error::Path)?;
    if protected&&!matches!(flags,"P"|"PAI"|"PAR"|"PARAI"|"PAIAR"){return Err(Error::Path);}
    // windows-permissions 0.2.4 panics on unrecognized raw ACE types
    // and truncates unknown flags. Preflight the OS-rendered grammar
    // before calling any of those typed getters.
    let mut count=0usize;
    for entry in entries.split(")("){
        let entry=if count+1==acl.len() as usize{
            entry.strip_suffix(')').ok_or(Error::Path)?
        }else{entry};
        let fields=entry.split(';').collect::<Vec<_>>();
        if fields.len()!=6||fields[0]!="A"||!fields[3].is_empty()||!fields[4].is_empty()||
            fields[5].is_empty()||fields.iter().any(|f|f.contains(['(',')'])){
            return Err(Error::Path);
        }
        let mut flags=fields[1];
        while !flags.is_empty(){
            let flag=flags.get(..2).ok_or(Error::Path)?;
            if !matches!(flag,"OI"|"CI"|"NP"|"IO"|"ID"){return Err(Error::Path);}
            flags=&flags[2..];
        }
        count+=1;
        if count>MAX_ACES as usize{return Err(Error::Path);}
    }
    if count!=acl.len() as usize{return Err(Error::Path);}
    let system:LocalBox<Sid>="S-1-5-18".parse().map_err(|_|Error::Path)?;
    let admins:LocalBox<Sid>="S-1-5-32-544".parse().map_err(|_|Error::Path)?;
    let mut usable_owner=false;
    for index in 0..acl.len(){
        let ace=acl.get_ace(index).ok_or(Error::Path)?;
        // Reject unknown/conditional/object/deny ACEs, all foreign trustees
        // and inherited entries in protected roots or named pipes.
        if ace.ace_type()!=AceType::ACCESS_ALLOWED_ACE_TYPE{return Err(Error::Path);}
        let sid=ace.sid().ok_or(Error::Path)?;
        if sid!=user&&sid!=system.as_ref()&&!(bootstrap&&sid==admins.as_ref()){
            return Err(Error::Path);
        }
        let f=ace.flags().bits();
        if f&!0x1f!=0||(protected&&f&0x10!=0)||(pipe&&f!=0){return Err(Error::Path);}
        if ace.mask().bits()==0{return Err(Error::Path);}
        // At least one real grant to the selected user, not inherit-only.
        if sid==user&&f&0x08==0{usable_owner=true;}
    }
    if !usable_owner{return Err(Error::Path);}
    Ok(())
}
fn check_handle<H:AsRawHandle>(principal:&Principal,handle:&H,protected:bool,pipe:bool)->Result<(),Error>{
    principal.recheck()?;
    let user:LocalBox<Sid>=principal.sid().parse().map_err(|_|Error::Identity)?;
    let sd=GetSecurityInfo(handle,SeObjectType::SE_FILE_OBJECT,SecurityInformation::Owner|SecurityInformation::Dacl)
        .map_err(|_|Error::Path)?;
    validate(&sd,user.as_ref(),protected,pipe)?;
    principal.recheck()
}
pub fn check_pipe<H:AsRawHandle>(principal:&Principal,pipe:&H)->Result<(),Error>{
    check_handle(principal,pipe,true,true)
}
fn check_path(principal:&Principal,path:&Path,directory:bool,protected:bool)->Result<(),Error>{
    canonical(path,!directory)?;
    let mut opts=OpenOptions::new();
    opts.access_mode(READ_CONTROL|READ_ATTRIBUTES).share_mode(0x1|0x2)
        .custom_flags(OPEN_REPARSE_POINT|if directory{BACKUP_SEMANTICS}else{0});
    let handle=opts.open(path).map_err(|_|Error::Path)?;
    let meta=handle.metadata().map_err(|_|Error::Path)?;
    if meta.is_dir()!=directory||(!directory&&!meta.is_file())||meta.file_attributes()&REPARSE!=0{
        return Err(Error::Path);
    }
    check_handle(principal,&handle,protected,false)?;
    // No-delete handle remains held for both samples. Canonicalization also
    // refuses redirected ancestors; this is not protection from malicious
    // same-owner ACL changes after the handle closes.
    canonical(path,!directory)?;
    check_handle(principal,&handle,protected,false)
}
pub fn check_private_directory(owner:&OwnerId,path:&Path)->Result<(),Error>{
    let principal=Principal::current()?;
    if principal.owner()!=owner{return Err(Error::Identity);}
    check_path(&principal,path,true,true)
}
/// Set the exact owner and protected DACL only on a just-created,
/// still-empty object under an already checked private parent. Never
/// use this to adopt or repair existing state.
fn finish_fresh(principal:&Principal,handle:&mut File,path:&Path,directory:bool,bootstrap:bool)->Result<(),Error>{
    principal.recheck()?;
    let meta=handle.metadata().map_err(|_|Error::Path)?;
    if meta.is_dir()!=directory||(!directory&&(!meta.is_file()||meta.len()!=0))||
        meta.file_attributes()&REPARSE!=0{return Err(Error::Path);}
    if directory&&fs::read_dir(path).map_err(|_|Error::Io)?.next().is_some(){return Err(Error::Uncertain);}
    let user:LocalBox<Sid>=principal.sid().parse().map_err(|_|Error::Identity)?;
    let default:LocalBox<Sid>=principal.default_owner_sid()?.parse().map_err(|_|Error::Identity)?;
    let sd=GetSecurityInfo(handle,SeObjectType::SE_FILE_OBJECT,SecurityInformation::Owner|SecurityInformation::Dacl)
        .map_err(|_|Error::Path)?;
    if sd.owner()!=Some(user.as_ref())&&sd.owner()!=Some(default.as_ref()){return Err(Error::Identity);}
    validate_dacl_scope(&sd,user.as_ref(),false,false,bootstrap)?;
    let sid=principal.sid();
    let inheritance=if directory{"OICI"}else{""};
    let descriptor:LocalBox<SecurityDescriptor>=format!("O:{sid}D:P(A;{inheritance};FA;;;{sid})(A;{inheritance};FA;;;SY)")
        .parse().map_err(|_|Error::Path)?;
    let dacl=descriptor.dacl().ok_or(Error::Path)?;
    principal.recheck()?;
    let changed_owner=sd.owner()!=Some(user.as_ref());
    let info=SecurityInformation::Dacl|SecurityInformation::ProtectedDacl;
    let (info,owner)=if changed_owner{(info|SecurityInformation::Owner,Some(user.as_ref()))}else{(info,None)};
    SetSecurityInfo(handle,SeObjectType::SE_FILE_OBJECT,info,owner,None,Some(dacl),None)
        .map_err(|_|Error::Path)?;
    check_handle(principal,handle,true,false)?;
    canonical(path,!directory)?;
    if directory{
        if fs::read_dir(path).map_err(|_|Error::Io)?.next().is_some(){return Err(Error::Uncertain);}
    }else if handle.metadata().map_err(|_|Error::Io)?.len()!=0{return Err(Error::Uncertain);}
    Ok(())
}
/// Only the three fixed names used by current offline provisioning.
pub(in crate::claude::manual::native::catalog) fn create_native_file(principal:&Principal,root:&Path,name:&str)->Result<File,Error>{
    if !matches!(name,"claude-manual.lock"|"claude-profiles-v1.pending"|"claude-external-state-v2"){
        return Err(Error::Path);
    }
    check_path(principal,root,true,true)?;
    let path=root.join(name);
    let mut options=OpenOptions::new();
    options.write(true).read(true).create_new(true)
        .access_mode(0x8000_0000|0x4000_0000|READ_CONTROL|WRITE_DAC|WRITE_OWNER)
        .share_mode(0x1|0x2).custom_flags(OPEN_REPARSE_POINT);
    let mut handle=options.open(&path).map_err(|_|Error::Io)?;
    finish_fresh(principal,&mut handle,&path,false,false)?;
    check_path(principal,root,true,true)?;
    check_handle(principal,&handle,true,false)?;
    Ok(handle)
}
pub(super) fn ensure_journal_lock(principal:&Principal,root:&Path)->Result<(),Error>{
    let path=root.join("claude-manual.lock");
    match fs::symlink_metadata(&path){
        Ok(_)=>check_path(principal,&path,false,false),
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{
            let file=create_native_file(principal,root,"claude-manual.lock")?;
            file.sync_all().map_err(|_|Error::Io)?;
            Ok(())
        }
        Err(_)=>Err(Error::Io),
    }
}

/// Create a new empty directory below an already private parent, then
/// set a protected owner/SYSTEM DACL on the held handle. Existing paths
/// are never adopted or modified. Failure preserves the empty directory
/// for trusted local inspection, not automatic retry or deletion.
pub(super) fn create_private_directory(principal:&Principal,parent:&Path,name:&str)->Result<std::path::PathBuf,Error>{
    // Fixed components (or generated profile name) only, not a path.
    if name.is_empty()||name.len()>80||!name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'){
        return Err(Error::Path);
    }
    check_path(principal,parent,true,true)?;
    let path=parent.join(name);
    // create_dir fails on any existing entry, including directories.
    fs::create_dir(&path).map_err(|_|Error::Io)?;
    canonical(&path,false)?;
    let mut opts=OpenOptions::new();
    opts.access_mode(READ_CONTROL|WRITE_DAC|WRITE_OWNER|READ_ATTRIBUTES).share_mode(0x1|0x2)
        .custom_flags(OPEN_REPARSE_POINT|BACKUP_SEMANTICS);
    let mut handle=opts.open(&path).map_err(|_|Error::Path)?;
    finish_fresh(principal,&mut handle,&path,true,false)?;
    check_path(principal,parent,true,true)?;
    check_handle(principal,&handle,true,false)?;
    Ok(path)
}
/// Validate the actual parent handle. Permit only the user's SID,
/// SYSTEM and Administrators; never a public, group-shared or foreign
/// owner directory. No change to the parent's ACL or existing contents.
fn bootstrap_parent(principal:&Principal,parent:&Path,handle:&File)->Result<(),Error>{
    principal.recheck()?;
    canonical(parent,false)?;
    let meta=handle.metadata().map_err(|_|Error::Path)?;
    if !meta.is_dir()||meta.file_attributes()&REPARSE!=0{return Err(Error::Path);}
    let user:LocalBox<Sid>=principal.sid().parse().map_err(|_|Error::Identity)?;
    let sd=GetSecurityInfo(handle,SeObjectType::SE_FILE_OBJECT,SecurityInformation::Owner|SecurityInformation::Dacl)
        .map_err(|_|Error::Path)?;
    if sd.owner()!=Some(user.as_ref()){return Err(Error::Identity);}
    validate_dacl_scope(&sd,user.as_ref(),false,false,true)?;
    principal.recheck()
}
pub(super) fn new_root_path(parent:&Path,name:&str)->Result<std::path::PathBuf,Error>{
    canonical(parent,false)?;
    if name.is_empty()||name.len()>80||!name.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-'){
        return Err(Error::Path);
    }
    let path=parent.join(name);
    if !super::super::super::path_shape(&path){return Err(Error::Path);}
    match fs::symlink_metadata(&path){
        Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Ok(path),
        Ok(_)=>Err(Error::Path),
        Err(_)=>Err(Error::Io),
    }
}
pub(super) fn create_store_root(principal:&Principal,parent:&Path,name:&str)->Result<std::path::PathBuf,Error>{
    let path=new_root_path(parent,name)?;
    let mut opts=OpenOptions::new();
    opts.access_mode(READ_CONTROL|READ_ATTRIBUTES).share_mode(0x1|0x2)
        .custom_flags(OPEN_REPARSE_POINT|BACKUP_SEMANTICS);
    let parent_handle=opts.open(parent).map_err(|_|Error::Path)?;
    bootstrap_parent(principal,parent,&parent_handle)?;
    // Exclusive creation, with no DB, control metadata or credentials
    // written until the empty directory is verified and protected.
    fs::create_dir(&path).map_err(|_|Error::Io)?;
    canonical(&path,false)?;
    let mut opts=OpenOptions::new();
    opts.access_mode(READ_CONTROL|WRITE_DAC|READ_ATTRIBUTES).share_mode(0x1|0x2)
        .custom_flags(OPEN_REPARSE_POINT|BACKUP_SEMANTICS);
    let mut handle=opts.open(&path).map_err(|_|Error::Path)?;
    // This path is normal-user only; the new directory must already
    // belong to that user, rather than needing WRITE_OWNER privileges.
    let user:LocalBox<Sid>=principal.sid().parse().map_err(|_|Error::Identity)?;
    let sd=GetSecurityInfo(&handle,SeObjectType::SE_FILE_OBJECT,SecurityInformation::Owner|SecurityInformation::Dacl)
        .map_err(|_|Error::Path)?;
    if sd.owner()!=Some(user.as_ref()){return Err(Error::Identity);}
    finish_fresh(principal,&mut handle,&path,true,true)?;
    bootstrap_parent(principal,parent,&parent_handle)?;
    check_handle(principal,&handle,true,false)?;
    Ok(path)
}
const NATIVE_FILES:&[&str]=&["claude-manual.lock","claude-manual.pending","claude-manual.lifecycle",
    "claude-profiles-v1.json","claude-profiles-v1.pending","claude-external-run-v1.pending","claude-external-state-v2"];
const PRODUCT_FILES:&[&str]=&["instance.lock","state.sqlite3","state.sqlite3-wal","state.sqlite3-shm","state.sqlite3-journal"];

fn check_files(principal:&Principal,root:&Path,names:&[&str])->Result<(),Error>{
    check_path(principal,root,true,true)?;
    // Never read credentials, enumerate home contents or follow reparse
    // points. The caller selects only a compile-time control-file list.
    for name in names{
        let path=root.join(name);
        match fs::symlink_metadata(&path){
            Ok(m) if m.is_file()&&m.file_attributes()&REPARSE==0=>check_path(principal,&path,false,false)?,
            Ok(_)=>return Err(Error::Path),
            Err(e) if e.kind()==std::io::ErrorKind::NotFound=>{},
            Err(_)=>return Err(Error::Io),
        }
    }
    check_path(principal,root,true,true)
}
pub(super) fn check_native_store(principal:&Principal,root:&Path)->Result<(),Error>{
    check_files(principal,root,NATIVE_FILES)
}
pub(super) fn check_store(principal:&Principal,root:&Path)->Result<(),Error>{
    check_native_store(principal,root)?;
    check_files(principal,root,PRODUCT_FILES)
}
/// Check the one product-owned workspace registry and its known control
/// files; no project content or credentials are opened.
pub(super) fn check_workspace_registry(principal:&Principal,root:&Path)->Result<(),Error>{
    check_store(principal,root)?;
    check_files(principal,&root.join("workspace-bindings"),&[
        "folder-bindings.lock","folder-bindings.json","worktree-create-intent.json",
        "remote-clone-intent.json","checkpoint-restore-intent.json",
    ])?;
    principal.recheck()
}
#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests{
    use super::*;
    const USER:&str="S-1-5-21-1-2-3-1001";
    fn policy(sddl:&str,protected:bool,pipe:bool)->Result<(),Error>{
        let sd:LocalBox<SecurityDescriptor>=sddl.parse().unwrap();
        let user:LocalBox<Sid>=USER.parse().unwrap();
        validate(&sd,user.as_ref(),protected,pipe)
    }
    #[test]
    fn provision_refuses_existing_or_invalid_component_before_mutation(){
        // Native tests require an interactive Windows token and a root
        // that already satisfies the private DACL contract. Even if the
        // environment is unavailable, an invalid name must fail closed.
        let Ok(principal)=Principal::current() else{return;};
        let d=tempfile::tempdir().unwrap();
        assert!(create_private_directory(&principal,d.path(),"../escape").is_err());
        assert!(create_private_directory(&principal,d.path(),"").is_err());
        let existing=d.path().join("existing");
        fs::create_dir(&existing).unwrap();
        assert!(create_private_directory(&principal,d.path(),"existing").is_err());
        assert!(existing.is_dir());
    }
    #[test]
    fn rejects_non_allow_ace_before_typed_access(){
        assert!(policy(&format!("O:{USER}D:P(D;;GA;;;WD)(A;;GA;;;{USER})"),true,false).is_err());
    }
    #[test]
    fn bootstrap_parent_policy_accepts_only_user_system_and_admins(){
        let user:LocalBox<Sid>=USER.parse().unwrap();
        let base=format!("O:{USER}D:(A;OICI;FA;;;{USER})(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)");
        let sd:LocalBox<SecurityDescriptor>=base.parse().unwrap();
        assert!(validate_dacl_scope(&sd,user.as_ref(),false,false,true).is_ok());
        assert!(validate_dacl(&sd,user.as_ref(),false,false).is_err());
        let public:LocalBox<SecurityDescriptor>=format!("{base}(A;;GR;;;WD)").parse().unwrap();
        assert!(validate_dacl_scope(&public,user.as_ref(),false,false,true).is_err());
    }
    #[test]
    fn protected_exact_owner_and_system_allowed(){
        assert!(policy(&format!("O:{USER}D:P(A;OICI;FA;;;{USER})(A;OICI;FA;;;SY)"),true,false).is_ok());
        assert!(policy(&format!("O:{USER}D:P(A;;GA;;;{USER})"),true,true).is_ok());
    }
    #[test]
    fn foreign_owner_world_admin_inherited_or_empty_rejected(){
        for s in [
            format!("O:SYD:P(A;;GA;;;{USER})"),
            format!("O:{USER}D:P(A;;GA;;;{USER})(A;;GR;;;WD)"),
            format!("O:{USER}D:P(A;;GA;;;{USER})(A;;GA;;;BA)"),
            format!("O:{USER}D:(A;;GA;;;{USER})"),
            format!("O:{USER}D:P"),
            format!("O:{USER}D:P(A;ID;GA;;;{USER})"),
            format!("O:{USER}D:P(D;;GA;;;WD)(A;;GA;;;{USER})"),
        ]{assert!(policy(&s,true,false).is_err(),"{s}");}
        assert!(policy(&format!("O:{USER}D:P(A;OI;GA;;;{USER})"),true,true).is_err());
    }
}
