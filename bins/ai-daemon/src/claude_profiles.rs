//! Explicit offline profile metadata maintenance. No authentication of a
//! provider, CLI launch, model/remote route or access to credential files.
//! The operator must trust all same-UID local code. Kernel UID is bound by
//! the existing instance database; both instance and journal leases are held.
use ai_domain::OwnerId;
use ai_persistence::{Instance,StoreError};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,claude::manual::{
    journal::Journal,native::{Profile,catalog::{Catalog,StagingRecovery}},
}};
use std::{ffi::OsString,io,path::Path};

pub(super) const HELP:&str="\nClaude profile metadata (Linux, feature claude-profile-lab, offline only):\n  ai-daemon lab-claude-profile-list <dir>\n  ai-daemon lab-claude-profile-add <dir> <account> <home> <config> <temp> --confirm\n  ai-daemon lab-claude-profile-remove <dir> <account> --confirm\n  ai-daemon lab-claude-profile-staging <dir>\n  ai-daemon lab-claude-profile-discard <dir> <review-token> --confirm\n";

fn error(e:impl std::fmt::Debug)->io::Error{
    io::Error::other(format!("Claude profile maintenance refused: {e:?}"))
}
fn key(owner:&OwnerId,account:&OsString)->Result<AccountKey,io::Error>{
    Ok(AccountKey{owner:owner.clone(),
        provider:ProviderId::parse("claude").map_err(error)?,
        account:AccountId::parse(account.to_str().ok_or_else(||error("invalid account reference"))?).map_err(error)?})
}
fn valid(command:&str,rest:&[OsString])->bool{
    match (command,rest){
        ("lab-claude-profile-list"|"lab-claude-profile-staging",[])=>true,
        ("lab-claude-profile-add",[_,_,_,_,confirm])|
        ("lab-claude-profile-remove"|"lab-claude-profile-discard",[_,confirm])=>confirm=="--confirm",
        _=>false,
    }
}
/// Accepts only fixed operations, no caller-supplied owner or credentials.
fn apply(dir:&Path,owner:OwnerId,command:&str,rest:&[OsString])->Result<(),io::Error>{
    if !valid(command,rest){return Err(error("invalid operation"));}
    let journal=Journal::open(dir).map_err(error)?;
    match (command,rest){
        ("lab-claude-profile-list",[])=>{
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            for item in catalog.accounts().map_err(error)?{
                println!("account={} authorization=unverified",item.account.as_str());
            }
        }
        ("lab-claude-profile-add",[account,home,config,temp,_])=>{
            let profile=Profile::new(key(&owner,account)?,Path::new(home),Path::new(config),Path::new(temp)).map_err(error)?;
            let mut catalog=Catalog::open(journal,owner).map_err(error)?;
            catalog.register(profile).map_err(error)?;
            println!("profile_registered=true authorization=unverified");
        }
        ("lab-claude-profile-remove",[account,_])=>{
            let account=key(&owner,account)?;
            let mut catalog=Catalog::open(journal,owner).map_err(error)?;
            catalog.remove(&account).map_err(error)?;
            println!("profile_removed=true native_files_deleted=false");
        }
        ("lab-claude-profile-staging",[])=>{
            let recovery=StagingRecovery::inspect(journal,owner).map_err(error)?;
            let review=recovery.review();
            println!("staged_bytes={} committed_exists={} committed_profiles={} review_token={}",
                review.staged_bytes,review.committed_exists,review.committed_profiles,review.token);
        }
        ("lab-claude-profile-discard",[token,_])=>{
            let token=token.to_str().ok_or_else(||error("invalid review token"))?;
            if token.len()!=64||!token.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){
                return Err(error("invalid review token"));
            }
            let recovery=StagingRecovery::inspect(journal,owner).map_err(error)?;
            let _catalog=recovery.discard(token).map_err(error)?;
            println!("staging_discarded=true committed_profiles_preserved=true");
        }
        _=>return Err(error("invalid operation")),
    }
    Ok(())
}
pub(super) async fn run(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,rest @ ..]=args else{return Ok(false);};
    let Some(command)=cmd.to_str() else{return Ok(false);};
    if !valid(command,rest){return Ok(false);}
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    // The existing instance lease prevents concurrent daemon/maintenance;
    // Journal's separate lease also excludes a native session owner.
    let db=Instance::open(&dir).await?;
    let result=async{
        let owner=db.local_owner_id(uid).await?.ok_or(StoreError::OwnerBinding)?;
        apply(&dir,owner,command,rest)?;
        Ok::<(),Box<dyn std::error::Error>>(())
    }.await;
    db.close().await;
    result?;
    Ok(true)
}

