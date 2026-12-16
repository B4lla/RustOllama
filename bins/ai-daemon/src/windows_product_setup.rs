//! Explicit local setup of the existing F01/F18 Windows host. Never
//! invoked by catalogue reads or models. No new keyring or fake authority.
use ai_daemon::windows_product_credentials::WindowsProductCredentials;
use ai_provider_gateway::{AccountId,claude::manual::native::catalog::windows::{principal::Principal,canonical_product_store}};
use std::{ffi::OsString,io::{self,BufRead,IsTerminal,Read,Write},path::Path};
pub(super) const HELP:&str="\nWindows product credentials (existing private store, independent backup boundary):\n  lab-win-product-provision <dir> <installation-id> --confirm-independent-backup-boundary-v1\n  lab-win-product-bind-owner <dir> <installation-id> --confirm-independent-backup-boundary-v1\n  lab-win-product-create-profile <dir> <installation-id> <new-profile-id> --confirm-independent-backup-boundary-v1\n  lab-win-product-forget-profile <dir> <installation-id> <never-registered-profile-id> --confirm-independent-backup-boundary-v1\n";
fn denied()->io::Error{io::Error::other("Windows product maintenance refused")}
fn installation(s:&OsString)->io::Result<[u8;32]>{
    let s=s.to_str().filter(|s|s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||matches!(b,b'a'..=b'f'))).ok_or_else(denied)?;
    let mut out=[0;32];for(i,b)in out.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).map_err(|_|denied())?;}
    if out==[0;32]{return Err(denied());}Ok(out)
}
pub(super) async fn run(args:&[OsString])->io::Result<bool>{
    let Some(command)=args.first().and_then(|s|s.to_str())else{return Ok(false);};
    if !matches!(command,"lab-win-product-provision"|"lab-win-product-bind-owner"|"lab-win-product-create-profile"|"lab-win-product-forget-profile"){return Ok(false);}
    let [_,root,install,tail @ ..]=args else{return Err(denied());};
    let account=match(command,tail){
        ("lab-win-product-forget-profile"|"lab-win-product-create-profile",[id,flag]) if flag=="--confirm-independent-backup-boundary-v1"=>Some(AccountId::parse(id.to_str().ok_or_else(denied)?).map_err(|_|denied())?),
        ("lab-win-product-provision"|"lab-win-product-bind-owner",[flag]) if flag=="--confirm-independent-backup-boundary-v1"=>None,
        _=>return Err(denied()),
    };
    if !io::stdin().is_terminal()||!io::stdout().is_terminal()||!io::stderr().is_terminal(){return Err(denied());}
    let id=installation(install)?;
    let principal=Principal::current().map_err(|_|denied())?;
    let root=canonical_product_store(&principal,Path::new(root)).map_err(|_|denied())?;
    let confirmation=match command{
        "lab-win-product-provision"=>"PROVISION BROKER",
        "lab-win-product-bind-owner"=>"BIND OWNER",
        "lab-win-product-create-profile"=>"CREATE UNREGISTERED PROFILE",
        _=>"FORGET UNREGISTERED PROFILE",
    };
    println!("Owner: {}\nStore: {:?}\nInstallation: {}\nOperation: {}\nIndependent installation anchor must be outside application backups. No provider authorization.",
        principal.owner().as_str(),root,install.to_str().ok_or_else(denied)?,command);
    if let Some(account)=&account{println!("Profile: {}",account.as_str());}
    print!("Type {confirmation}: ");io::stdout().flush()?;
    let mut line=String::new();io::stdin().lock().take(128).read_line(&mut line)?;
    if !line.ends_with('\n')||line.trim_end_matches(['\r','\n'])!=confirmation{return Err(denied());}
    principal.recheck().map_err(|_|denied())?;
    if command=="lab-win-product-provision"{
        let host=WindowsProductCredentials::provision(&root,id,true,true).await.map_err(|_|denied())?;
        if host.recovery_required(){return Err(denied());}
        println!("credential_host_provisioned=true dispatch_enabled=false");
    }else{
        let mut host=WindowsProductCredentials::reopen(&root,id,true).await.map_err(|_|denied())?;
        if command=="lab-win-product-bind-owner"{
            host.bind_canonical_owner(true).await.map_err(|_|denied())?;
            println!("canonical_owner_bound=true dispatch_enabled=false");
        }else if command=="lab-win-product-create-profile"{
            host.create_unregistered_profile(account.ok_or_else(denied)?,true).await.map_err(|_|denied())?;
            println!("native_profile_created=true canonical_registration=false dispatch_enabled=false");
        }else{
            host.forget_unregistered_profile(account.ok_or_else(denied)?,true).await.map_err(|_|denied())?;
            println!("native_profile_forgotten=true files_retained=true provider_logout_unverified=true");
        }
    }
    Ok(true)
}
