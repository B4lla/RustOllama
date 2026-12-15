//! Explicit offline profile metadata maintenance. No authentication of a
//! provider by RustOllama, managed CLI launch, model/remote route or credential files.
//! The explicit unmanaged foreground command delegates interaction to the official binary.
//! The operator must trust all same-UID local code. Kernel UID is bound by
//! the existing instance database; both instance and journal leases are held.
use ai_domain::OwnerId;
use ai_persistence::{Instance,StoreError};
use ai_provider_gateway::{AccountId,AccountKey,ProviderId,claude::manual::{
    config_review::Inventory,journal::Journal,native::{Profile,catalog::{Catalog,ExternalRecovery,StagingRecovery}},
}};
use std::{ffi::OsString,fs,io::{self,IsTerminal,Read,Write},os::unix::fs::DirBuilderExt,path::Path};
use ai_provider_gateway::claude::manual::native::{external,status};

pub(super) const HELP:&str="\nClaude profile metadata (Linux, feature claude-profile-lab, offline only):\n  ai-daemon lab-claude-profile-list <dir>\n  ai-daemon lab-claude-profile-external <dir> <account> --confirm (local operator only)\n  ai-daemon lab-claude-profile-launch-preview <dir> <account> <executable> <workspace> <open|resume> --confirm (manual external terminal only)\n  ai-daemon lab-claude-profile-run-external <dir> <account> <executable> <workspace> <open|resume> <sha256> --confirm-unmanaged (foreground TTY only)\n  ai-daemon lab-claude-profile-external-review <dir>\n  ai-daemon lab-claude-profile-external-release <dir> <review-token> --confirm-no-processes (local TTY only)\n  ai-daemon lab-claude-profile-auth-report <dir> <account> <0|1> (official auth status JSON stdin; diagnostic only)\n  ai-daemon lab-claude-profile-inspect <dir> <account> <workspace>\n  ai-daemon lab-claude-profile-inspect <dir> <account> <workspace> --managed <dir>\n  ai-daemon lab-claude-profile-create <dir> <account> --confirm\n  ai-daemon lab-claude-profile-add <dir> <account> <home> <config> <temp> --confirm\n  ai-daemon lab-claude-profile-remove <dir> <account> --confirm\n  ai-daemon lab-claude-profile-staging <dir>\n  ai-daemon lab-claude-profile-discard <dir> <review-token> --confirm\n";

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
        ("lab-claude-profile-list"|"lab-claude-profile-staging"|"lab-claude-profile-external-review",[])=>true,
        ("lab-claude-profile-external-release",[token,flag])=>flag=="--confirm-no-processes"&&token.to_str().is_some_and(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),
        ("lab-claude-profile-inspect",[_,_])=>true,
        ("lab-claude-profile-external",[_,flag])=>flag=="--confirm",
        ("lab-claude-profile-launch-preview",[_,_,_,mode,flag])=>flag=="--confirm"&&(mode=="open"||mode=="resume"),
        ("lab-claude-profile-run-external",[_,_,_,mode,hash,flag])=>flag=="--confirm-unmanaged"&&
            (mode=="open"||mode=="resume")&&hash.to_str().is_some_and(|s|s.len()==64&&
                s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))),
        ("lab-claude-profile-auth-report",[_,code])=>code=="0"||code=="1",
        ("lab-claude-profile-inspect",[_,_,flag,_])=>flag=="--managed",
        ("lab-claude-profile-add",[_,_,_,_,confirm])|
        ("lab-claude-profile-create"|"lab-claude-profile-remove"|"lab-claude-profile-discard",[_,confirm])=>confirm=="--confirm",
        _=>false,
    }
}
fn create_private(path:&Path)->Result<(),io::Error>{
    fs::DirBuilder::new().mode(0o700).create(path)
}
/// Create empty isolated directories; never adopt or delete existing paths.
/// If a subsequent write fails, preserve the directories for manual review.
fn provision(dir:&Path,catalog:&mut Catalog,account:AccountKey)->Result<(),io::Error>{
    if catalog.accounts().map_err(error)?.contains(&account){return Err(error("profile already registered"));}
    // Reject non-normal account path components before any mkdir. The
    // account ID is a logical identifier, never a path traversal capability.
    let mut components=Path::new(account.account.as_str()).components();
    if !matches!(components.next(),Some(std::path::Component::Normal(_)))||components.next().is_some(){
        return Err(error("invalid account directory component"));
    }
    let parent=dir.join("claude-profile-homes");
    match create_private(&parent){
        Ok(())=>{},
        Err(e) if e.kind()==io::ErrorKind::AlreadyExists=>{},
        Err(e)=>return Err(e),
    }
    let parent=ai_ipc::linux::checked_directory(&parent).map_err(error)?;
    let home=parent.join(account.account.as_str());
    create_private(&home)?;
    let config=home.join("config");let temp=home.join("temp");
    create_private(&config)?;create_private(&temp)?;
    for path in [&home,&config,&temp]{
        if ai_ipc::linux::checked_directory(path).map_err(error)?!=*path{return Err(error("noncanonical profile path"));}
    }
    let profile=Profile::new(account,&home,&config,&temp).map_err(error)?;
    catalog.register(profile).map_err(error)
}
/// No arbitrary JSON values, hashes, filesystem paths or model identifiers
/// are printed. These are declarations, not entitlement or effective state.
fn print_settings(inventory:&Inventory){
    println!("authorization=unverified effective_configuration=unverified model_availability=unknown");
    for item in inventory.items(){
        println!("source={:?} presence={:?} findings={:?} server_count={} prohibited={}",
            item.source,item.presence,item.findings,item.server_count,item.prohibited);
    }
    for option in inventory.declared_options(){
        println!("source={:?} declared_model={:?} declared_effort={:?} declared_max_effort={:?} declared_permissions={:?} declared_model_count={:?} overrides={} fallback={} picker={}",
            option.source,option.model,option.effort,option.max_effort,option.permissions,
            option.declared_model_count,option.has_model_overrides,option.has_fallback,option.has_model_picker);
    }
}
/// Accepts only fixed operations, no caller-supplied owner or credentials.
fn apply(dir:&Path,owner:OwnerId,command:&str,rest:&[OsString],report:Option<&[u8]>)->Result<(),io::Error>{
    if !valid(command,rest){return Err(error("invalid operation"));}
    let journal=Journal::open(dir).map_err(error)?;
    match (command,rest){
        ("lab-claude-profile-list",[])=>{
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            for item in catalog.status().map_err(error)?{
                println!("account={} paths_available={} authorization=unverified",item.account.account.as_str(),item.paths_available);
            }
        }
        ("lab-claude-profile-inspect",[account,workspace])|
        ("lab-claude-profile-inspect",[account,workspace,_,_])=>{
            let account=key(&owner,account)?;
            let workspace=ai_ipc::linux::checked_directory(Path::new(workspace)).map_err(error)?;
            let managed=if let [_,_,_,path]=rest{
                Some(ai_ipc::linux::checked_directory(Path::new(path)).map_err(error)?)
            }else{None};
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            let inventory=catalog.inspect_settings(&account,&workspace,managed.as_deref()).map_err(error)?;
            print_settings(&inventory);
        }
        ("lab-claude-profile-external",[account,_])=>{
            let account=key(&owner,account)?;
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            let paths=catalog.external_paths(&account).map_err(error)?;
            // Explicitly display only private directory metadata, escaped for
            // human viewing, not executable shell text or a spawn request.
            println!("external_cli_only=true authorization=unverified");
            println!("HOME={:?}",paths.home);
            println!("CLAUDE_CONFIG_DIR={:?}",paths.config);
            println!("TMPDIR={:?}",paths.temp);
            println!("Use these directories in a separate trusted native terminal. Remove inherited API keys, OAuth tokens and alternate provider settings. Run official claude auth login, auth status or auth logout there, then verify account and billing in Claude Code itself.");
            println!("Do not run an external CLI for this profile concurrently with RustOllama's native session service.");
        }
        ("lab-claude-profile-launch-preview",[account,exe,workspace,mode,_])=>{
            let account=key(&owner,account)?;
            let mode=if mode=="open"{external::Mode::Open}else{external::Mode::ResumePicker};
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            let preview=catalog.external_launch_preview(&account,Path::new(exe),Path::new(workspace),mode)
                .map_err(error)?;
            println!("external_only=true executed=false authorization=unverified");
            println!("executable_sha256={}",preview.sha256_hex());
            println!("Review the official executable and workspace. No publisher, account, subscription or billing verification is implied.");
            println!("Run manually in a separate trusted POSIX shell; do not run concurrently with the managed service. Clean environment may require native browser or desktop setup.");
            println!("Verify login and billing in Claude Code; resume only conversations belonging to this account.");
            println!("{}",preview.command());
        }
        ("lab-claude-profile-external-review",[])=>{
            let recovery=ExternalRecovery::inspect(journal,owner).map_err(error)?;
            println!("external_fence=true process_tree_release=unverified review_token={}",recovery.review().token);
            println!("Verify every Claude process and background session has exited before releasing this marker.");
        }
        ("lab-claude-profile-external-release",[token,_])=>{
            if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
                return Err(error("external recovery requires a local TTY"));
            }
            let recovery=ExternalRecovery::inspect(journal,owner).map_err(error)?;
            let _catalog=recovery.release(token.to_str().ok_or_else(||error("invalid token"))?).map_err(error)?;
            println!("external_fence_released=true operator_confirmed=true process_tree_release=unverified");
        }
        ("lab-claude-profile-run-external",[account,exe,workspace,mode,hash,_])=>{
            // A real terminal is a prerequisite, not proof of human origin.
            // Never expose this command via IPC, scheduler, model or GUI tools.
            if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){
                return Err(error("external foreground run requires a local TTY"));
            }
            let account=key(&owner,account)?;
            let mode=if mode=="open"{external::Mode::Open}else{external::Mode::ResumePicker};
            let mut catalog=Catalog::open(journal,owner).map_err(error)?;
            let preview=catalog.external_launch_preview(&account,Path::new(exe),Path::new(workspace),mode)
                .map_err(error)?;
            let hash=hash.to_str().ok_or_else(||error("invalid reviewed hash"))?;
            let mut child=preview.foreground_command(hash).map_err(error)?;
            // No shell and no pipes: the native CLI owns all interaction.
            // Both leases remain held while this direct foreground child
            // runs. They are NOT a process-tree containment mechanism.
            println!("Unmanaged external CLI; verify account and billing in Claude Code. Use /usage to view official limits. Exit all Claude processes before starting another profile or the managed daemon.");
            println!("Starting the reviewed executable in the foreground. RustOllama does not capture output or authenticate the account.");
            io::stdout().flush()?;
            catalog.begin_external_run(&account).map_err(error)?;
            let result=child.status()?;
            // Keep the catalog alive across the direct child's wait.
            drop(catalog);
            println!("external_direct_child_exited=true process_tree_release=unverified external_fence=true");
            println!("Use lab-claude-profile-external-review and then explicitly release only after verifying no external Claude processes remain.");
            if !result.success(){return Err(error("external CLI returned a non-success status"));}
        }
        ("lab-claude-profile-auth-report",[account,code])=>{
            let account=key(&owner,account)?;
            let code=if code=="0"{0}else{1};
            let catalog=Catalog::open(journal,owner).map_err(error)?;
            catalog.check_private_profile(&account).map_err(error)?;
            let report=catalog.inspect_auth_report(&account,report.ok_or_else(||error("missing report"))?,code).map_err(error)?;
            println!("reported_login={:?} reported_plan={:?} reported_identity_present={} reported_expiry_present={} authorization=unverified",
                report.login,report.plan,report.identity_present,report.expiry_present);
        }
        ("lab-claude-profile-create",[account,_])=>{
            let mut catalog=Catalog::open(journal,owner.clone()).map_err(error)?;
            provision(dir,&mut catalog,key(&owner,account)?)?;
            println!("profile_registered=true directories_created=true authorization=unverified");
        }
        ("lab-claude-profile-add",[account,home,config,temp,_])=>{
            let home=ai_ipc::linux::checked_directory(Path::new(home)).map_err(error)?;
            let config=ai_ipc::linux::checked_directory(Path::new(config)).map_err(error)?;
            let temp=ai_ipc::linux::checked_directory(Path::new(temp)).map_err(error)?;
            let profile=Profile::new(key(&owner,account)?,&home,&config,&temp).map_err(error)?;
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
    // Do not wait for human stdin while holding either ownership lease.
    let report=if command=="lab-claude-profile-auth-report"{
        let mut bytes=Vec::new();
        io::stdin().lock().take((status::MAX_REPORT_BYTES+1) as u64).read_to_end(&mut bytes)?;
        if bytes.len()>status::MAX_REPORT_BYTES{return Err(error("report too large").into());}
        Some(bytes)
    }else{None};
    let dir=ai_ipc::linux::checked_directory(Path::new(dir))?;
    let uid=ai_ipc::linux::local_uid()?;
    // The existing instance lease prevents concurrent daemon/maintenance;
    // Journal's separate lease also excludes a native session owner.
    let db=Instance::open(&dir).await?;
    let result=async{
        let owner=db.local_owner_id(uid).await?.ok_or(StoreError::OwnerBinding)?;
        apply(&dir,owner,command,rest,report.as_deref())?;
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
    use std::{os::unix::fs::PermissionsExt,path::PathBuf};
    fn private()->tempfile::TempDir{
        let d=tempfile::tempdir().unwrap();
        fs::set_permissions(d.path(),fs::Permissions::from_mode(0o700)).unwrap();d
    }
    fn args(command:&str,root:&Path,rest:&[OsString])->Vec<OsString>{
        let mut a=vec![command.into(),root.as_os_str().into()];a.extend_from_slice(rest);a
    }
    fn profile_args(root:&Path)->(Vec<OsString>,PathBuf){
        let home=root.join("profile");let config=home.join("config");let temp=home.join("temp");
        for path in [&home,&config,&temp]{create_private(path).unwrap();}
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

    #[tokio::test(flavor="current_thread")]
    async fn create_from_scratch_and_remove_preserves_native_home(){
        let d=private();let root=fs::canonicalize(d.path()).unwrap();
        let db=Instance::initialize(&root).await.unwrap();let owner=OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(),&owner).await.unwrap();db.close().await;
        let command=args("lab-claude-profile-create",&root,&["fresh".into(),"--confirm".into()]);
        assert!(run(&command).await.unwrap());
        let home=root.join("claude-profile-homes/fresh");
        for path in [&home,&home.join("config"),&home.join("temp")]{
            assert_eq!(fs::metadata(path).unwrap().permissions().mode()&0o077,0);
        }
        assert!(run(&command).await.is_err());
        let c=Catalog::open(Journal::open(&root).unwrap(),owner.clone()).unwrap();
        assert_eq!(c.status().unwrap().len(),1);assert!(c.status().unwrap()[0].paths_available);drop(c);
        assert!(run(&args("lab-claude-profile-remove",&root,&["fresh".into(),"--confirm".into()])).await.unwrap());
        assert!(home.join("config").is_dir());
        // A removed registration does not authorize adoption of its old home.
        assert!(run(&command).await.is_err());
    }
    #[tokio::test(flavor="current_thread")]
    async fn create_refuses_existing_unregistered_home(){
        let d=private();let root=fs::canonicalize(d.path()).unwrap();
        let db=Instance::initialize(&root).await.unwrap();let owner=OwnerId::parse("owner").unwrap();
        db.bind_local_owner(ai_ipc::linux::local_uid().unwrap(),&owner).await.unwrap();db.close().await;
        let parent=root.join("claude-profile-homes");create_private(&parent).unwrap();
        let home=parent.join("existing");create_private(&home).unwrap();
        fs::write(home.join("sentinel"),b"preserve").unwrap();
        assert!(run(&args("lab-claude-profile-create",&root,&["existing".into(),"--confirm".into()])).await.is_err());
        assert_eq!(fs::read(home.join("sentinel")).unwrap(),b"preserve");
        let c=Catalog::open(Journal::open(&root).unwrap(),owner).unwrap();assert!(c.accounts().unwrap().is_empty());
    }
}
