//! Explicit Windows CAS backup laboratory entry points. No product DB,
//! IPC privileges, auto-start, network, automatic credential deletion or
//! fallback credential store. Synchronous OS and file work runs on one
//! dedicated blocking worker with its own single-thread async runtime.
use ai_model_store::{Error,Result,shared::{SharedCas,BackupManager,BackupJournal,BackupSchedule,BackupDue,
    BackupKey,BackupKeyBroker,BackupKeyPurpose,BackupPolicySettings,ManagedBackupMode,ManagedBackupPolicy,BackupFailure}};
use std::{ffi::OsString,path::PathBuf,sync::{Arc,atomic::{AtomicBool,Ordering}},time::{Duration,SystemTime,UNIX_EPOCH}};
use zeroize::Zeroizing;
use super::stop_signals::StopSignals;

const SERVICE:&str="RustAI.CAS.Backup.Lab.v1";
const HELP:&str="Windows CAS backup laboratory (disposable/private CAS only):
  ai-daemon lab-cas-key-create --confirm
  ai-daemon lab-cas-backup-configure <cas> <manager> <journal> <parent> <scratch> <expected-policy-sha|new> <key-id> <on|off> <minute-utc> <max-bytes> <margin-bytes> --confirm-scratch
  ai-daemon lab-cas-backup-status <cas> <manager> <journal> <parent> <scratch>
  ai-daemon lab-cas-backup-step <cas> <manager> <journal> <parent> <scratch> <full|base-run-id> --confirm
  ai-daemon lab-cas-backup-recover <cas> <manager> <journal> <parent> <scratch> --confirm
  ai-daemon lab-cas-backup-fail <cas> <manager> <journal> <parent> <scratch> <expected-run-id> --confirm
  ai-daemon lab-serve-cas-backups <cas> <manager> <journal> <parent> <scratch> --confirm
  All roots must already exist, be distinct and have operator-verified private ACLs.
  Foreground service uses full backups only, stops on any error or unresolved claim.
  Keys are stored in the current Windows user's credential manager. No export or delete.
