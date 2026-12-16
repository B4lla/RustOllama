//! Explicit local Windows CLI. Shared desktop handoff uses exactly this grammar.
use ai_persistence::Instance;
use ai_provider_gateway::{AccountId,claude::manual::native::{catalog::windows::{self,foreground::{self,LocalCatalog,Mode},installation::VerifiedBinary,maintenance,desktop::{REPORT_FLAG,diagnostic_exit}},status}};
use std::{ffi::{OsStr,OsString},io::{self,IsTerminal,Read,Write},path::{Path,PathBuf}};
pub(super) const HELP:&str="\nClaude Windows (opt-in claude-windows-profile-lab):\n  lab-claude-win-init <parent> <new-name> --confirm-new-store\n  lab-claude-win-verify <claude.exe>\n  lab-claude-win-list <dir>\n  lab-claude-win-preview <dir> <account> <exe> <workspace|-> <open|resume|status|diagnostic|login|logout> --confirm\n  lab-claude-win-run <dir> <account> <exe> <workspace|-> <mode> <review-token> --confirm-interactive\n  lab-claude-win-auth-report <dir> <account> <0|1>\n  lab-claude-win-fence-review <dir>\n  lab-claude-win-fence-recover <dir> <token> --confirm-restart\n  lab-claude-win-fence-init <dir> --confirm-maintenance\n  lab-claude-win-fence-resume-provision <dir> --confirm-maintenance\n  lab-claude-win-create <dir> <account> --confirm-maintenance\n";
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
    Report{account:AccountId,exit:i32},FenceReview,FenceInit,FenceRecover(String),ResumeProvision,Create(AccountId),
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
            let store=foreground::create_store(&root,&name).map_err(error)?;
            let instance=Instance::initialize(&store).await?;
            instance.close().await;
            foreground::check_product_store(&store).map_err(error)?;
            println!("private_store_created=true database_initialized=true fixed_fence_ready=false path={:?}",store);
            return Ok(Some(0));
        }
        op=>op,
    };
    if matches!(&op,Operation::Create(_)|Operation::FenceInit|Operation::ResumeProvision){
        if !local_console(){return Err(error("local interactive console required").into());}
        foreground::check_product_store(&root).map_err(error)?;
        let _instance=Instance::lock_existing_offline(&root)?;
        foreground::check_product_store(&root).map_err(error)?;
        match op{
            Operation::Create(id)=>maintenance::create_private_profile(&root,id).map_err(error)?,
            Operation::FenceInit=>maintenance::provision_fixed_fence(&root).map_err(error)?,
            Operation::ResumeProvision=>maintenance::resume_provisioning(&root).map_err(error)?,
            _=>return Err(error("invalid maintenance").into()),
        }
        foreground::check_product_store(&root).map_err(error)?;
        return Ok(Some(0));
    }
    let code=match op{
        Operation::List=>{
            let (rows,fixed,_)=foreground::inventory(&root).map_err(error)?;
            println!("fixed_fence_ready={fixed}");
            for row in rows{println!("account={} paths_available={} authorization=unverified",row.account.account.as_str(),row.paths_available);}
            0
        }
        Operation::Preview{account,exe,workspace,mode}=>{
            if !local_console(){return Err(error("local interactive console required").into());}
            let catalog=LocalCatalog::inspect(&root,&exe).map_err(error)?;
            let review=catalog.preview_scoped(account,workspace.as_deref(),mode).map_err(error)?;
            println!("external_only=true executed=false authorization=unverified publisher_verified=true");
            println!("account={} executable_sha256={} review_token={}",review.account().account.as_str(),hex(review.executable_sha256()),review.token());
            println!("executable={:?} workspace={:?} cwd={:?} args={:?}",review.executable(),review.workspace(),review.working_directory(),review.args());
            0
        }
        Operation::Report{account,exit}=>{
            let mut raw=report_input()?;
            let result=foreground::auth_report(&root,account,&raw,exit);
            raw.fill(0);
            let report=result.map_err(error)?;
            print_report(report);0
        }
        Operation::Run{account,exe,workspace,mode,token,report_exit}=>{
            if !local_console(){return Err(error("local interactive console required").into());}
            foreground::check_product_store(&root).map_err(error)?;
            let _instance=Instance::lock_existing_offline(&root)?;
            foreground::check_product_store(&root).map_err(error)?;
            let catalog=LocalCatalog::inspect(&root,&exe).map_err(error)?;
            let review=catalog.preview_scoped(account,workspace.as_deref(),mode).map_err(error)?;
            if token!=review.token(){return Err(error("review changed; preview again").into());}
            if mode==Mode::AuthDiagnostic{
                let report=catalog.run_diagnostic(&review,&token).map_err(error)?;
                print_report(report);
                if report_exit{diagnostic_exit(report).ok_or_else(||error("invalid report projection"))?}else{0}
            }else{
                let exit=catalog.run(&review,&token).map_err(error)?;
                println!("foreground_completed=true fence_released=true authorization=unverified");
                if exit.success(){0}else{1}
            }
        }
        Operation::FenceReview=>{
            let review=windows::review_fixed_recovery(&root).map_err(error)?;
            println!("external_fence=true process_tree_release=unverified review_token={}",review.token);0
        }
        Operation::FenceRecover(token)=>{
            foreground::check_product_store(&root).map_err(error)?;
            let _instance=Instance::lock_existing_offline(&root)?;
            foreground::check_product_store(&root).map_err(error)?;
            foreground::recover_after_restart(&root,&token).map_err(error)?;
            println!("fixed_fence_recovered=true state=idle");0
        }
        _=>return Err(error("invalid operation").into()),
    };
    io::stdout().flush()?;
    Ok(Some(code))
}
fn print_report(report:status::Report){
    println!("login={:?} plan={:?} identity_present={} expiry_present={} authorization=unverified",
        report.login,report.plan,report.identity_present,report.expiry_present);
}