#[cfg(test)]
#[allow(clippy::unwrap_used,clippy::expect_used)]
mod tests{
    use super::*;
    use std::{fs,os::unix::fs::PermissionsExt,path::PathBuf};
    fn private()->tempfile::TempDir{
        let d=tempfile::tempdir().unwrap();
        fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();d
    }
    fn args(command:&str,root:&Path,rest:&[OsString])->Vec<OsString>{
        let mut a=vec![command.into(),root.as_os_str().into()];a.extend_from_slice(rest);a
    }
    fn profile_args(root:&Path)->(Vec<OsString>,PathBuf){
        let home=root.join("profile");let config=home.join("config");let temp=home.join("temp");
        fs::create_dir_all(&config).unwrap();fs::create_dir_all(&temp).unwrap();
        (vec!["account".into(),home.as_os_str().into(),config.into_os_string(),temp.into_os_string(),"--confirm".into()],home)
    }
    #[tokio::test(flavor="current_thread")]
    async fn offline_commands_require_bound_owner_and_both_leases(){
        let d=private();let root=fs::canonicalize(d.path()).unwrap();
        let db=Instance::initialize(&root).await.unwrap();db.close().await;
        let list=args("lab-claude-profile-list",&root,&[]);
        assert!(run(&list).await.is_err());
        let db=Instance::open(&root).await.unwrap();
        let owner=OwnerId::parse("owner").unwrap();
        let uid=ai_ipc::linux::local_uid().unwrap();
        db.bind_local_owner(uid,&owner).await.unwrap();
        assert_eq!(db.local_owner_id(uid).await.unwrap(),Some(owner.clone()));
        assert!(db.local_owner_id(uid.wrapping_add(1)).await.unwrap().is_none());
        assert!(run(&list).await.is_err());db.close().await;
        let journal=Journal::open(&root).unwrap();assert!(run(&list).await.is_err());drop(journal);
        assert!(run(&list).await.unwrap());
    }
    #[tokio::test(flavor="current_thread")]
    async fn add_and_remove_only_registration(){
        let d=private();let root=fs::canonicalize(d.path()).unwrap();
        let db=Instance::initialize(&root).await.unwrap();let owner=OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(),&owner).await.unwrap();db.close().await;
        let (mut values,home)=profile_args(&root);
        let confirm=values.pop().unwrap();
        assert!(!run(&args("lab-claude-profile-add",&root,&values)).await.unwrap());
        values.push(confirm);
        assert!(run(&args("lab-claude-profile-add",&root,&values)).await.unwrap());
        let c=Catalog::open(Journal::open(&root).unwrap(),owner.clone()).unwrap();
        assert_eq!(c.accounts().unwrap().len(),1);drop(c);
        assert!(run(&args("lab-claude-profile-remove",&root,&["account".into(),"--confirm".into()])).await.unwrap());
        let c=Catalog::open(Journal::open(&root).unwrap(),owner).unwrap();
        assert!(c.accounts().unwrap().is_empty());assert!(home.join("config").is_dir());
    }
    #[tokio::test(flavor="current_thread")]
    async fn staging_discard_requires_current_exact_review(){
        let d=private();let root=fs::canonicalize(d.path()).unwrap();
        let db=Instance::initialize(&root).await.unwrap();let owner=OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(),&owner).await.unwrap();db.close().await;
        let staged=root.join("claude-profiles-v1.pending");
        fs::write(&staged,b"interrupted").unwrap();
        fs::set_permissions(&staged,fs::Permissions::from_mode(0o600)).unwrap();
        let recovery=StagingRecovery::inspect(Journal::open(&root).unwrap(),owner).unwrap();
        let token=recovery.review().token.clone();drop(recovery);
        assert!(run(&args("lab-claude-profile-discard",&root,&["0".repeat(64).into(),"--confirm".into()])).await.is_err());
        assert!(staged.exists());
        assert!(run(&args("lab-claude-profile-discard",&root,&[token.into(),"--confirm".into()])).await.unwrap());
        assert!(!staged.exists());
    }
}