";
const POLL:Duration=Duration::from_secs(30);
fn invalid()->Error{Error::State}
fn now()->Result<u64>{
    let d=SystemTime::now().duration_since(UNIX_EPOCH).map_err(|_|Error::Stale)?;
    u64::try_from(d.as_millis()).map_err(|_|Error::Limit)
}
fn ascii_id(id:&str)->Result<()>{
    if id.len()!=64||!id.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b)){return Err(Error::InvalidId);}Ok(())
}
fn entry(id:&str)->Result<keyring::Entry>{
    ascii_id(id)?;
    // Compile only with windows-native; no mock/default cross-platform path.
    keyring::Entry::new(SERVICE,id).map_err(|_|Error::State)
}
struct WindowsBroker;
impl BackupKeyBroker for WindowsBroker{
    fn load(&mut self,id:&str,_purpose:BackupKeyPurpose)->Result<BackupKey>{
        let raw=Zeroizing::new(entry(id)?.get_secret().map_err(|e|match e{
            keyring::Error::NoEntry=>Error::Missing,_=>Error::State,
        })?);
        if raw.len()!=32{return Err(Error::Integrity);}
        let mut bytes=Zeroizing::new([0_u8;32]);bytes.copy_from_slice(&raw);
        BackupKey::from_key_material(id,bytes)
    }
}
/// Fresh random ID and material. Never replace a chosen ID, never display
/// material, never delete an existing entry. Random ID collision is rejected.
/// Credential manager does not offer a portable compare-and-insert; a
/// noncooperating same-user writer remains outside the laboratory threat model.
fn create_key()->Result<String>{
    use std::fmt::Write as _;
    let mut random=[0_u8;32];getrandom::fill(&mut random).map_err(|_|Error::State)?;
    let mut id=String::with_capacity(64);
    for b in random{write!(&mut id,"{b:02x}").map_err(|_|Error::State)?;}
    let e=entry(&id)?;
    match e.get_secret(){
        Err(keyring::Error::NoEntry)=>{},
        Ok(v)=>{let _discard=Zeroizing::new(v);return Err(Error::Exists);},
        Err(_)=>return Err(Error::State),
    }
    let mut raw=Zeroizing::new([0_u8;32]);getrandom::fill(&mut *raw).map_err(|_|Error::State)?;
    if raw.iter().all(|v|*v==0){return Err(Error::State);}
    e.set_secret(&raw[..]).map_err(|_|Error::State)?;
    let check=Zeroizing::new(e.get_secret().map_err(|_|Error::State)?);
    if check.as_slice()!=&raw[..]{return Err(Error::Integrity);}
    Ok(id)
}
#[derive(Clone)]
struct Roots{cas:PathBuf,manager:PathBuf,journal:PathBuf,parent:PathBuf,scratch:PathBuf}
impl Roots{
    fn parse(a:&[OsString])->Result<Self>{
        if a.len()<5{return Err(invalid());}
        Ok(Self{cas:PathBuf::from(&a[0]),manager:PathBuf::from(&a[1]),journal:PathBuf::from(&a[2]),
            parent:PathBuf::from(&a[3]),scratch:PathBuf::from(&a[4])})
    }
    async fn open(&self)->Result<(SharedCas,BackupManager,BackupJournal)>{
        // Validate existing roots before lock creation; library APIs further
        // reject links, overlap and invalid CAS layout. No ACL attestation.
        let mut dirs=Vec::new();
        for p in [&self.cas,&self.manager,&self.journal,&self.parent,&self.scratch]{
            let m=std::fs::symlink_metadata(p)?;
            use std::os::windows::fs::MetadataExt;
            if !m.is_dir()||m.file_type().is_symlink()||m.file_attributes()&0x400!=0{return Err(Error::UnsafePath);}
            dirs.push(p.canonicalize()?);
        }
        for (i,p) in dirs.iter().enumerate(){for q in &dirs[i+1..]{
            if p.starts_with(q)||q.starts_with(p){return Err(Error::UnsafePath);}
        }}
        let cas=SharedCas::open(&self.cas).await?;
        let manager=BackupManager::open(&self.manager)?;
        let journal=BackupJournal::open(&self.journal)?;
        Ok((cas,manager,journal))
    }
}
fn str_arg(a:&OsString)->Result<&str>{a.to_str().ok_or(Error::InvalidId)}
fn num<T:std::str::FromStr>(a:&OsString)->Result<T>{str_arg(a)?.parse().map_err(|_|Error::Limit)}
fn mode(a:&OsString)->Result<ManagedBackupMode>{
    let s=str_arg(a)?;
    if s=="full"{Ok(ManagedBackupMode::Full)}else{ascii_id(s)?;Ok(ManagedBackupMode::Differential{base_run_id:s.into()})}
}
enum Command{
    Configure{expected:String,settings:BackupPolicySettings},Status,Step(ManagedBackupMode),Recover,Fail(String),Serve,
}
fn parse(cmd:&str,args:&[OsString])->Result<(Roots,Command)>{
    let roots=Roots::parse(args)?;let tail=&args[5..];
    let command=match (cmd,tail){
        ("lab-cas-backup-configure",[expected,key,state,minute,max,margin,confirm]) if confirm=="--confirm-scratch"=>{
            let expected=str_arg(expected)?.to_owned();if expected!="new"{ascii_id(&expected)?;}
            let key=str_arg(key)?.to_owned();ascii_id(&key)?;
            let enabled=match str_arg(state)?{"on"=>true,"off"=>false,_=>return Err(invalid())};
            Command::Configure{expected,settings:BackupPolicySettings{schedule:BackupSchedule{enabled,minute_utc:num(minute)?},
                active_key_id:key,max_plaintext_bytes:num(max)?,free_margin_bytes:num(margin)?,plaintext_scratch_authorized:true}}
        },
        ("lab-cas-backup-status",[])=>Command::Status,
        ("lab-cas-backup-step",[m,c]) if c=="--confirm"=>Command::Step(mode(m)?),
        ("lab-cas-backup-recover",[c]) if c=="--confirm"=>Command::Recover,
        ("lab-cas-backup-fail",[id,c]) if c=="--confirm"=>{let id=str_arg(id)?;ascii_id(id)?;Command::Fail(id.into())},
        ("lab-serve-cas-backups",[c]) if c=="--confirm"=>Command::Serve,
        _=>return Err(invalid()),
    };
    Ok((roots,command))
}
fn require_policy(manager:&BackupManager)->Result<ManagedBackupPolicy>{manager.policy()?.ok_or(Error::Missing)}
fn check_stop(stop:&AtomicBool)->Result<()>{
    if stop.load(Ordering::Acquire){Err(Error::Cancelled)}else{Ok(())}
}
async fn step(roots:&Roots,mode:ManagedBackupMode,stop:&AtomicBool)->Result<bool>{
    check_stop(stop)?;
    let (mut cas,manager,journal)=roots.open().await?;
    let p=require_policy(&manager)?;let at=now()?;
    match manager.due(&cas,&journal,&roots.parent,&roots.scratch,&p,at)?{
        BackupDue::Due{..}=>{},
        _=>return Ok(false),
    }
    check_stop(stop)?;
    let mut broker=WindowsBroker;
    let r=manager.dispatch(&mut cas,&journal,&roots.parent,&roots.scratch,&p,&journal.view()?,mode,&mut broker,at,
        ||now().map_or(0,|t|t),true,|_,_|!stop.load(Ordering::Acquire)).await?;
    // Receipt is durable; print only opaque identifier, no key material or paths.
    println!("cas_backup=verified run={}",r.run_id);
    cas.close().await?;Ok(true)
}
async fn action(roots:Roots,cmd:Command,stop:Arc<AtomicBool>)->Result<()>{
    match cmd{
        Command::Serve=>{
            // Dedicated foreground service. Reopen roots per step; never hold
            // CAS lock while idle. No catch-up, no automatic retry on errors.
            while !stop.load(Ordering::Acquire){
                step(&roots,ManagedBackupMode::Full,&stop).await?;
                for _ in 0..POLL.as_secs(){
                    if stop.load(Ordering::Acquire){break;}
                    tokio::time::sleep(Duration::from_secs(1)).await;
                }
            }
        },
        Command::Step(m)=>{if !step(&roots,m,&stop).await?{println!("cas_backup=not_due");}},
        cmd=>{
            check_stop(&stop)?;
            let (mut cas,manager,journal)=roots.open().await?;
            match cmd{
                Command::Configure{expected,settings}=>{
                    let old=manager.policy()?;
                    if old.as_ref().map(|p|p.policy_sha256.as_str()).unwrap_or("new")!=expected{return Err(Error::Stale);}
                    // Verify availability without printing or persisting secret.
                    let _key=WindowsBroker.load(&settings.active_key_id,BackupKeyPurpose::Encrypt)?;
                    let p=manager.configure(&cas,&journal,&roots.parent,&roots.scratch,old.as_ref(),settings,now()?,true)?;
                    println!("cas_backup_policy={} revision={}",p.policy_sha256,p.revision);
                },
                Command::Status=>{
                    let p=require_policy(&manager)?;let v=journal.view()?;
                    let due=manager.due(&cas,&journal,&roots.parent,&roots.scratch,&p,now()?);
                    match due{
                        Ok(d)=>println!("cas_backup_policy={} revision={} due={d:?} runs={}",p.policy_sha256,p.revision,v.runs.len()),
                        Err(Error::Busy) if v.active.is_some()=>println!("cas_backup_policy={} pending_reconciliation=true",p.policy_sha256),
                        Err(e)=>return Err(e),
                    }
                },
                Command::Recover=>{
                    let p=require_policy(&manager)?;let mut broker=WindowsBroker;
                    let r=manager.recover_completed(&mut cas,&journal,&roots.parent,&roots.scratch,&p,&journal.view()?,
                        &mut broker,now()?,true,|_,_|!stop.load(Ordering::Acquire)).await?;
                    println!("cas_backup=recovered run={}",r.run_id);
                },
                Command::Fail(id)=>{
                    let p=require_policy(&manager)?;let v=journal.view()?;
                    // due validates configured roots before reporting Busy.
                    if !matches!(manager.due(&cas,&journal,&roots.parent,&roots.scratch,&p,now()?),Err(Error::Busy)){return Err(Error::Stale);}
                    if v.active.as_ref().map(|r|r.run_id.as_str())!=Some(id.as_str()){return Err(Error::Stale);}
                    journal.fail(&v,now()?,BackupFailure::Interrupted,true)?;
                    println!("cas_backup=failed partial_retained=true");
                },
                _=>return Err(Error::State),
            }
            cas.close().await?;
        }
    }
    Ok(())
}
pub(crate) async fn run(args:&[OsString])->std::result::Result<bool,Box<dyn std::error::Error>>{
    let Some(cmd)=args.first().and_then(|a|a.to_str()) else{return Ok(false);};
    if cmd=="lab-cas-backup-help"&&args.len()==1{print!("{HELP}");return Ok(true);}
    if cmd=="lab-cas-key-create"{
        if args.len()!=2||args[1]!="--confirm"{return Err(invalid().into());}
        let id=tokio::task::spawn_blocking(create_key).await??;
        println!("cas_backup_key_id={id}");return Ok(true);
    }
    if !matches!(cmd,"lab-cas-backup-configure"|"lab-cas-backup-status"|"lab-cas-backup-step"|"lab-cas-backup-recover"|"lab-cas-backup-fail"|"lab-serve-cas-backups"){return Ok(false);}
    let (roots,command)=parse(cmd,&args[1..])?;
    let mut signals=StopSignals::register()?;
    let stop=Arc::new(AtomicBool::new(false));let worker_stop=Arc::clone(&stop);
    let mut worker=tokio::task::spawn_blocking(move||{
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build()?;
        rt.block_on(action(roots,command,worker_stop))
    });
    let outcome=tokio::select!{
        result=&mut worker=>result,
        _=signals.wait()=>{
            stop.store(true,Ordering::Release);
            // Do not abort synchronous file/key operations. Cooperative
            // cancellation leaves durable claim; no false success on stop.
            worker.await
        },
    };
    outcome??;Ok(true)
}
#[cfg(test)]
mod tests{
    use super::*;
    fn dirs()->Vec<OsString>{["cas","manager","journal","parent","scratch"].into_iter().map(OsString::from).collect()}
    #[test]
    fn backup_commands_require_explicit_confirmation_and_exact_args()->Result<()>{
        let mut a=dirs();a.push("full".into());
        assert!(parse("lab-cas-backup-step",&a).is_err());
        a.push("--confirm".into());assert!(matches!(parse("lab-cas-backup-step",&a)?.1,Command::Step(ManagedBackupMode::Full)));
        a.push("extra".into());assert!(parse("lab-cas-backup-step",&a).is_err());
        assert!(parse("lab-serve-cas-backups",&dirs()).is_err());
        Ok(())
    }
    #[test]
    fn backup_key_id_and_base_are_not_paths()->Result<()>{
        assert!(ascii_id("../secret").is_err());assert!(ascii_id(&"A".repeat(64)).is_err());
        let id="a".repeat(64);assert!(matches!(mode(&id.clone().into())?,ManagedBackupMode::Differential{base_run_id} if base_run_id==id));
        Ok(())
    }
}
