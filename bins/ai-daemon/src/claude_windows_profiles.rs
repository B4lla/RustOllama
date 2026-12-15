//! Windows offline profile CLI and explicitly reviewed local foreground run.
//! No privilege elevation, automatic login, crash release or remote command.
use ai_persistence::Instance;
use ai_provider_gateway::{AccountId,claude::manual::native::{
    catalog::windows::{WindowsCatalog,WindowsRecovery,MaintenanceRecovery,LocalCatalog,Mode,Runtime,local_access::{LocalAccess,VerifiedBinary,system_root},desktop::{REPORT_FLAG,diagnostic_exit}},status}};
use std::{ffi::{OsStr,OsString},io::{self,IsTerminal,Read,Write},path::{Path,PathBuf}};

pub(super) const HELP:&str="\nClaude Windows profiles (opt-in claude-windows-profile-lab):\n  ai-daemon lab-claude-win-init <existing-private-parent> <new-name> --confirm-new-store (normal-user console)\n  ai-daemon lab-claude-win-verify <claude.exe>\n  ai-daemon lab-claude-win-list <dir>\n  ai-daemon lab-claude-win-preview <dir> <account> <claude.exe> <workspace|-> <open|resume|status|diagnostic|login|logout> --confirm\n  ai-daemon lab-claude-win-auth-report <dir> <account> <0|1> (bounded diagnostic JSON stdin)\n  ai-daemon lab-claude-win-fence-review <dir> (fixed Pending, native lease only)\n  ai-daemon lab-claude-win-fence-recover <dir> <review-token> --confirm-restart (normal-user console, same installation after full restart)\n  ai-daemon lab-claude-win-fence-init <dir> --confirm-maintenance (local admin console; once)\n  ai-daemon lab-claude-win-fence-resume-provision <dir> --confirm-maintenance (intact Provisioning only)\n  ai-daemon lab-claude-win-staging-review <dir>\n  ai-daemon lab-claude-win-staging-discard <dir> <review-token> --confirm-maintenance\n  ai-daemon lab-claude-win-run <dir> <account> <claude.exe> <workspace|-> <open|resume|status|diagnostic|login|logout> <review-token> --confirm-interactive (normal-user console)\n  ai-daemon lab-claude-win-create <dir> <account> --confirm-maintenance (local admin console)\n  ai-daemon lab-claude-win-remove <dir> <account> --confirm-maintenance (local admin console)\nUse '-' instead of workspace only for login/logout/status/diagnostic. Open/resume require a real workspace. List, preview, report and run use only the existing native Claude lease; no SQLite connection. Run requires a preprovisioned idle fence, normal-user interactive console and exact RUN and RELEASE confirmations. No automatic crash recovery; explicit recovery requires an eligible new-format record and a demonstrable restart. Init exclusively creates a new private root and initializes SQLite as the normal user. It never adopts an existing directory. Create/remove/fence-init require that protected local NTFS store and administrative volume flush. Preview verifies the signed native binary using cached certificate evidence; no Git Bash override.\n";
fn error(e:impl std::fmt::Debug)->io::Error{
    io::Error::other(format!("Claude Windows profile operation refused: {e:?}"))
}
fn account(raw:&OsStr)->Result<AccountId,io::Error>{
    AccountId::parse(raw.to_str().ok_or_else(||error("invalid account reference"))?).map_err(error)
}
fn mode(raw:&OsStr)->Option<Mode>{
    match raw.to_str()?{
        "open"=>Some(Mode::Open),"resume"=>Some(Mode::ResumePicker),
        "status"=>Some(Mode::AuthStatus),"diagnostic"=>Some(Mode::AuthDiagnostic),"login"=>Some(Mode::AuthLogin),
        "logout"=>Some(Mode::AuthLogout),_=>None,
    }
}
enum Operation{
    Init(String),Verify(PathBuf),List,Preview{account:AccountId,exe:PathBuf,workspace:Option<PathBuf>,mode:Mode},
    Run{account:AccountId,exe:PathBuf,workspace:Option<PathBuf>,mode:Mode,token:String,report_exit:bool},
    Report{account:AccountId,exit:i32},FenceReview,FenceInit,FenceRecover(String),ResumeProvision,StagingReview,StagingDiscard(String),Create(AccountId),Remove(AccountId),
}
fn canonical(path:&OsStr)->Result<PathBuf,io::Error>{
    ai_daemon::claude_windows_desktop::local_path(Path::new(path)).map_err(error)
}
fn workspace_arg(raw:&OsStr,mode:Mode)->Result<Option<PathBuf>,io::Error>{
    if raw=="-"{
        if mode.requires_workspace(){return Err(error("workspace required"));}
        return Ok(None);
    }
    canonical(raw).map(Some)
}
fn parse(args:&[OsString])->Result<Option<(Option<PathBuf>,Operation)>,io::Error>{
    let Some(command)=args.first().and_then(|x|x.to_str()) else{return Ok(None);};
    if !command.starts_with("lab-claude-win-"){return Ok(None);}
    let invalid=||error("invalid operation or arguments");
    if command=="lab-claude-win-verify"{
        let [_,exe]=args else{return Err(invalid());};
        return Ok(Some((None,Operation::Verify(canonical(exe)?))));
    }
    let [_,dir,rest @ ..]=args else{return Err(invalid());};
    // Parse the complete grammar before opening any storage.
    let op=match (command,rest){
        ("lab-claude-win-init",[name,flag]) if flag=="--confirm-new-store"=>{
            let name=name.to_str().filter(|s|!s.is_empty()&&s.len()<=80&&
                s.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'-')).ok_or_else(invalid)?;
            Operation::Init(name.to_owned())
        }
        ("lab-claude-win-list",[])=>Operation::List,
        ("lab-claude-win-preview",[id,exe,workspace,kind,flag]) if flag=="--confirm"=>{
            let mode=mode(kind).ok_or_else(invalid)?;
            Operation::Preview{account:account(id)?,exe:canonical(exe)?,workspace:workspace_arg(workspace,mode)?,mode}
        }
        ("lab-claude-win-auth-report",[id,exit]) if exit=="0"||exit=="1"=>
            Operation::Report{account:account(id)?,exit:if exit=="0"{0}else{1}},
        ("lab-claude-win-fence-review",[])=>Operation::FenceReview,
        ("lab-claude-win-fence-recover",[token,flag]) if flag=="--confirm-restart"=>{
            let token=token.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))
                .ok_or_else(invalid)?.to_owned();
            Operation::FenceRecover(token)
        }
        ("lab-claude-win-fence-init",[flag]) if flag=="--confirm-maintenance"=>Operation::FenceInit,
        ("lab-claude-win-fence-resume-provision",[flag]) if flag=="--confirm-maintenance"=>Operation::ResumeProvision,
        ("lab-claude-win-staging-review",[])=>Operation::StagingReview,
        ("lab-claude-win-staging-discard",[token,flag]) if flag=="--confirm-maintenance"=>{
            let token=token.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))
                .ok_or_else(invalid)?.to_owned();
            Operation::StagingDiscard(token)
        }
        ("lab-claude-win-run",[id,exe,workspace,kind,token,flag])
            if flag=="--confirm-interactive"||flag==REPORT_FLAG=>{
            let token=token.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f')))
                .ok_or_else(invalid)?.to_owned();
            let mode=mode(kind).ok_or_else(invalid)?;
            let report_exit=flag==REPORT_FLAG;
            if report_exit&&mode!=Mode::AuthDiagnostic{return Err(invalid());}
            Operation::Run{account:account(id)?,exe:canonical(exe)?,workspace:workspace_arg(workspace,mode)?,
                mode,token,report_exit}
        }
        ("lab-claude-win-create",[id,flag]) if flag=="--confirm-maintenance"=>Operation::Create(account(id)?),
        ("lab-claude-win-remove",[id,flag]) if flag=="--confirm-maintenance"=>Operation::Remove(account(id)?),
        _=>return Err(invalid()),
    };
    Ok(Some((Some(canonical(dir)?),op)))
}
fn hex(bytes:[u8;32])->String{bytes.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")}
fn report_input()->Result<Vec<u8>,io::Error>{
    let mut bytes=Vec::new();
    io::stdin().lock().take((status::MAX_REPORT_BYTES+1) as u64).read_to_end(&mut bytes)?;
    if bytes.is_empty()||bytes.len()>status::MAX_REPORT_BYTES{
        bytes.fill(0);return Err(error("invalid diagnostic report size"));
    }
    Ok(bytes)
}
fn local_console()->bool{
    io::stdin().is_terminal()&&io::stdout().is_terminal()&&io::stderr().is_terminal()
}
fn apply(root:&Path,access:LocalAccess,op:Operation,_raw:Option<&[u8]>)->Result<(),io::Error>{
    let op=match op{
        Operation::ResumeProvision=>{
            MaintenanceRecovery::resume_provisioning(root,access).map_err(error)?;
            println!("fixed_fence_provision_resumed=true state=idle");
            return Ok(());
        }
        Operation::StagingReview=>{
            let review=MaintenanceRecovery::staging_review(root,access).map_err(error)?;
            println!("staging_bytes={} committed_exists={} committed_profiles={} review_token={}",
                review.staged_bytes,review.committed_exists,review.committed_profiles,review.token);
            println!("Review only. No staged bytes promoted or removed.");
            return Ok(());
        }
        Operation::StagingDiscard(token)=>{
            MaintenanceRecovery::discard_staging(root,access,&token).map_err(error)?;
            println!("staging_discarded=true committed_preserved=true");
            return Ok(());
        }
        op=>op,
    };
    let mut catalog=WindowsCatalog::open(root,access).map_err(error)?;
    match op{
        Operation::FenceInit=>{
            catalog.provision_fixed_fence().map_err(error)?;
            println!("fixed_fence_provisioned=true state=idle");
        }
        Operation::Create(id)=>{catalog.create(id).map_err(error)?;println!("profile_created=true logged_in=unverified");}
        Operation::Remove(id)=>{catalog.remove(id).map_err(error)?;println!("registration_removed=true native_files_preserved=true");}
        _=>return Err(error("invalid offline maintenance operation")),
    }
    Ok(())
}
fn apply_local(root:&Path,op:Operation,raw:Option<&[u8]>)->Result<Option<u8>,io::Error>{
    let mut catalog=if matches!(&op,Operation::Run{..}){
        LocalCatalog::foreground(root)
    }else{LocalCatalog::inspect(root)}.map_err(error)?;
    match op{
        Operation::List=>{
            println!("fixed_fence_ready={}",catalog.fixed_fence_ready().map_err(error)?);
            for item in catalog.status().map_err(error)?{
                println!("account={} paths_available={} authorization=unverified",
                    item.account.account.as_str(),item.paths_available);
            }
        }
        Operation::Preview{account,exe,workspace,mode}=>{
            let review=catalog.preview_scoped(account,&exe,workspace.as_deref(),mode,Runtime{
                system_root:system_root().map_err(error)?,git_bash:None}).map_err(error)?;
            println!("external_only=true executed=false authorization=unverified publisher_verified=true");
            println!("account={} executable_sha256={} review_token={}",review.account().account.as_str(),
                hex(review.executable_sha256()),review.token());
            println!("executable={:?} workspace={:?} cwd={:?} args={:?}",review.executable(),review.workspace(),review.working_directory(),review.args());
            // Only already-reviewed local nonsecret paths. No shell text,
            // credentials, output capture or executable command generation.
            for (key,value) in review.environment(){println!("{key}={value:?}");}
            println!("Review only. No account login, billing or shared credential-store isolation verified.");
        }
        Operation::Report{account,exit}=>{
            let report=catalog.auth_report(account,raw.ok_or_else(||error("missing report"))?,exit)
                .map_err(error)?;
            println!("login={:?} plan={:?} identity_present={} expiry_present={} authorization=unverified",
                report.login,report.plan,report.identity_present,report.expiry_present);
        }
        Operation::Run{account,exe,workspace,mode,token,report_exit}=>{
            let review=catalog.preview_scoped(account,&exe,workspace.as_deref(),mode,Runtime{
                system_root:system_root().map_err(error)?,git_bash:None}).map_err(error)?;
            if token!=review.token(){return Err(error("review changed; run preview again"));}
            if mode==Mode::AuthDiagnostic{
                let report=catalog.run_diagnostic(&review,&token).map_err(error)?;
                println!("login={:?} plan={:?} identity_present={} expiry_present={} authorization=unverified",
                    report.login,report.plan,report.identity_present,report.expiry_present);
                if report_exit{return Ok(Some(diagnostic_exit(report).ok_or_else(||error("invalid report projection"))?));}
            }else{
                let status=catalog.run(&review,&token).map_err(error)?;
                println!("foreground_completed=true fence_released=true child_exit_code={:?} authorization=unverified",
                    status.code());
                // The wrapper itself completed cleanup, but a failed CLI
                // command must not appear successful to a desktop caller.
                // Keep provider-specific exit values out of the report protocol.
                if !status.success(){return Ok(Some(1));}
            }
        }
        _=>return Err(error("invalid native-only operation")),
    }
    Ok(None)
}

pub(super) async fn run(args:&[OsString])->Result<Option<u8>,Box<dyn std::error::Error>>{
    let Some((root,op))=parse(args)? else{return Ok(None);};
    let op=match op{
        Operation::Verify(exe)=>{
            let binary=VerifiedBinary::claude(&exe).map_err(error)?;
            println!("publisher_verified=true sha256={} executed=false",hex(binary.sha256()));
            return Ok(Some(0));
        }
        op=>op,
    };
    let root=root.ok_or_else(||error("missing private store"))?;
    let op=match op{
        Operation::Init(name)=>{
            // Here root is the existing selected parent, not an existing
            // store. Never initialize or replace a DB in an adopted path.
            let store=LocalAccess::create_store(&root,&name).map_err(error)?;
            let access=LocalAccess::inspect(&store).map_err(error)?;
            let instance=Instance::initialize(&store).await?;
            instance.close().await;
            let mut access=access;
            let owner=access.owner_id().clone();
            WindowsCatalog::check_store_before_open(&store,&mut access,&owner).map_err(error)?;
            println!("private_store_created=true database_initialized=true fixed_fence_ready=false path={:?}",store);
            println!("Next: close serve if running, then provision the fixed fence from the SAME user's elevated console.");
            io::stdout().flush()?;
            return Ok(Some(0));
        }
        op=>op,
    };
    let maintenance=matches!(&op,Operation::Create(_)|Operation::Remove(_)|Operation::FenceInit|
        Operation::ResumeProvision|Operation::StagingDiscard(_));
    let foreground=matches!(&op,Operation::Run{..}|Operation::FenceRecover(_));
    if (maintenance||foreground||matches!(&op,Operation::Preview{..}|Operation::FenceReview|Operation::StagingReview))&&!local_console(){
        return Err(error("local interactive console required").into());
    }
    // Fixed-session review and restart reconciliation use the existing
    // native lease. They cannot remove legacy markers or edit profiles.
    let op=match op{
        Operation::FenceReview=>{
            let recovery=WindowsRecovery::inspect_fixed_native(&root,false).map_err(error)?;
            println!("external_fence=true process_tree_release=unverified review_token={}",recovery.review().token);
            println!("No release performed. Independent proof of a restart is required.");
            io::stdout().flush()?;
            return Ok(Some(0));
        }
        Operation::FenceRecover(token)=>{
            WindowsRecovery::inspect_fixed_native(&root,true).map_err(error)?
                .recover_after_restart(&token).map_err(error)?;
            println!("fixed_fence_recovered=true state=idle prior_boot=true");
            io::stdout().flush()?;
            return Ok(Some(0));
        }
        other=>other,
    };
    // These operations neither query nor mutate the product database.
    // The existing native lock remains exclusive even while serve owns
    // SQLite. No silent fallback when either catalog/marker is uncertain.
    if matches!(&op,Operation::List|Operation::Preview{..}|Operation::Report{..}|Operation::Run{..}){
        let mut raw=if matches!(&op,Operation::Report{..}){Some(report_input()?)}else{None};
        let result=apply_local(&root,op,raw.as_deref());
        if let Some(bytes)=&mut raw{bytes.fill(0);}
        let exit=result?;
        io::stdout().flush()?;
        return Ok(Some(exit.unwrap_or(0)));
    }
    // Probe the actual volume barrier before opening or modifying the
    // catalog. Directory-changing maintenance still requires both leases.
    let access=if maintenance{LocalAccess::maintenance(&root)}
        else{LocalAccess::inspect(&root)}.map_err(error)?;
    let owner=access.owner_id().clone();
    let mut access=access;
    WindowsCatalog::check_store_before_open(&root,&mut access,&owner).map_err(error)?;
    // Offline administration still takes both locks in the established
    // order. It does not need SQLite; opening it as an elevated user may
    // create WAL/SHM files with a different default owner SID.
    let instance=Instance::lock_existing_offline(&root)?;
    WindowsCatalog::check_store_before_open(&root,&mut access,&owner).map_err(error)?;
    let result=apply(&root,access,op,None);
    drop(instance);
    result?;
    io::stdout().flush()?;
    Ok(Some(0))
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn account_only_scope_is_not_a_project_fallback(){
        for mode in [Mode::AuthLogin,Mode::AuthLogout,Mode::AuthStatus,Mode::AuthDiagnostic]{
            assert!(matches!(workspace_arg(OsStr::new("-"),mode),Ok(None)));
        }
        assert!(workspace_arg(OsStr::new("-"),Mode::Open).is_err());
        assert!(workspace_arg(OsStr::new("-"),Mode::ResumePicker).is_err());
    }
    #[test]
    fn only_fixed_modes(){
        assert_eq!(mode(OsStr::new("login")),Some(Mode::AuthLogin));
        assert_eq!(mode(OsStr::new("resume")),Some(Mode::ResumePicker));
        for value in ["--print","--dangerously-skip-permissions","api","login --console",""]{
            assert!(mode(OsStr::new(value)).is_none());
        }
    }
    #[test]
    fn unknown_and_unconfirmed_commands_refuse_before_storage(){
        let args=|items:&[&str]|items.iter().map(|x|OsString::from(*x)).collect::<Vec<_>>();
        assert!(parse(&args(&["lab-claude-win-run",r"C:\missing"])).is_err());
        assert!(parse(&args(&["lab-claude-win-create",r"C:\missing","a","--confirm"])).is_err());
        assert!(parse(&args(&["lab-claude-win-init",r"C:\missing","..","--confirm-new-store"])).is_err());
        assert!(parse(&args(&["lab-claude-win-init",r"C:\missing","new","--confirm"])).is_err());
        assert!(parse(&args(&["lab-claude-win-fence-release",r"C:\missing","token"])).is_err());
        assert!(parse(&args(&["lab-claude-win-fence-recover",r"C:\missing","bad-token","--confirm-restart"])).is_err());
        assert!(parse(&args(&["lab-claude-win-fence-init",r"C:\missing","--confirm"])).is_err());
        assert!(parse(&args(&["lab-claude-win-fence-resume-provision",r"C:\missing","--confirm"])).is_err());
        assert!(parse(&args(&["lab-claude-win-staging-discard",r"C:\missing","bad","--confirm-maintenance"])).is_err());
        assert!(parse(&args(&["lab-claude-win-run",r"C:\missing","a",r"C:\missing.exe",r"C:\workspace","login","bad-token","--confirm-interactive"])).is_err());
        let token="a".repeat(64);
        assert!(parse(&args(&["lab-claude-win-run",r"C:\missing","a",r"C:\missing.exe",r"C:\workspace","login",&token,REPORT_FLAG])).is_err());
        assert!(matches!(parse(&args(&["--help"])),Ok(None)));
    }
}
