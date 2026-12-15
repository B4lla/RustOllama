//! Explicit Linux desktop handoff to the existing native product CLI.
//! The terminal is external and human-owned. No PTY capture, injected input,
//! provider authentication, broker, automatic approval or shell command.
use crate::{Locale,catalog_capture::{self,Failure}};
use sha2::{Digest,Sha256};
use std::{ffi::{OsStr,OsString},fs::{self,File},io::{self,Read},
    os::unix::fs::MetadataExt,path::{Path,PathBuf},process::{Command,Stdio},
    sync::{atomic::AtomicBool,mpsc::{self,Receiver,TryRecvError}},time::{Duration,Instant}};

const REVIEW_TTL:Duration=Duration::from_secs(30);
const MAX_BINARY:u64=512*1024*1024;
#[derive(Clone,Debug,PartialEq,Eq)]
struct Pin{path:PathBuf,digest:String}
#[derive(Clone)]
pub(crate) struct Config{
    terminal:Pin,daemon:Pin,claude:Pin,workspace:Option<PathBuf>,
    installation:String,witness:String,vault:String,profile:String,
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Operation{Create,Login,Logout,Open,Resume,Diagnose,Forget,ReviewRelease,Inventory,RevokeLocal,ReconcileLocalRevoke,AuthStatus}
impl Operation{
    pub(crate) fn from_code(code:u8)->Option<Self>{
        Some(match code{1=>Self::Create,2=>Self::Login,3=>Self::Logout,4=>Self::Open,
            5=>Self::Resume,6=>Self::Diagnose,7=>Self::Forget,8=>Self::ReviewRelease,9=>Self::Inventory,10=>Self::RevokeLocal,11=>Self::ReconcileLocalRevoke,12=>Self::AuthStatus,_=>return None})
    }
    fn mode(self)->Option<&'static str>{
        match self{Self::Login=>Some("auth-login"),Self::Logout=>Some("auth-logout"),Self::AuthStatus=>Some("auth-status"),
            Self::Open=>Some("open"),Self::Resume=>Some("resume"),_=>None}
    }
    fn needs_claude(self)->bool{self.mode().is_some()||self==Self::Diagnose}
    fn needs_workspace(self)->bool{matches!(self,Self::Open|Self::Resume)}
    fn label(self,l:Locale)->&'static str{
        match self{
            Self::Create=>tr(l,"Create native profile","Crear perfil nativo"),
            Self::AuthStatus=>tr(l,"Official authentication status","Estado oficial de autenticación"),
            Self::Login=>tr(l,"Official login","Login oficial"),
            Self::Logout=>tr(l,"Official logout","Logout oficial"),
            Self::Open=>tr(l,"Open Claude Code","Abrir Claude Code"),
            Self::Resume=>tr(l,"Resume picker","Selector de reanudación"),
            Self::Diagnose=>tr(l,"Publish native diagnostic","Publicar diagnóstico nativo"),
            Self::Forget=>tr(l,"Forget never-registered profile (keep files)","Olvidar perfil nunca registrado (conservar archivos)"),
            Self::ReviewRelease=>tr(l,"Review external fence; explicit release","Revisar bloqueo externo; liberación explícita"),
            Self::Inventory=>tr(l,"Open existing suspended inventory","Abrir inventario suspendido existente"),
            Self::RevokeLocal=>tr(l,"Revoke local authorization (not logout)","Revocar autorización local (no logout)"),
            Self::ReconcileLocalRevoke=>tr(l,"Reconcile existing local revocation","Reconciliar revocación local existente"),
        }
    }
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn digest(s:&str)->bool{s.len()==64&&s.bytes().all(|b|b.is_ascii_digit()||(b'a'..=b'f').contains(&b))}
fn profile_id(s:&str)->bool{
    ai_domain::JobId::parse(s).is_ok()&&{
        let mut parts=Path::new(s).components();
        matches!(parts.next(),Some(std::path::Component::Normal(_)))&&parts.next().is_none()
    }
}
fn collection(s:&str)->bool{
    s.strip_prefix("/org/freedesktop/secrets/collection/").is_some_and(|id|
        !id.is_empty()&&id.len()<=160&&id!="session"&&id.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'))
}
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--claude-native-terminal").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,
        "--claude-native-terminal requires final XTERM XTERM_SHA DAEMON DAEMON_SHA CLAUDE CLAUDE_SHA WORKSPACE_OR_DASH INSTALLATION WITNESS VAULT PROFILE");
    let i=positions[0];
    if positions.len()!=1||i==0||i.checked_add(12)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let [_,terminal,terminal_sha,daemon,daemon_sha,claude,claude_sha,workspace,installation,witness,vault,profile]=tail.as_slice()
        else{return Err(invalid());};
    let path=|raw:&OsStr|->io::Result<PathBuf>{
        let s=raw.to_str().filter(|s|!s.is_empty()&&s.len()<=1024&&!s.chars().any(char::is_control)).ok_or_else(invalid)?;
        let p=PathBuf::from(s);if !p.is_absolute(){return Err(invalid());}Ok(p)
    };
    let pin=|p:&OsStr,h:&OsStr|->io::Result<Pin>{
        Ok(Pin{path:path(p)?,digest:h.to_str().filter(|s|digest(s)).ok_or_else(invalid)?.into()})
    };
    let terminal=pin(terminal,terminal_sha)?;
    // Fixed xterm -e argv contract, not an arbitrary terminal/shell adapter.
    if terminal.path.file_name()!=Some(OsStr::new("xterm")){return Err(invalid());}
    let installation=installation.to_str().filter(|s|digest(s)&&s.bytes().any(|b|b!=b'0')).ok_or_else(invalid)?;
    let witness=witness.to_str().filter(|s|collection(s)).ok_or_else(invalid)?;
    let vault=vault.to_str().filter(|s|collection(s)&&*s!=witness).ok_or_else(invalid)?;
    let profile=profile.to_str().filter(|s|profile_id(s)).ok_or_else(invalid)?;
    Ok((args,Some(Config{terminal,daemon:pin(daemon,daemon_sha)?,claude:pin(claude,claude_sha)?,
        workspace:if workspace==OsStr::new("-"){None}else{Some(path(workspace)?)},installation:installation.into(),witness:witness.into(),vault:vault.into(),profile:profile.into()})))
}
fn same_file(a:&fs::Metadata,b:&fs::Metadata)->bool{
    a.dev()==b.dev()&&a.ino()==b.ino()&&a.len()==b.len()&&a.mode()==b.mode()&&a.uid()==b.uid()
        &&a.mtime()==b.mtime()&&a.mtime_nsec()==b.mtime_nsec()&&a.ctime()==b.ctime()&&a.ctime_nsec()==b.ctime_nsec()
}
fn verify(pin:&Pin,cancel:&AtomicBool)->Result<(),Failure>{
    catalog_capture::check(cancel)?;
    let uid=ai_ipc::linux::local_uid().map_err(|_|Failure::Io)?;
    let named=fs::symlink_metadata(&pin.path).map_err(|_|Failure::Io)?;
    if !named.is_file()||named.file_type().is_symlink()||named.len()==0||named.len()>MAX_BINARY
        ||named.mode()&0o111==0||named.mode()&0o6022!=0||(named.uid()!=0&&named.uid()!=uid)
        ||pin.path.canonicalize().map_err(|_|Failure::Io)?!=pin.path{return Err(Failure::UnsafeFile);}
    let mut f=File::open(&pin.path).map_err(|_|Failure::Io)?;
    let opened=f.metadata().map_err(|_|Failure::Io)?;
    if !same_file(&named,&opened){return Err(Failure::Changed);}
    let mut hasher=Sha256::new();let mut buf=[0u8;64*1024];let mut total=0u64;
    loop{
        catalog_capture::check(cancel)?;
        let n=f.read(&mut buf).map_err(|_|Failure::Io)?;
        if n==0{break;}
        total=total.checked_add(n as u64).ok_or(Failure::Limit)?;
        if total>MAX_BINARY{return Err(Failure::Limit);}
        hasher.update(&buf[..n]);
    }
    let current=fs::symlink_metadata(&pin.path).map_err(|_|Failure::Io)?;
    if total!=opened.len()||!same_file(&opened,&f.metadata().map_err(|_|Failure::Io)?)
        ||!same_file(&opened,&current)||format!("{:x}",hasher.finalize())!=pin.digest{
        return Err(Failure::Changed);
    }
    catalog_capture::check(cancel)
}
pub(crate) struct Prepared{
    config:Config,dir:PathBuf,operation:Operation,profile:String,reviewed:Instant,
}
impl Prepared{
    pub(crate) fn operation(&self)->Operation{self.operation}
    pub(crate) fn profile(&self)->&str{&self.profile}
    fn fresh(&self)->bool{self.reviewed.elapsed()<REVIEW_TTL}
    fn verify(&self,cancel:&AtomicBool)->Result<(),Failure>{
        verify(&self.config.terminal,cancel)?;verify(&self.config.daemon,cancel)?;
        if self.operation.needs_claude(){verify(&self.config.claude,cancel)?;}
        if ai_ipc::linux::checked_directory(&self.dir).map_err(|_|Failure::UnsafeFile)?!=self.dir{
            return Err(Failure::UnsafeFile);
        }
        if self.operation.needs_workspace(){
            let workspace=self.config.workspace.as_ref().ok_or(Failure::Invalid)?;
            if ai_ipc::linux::checked_directory(workspace).map_err(|_|Failure::UnsafeFile)?!=*workspace{
                return Err(Failure::UnsafeFile);
            }
        }
        catalog_capture::check(cancel)
    }
    fn workspace_arg(&self)->&OsStr{
        if self.operation.needs_workspace(){
            // prepare and pre-spawn verify reject the missing workspace.
            self.config.workspace.as_ref().map(|p|p.as_os_str()).unwrap_or(OsStr::new("-"))
        }else{OsStr::new("-")}
    }
    fn command(&self)->Command{
        let c=&self.config;
        let mut command=Command::new(&c.terminal.path);
        command.args(["-hold","-e"]).arg(&c.daemon.path).arg("product-credentials")
            .arg(if self.operation==Operation::Inventory{"serve"}else{"claude-native"})
            .arg(&self.dir).arg(&c.installation).arg(&c.witness).arg(&c.vault).arg("--reviewed-boundary");
        match self.operation{
            Operation::Create=>{command.arg("create").arg(&self.profile);}
            Operation::Forget=>{command.arg("forget-unregistered").arg(&self.profile);}
            Operation::ReviewRelease=>{command.arg("review-release");}
            Operation::Inventory=>{},
            Operation::RevokeLocal=>{command.arg("revoke-local").arg(&self.profile).arg("1");}
            Operation::ReconcileLocalRevoke=>{command.arg("reconcile-local-revoke").arg(&self.profile).arg("1");}
            Operation::Diagnose=>{command.arg("diagnose-serve").arg(&self.profile).arg(&c.claude.path)
                .arg(self.workspace_arg()).arg(&c.claude.digest);}
            mode=>{if let Some(mode)=mode.mode(){command.arg("run-serve").arg(&self.profile)
                .arg(&c.claude.path).arg(self.workspace_arg()).arg(mode).arg(&c.claude.digest);}}
        }
        // Only local desktop/keyring session routing; no inherited API keys,
        // shell flags, arbitrary config or captured terminal I/O.
        command.env_clear().env("PATH","/usr/local/bin:/usr/bin:/bin").current_dir("/")
            .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        for key in ["DISPLAY","XAUTHORITY","HOME","USER","LOGNAME","LANG","LC_ALL","LC_CTYPE",
            "XDG_RUNTIME_DIR","DBUS_SESSION_BUS_ADDRESS","XDG_CONFIG_HOME","XDG_DATA_HOME","XDG_CACHE_HOME"]{
            if let Some(value)=std::env::var_os(key){command.env(key,value);}
        }
        command
    }
}
pub(crate) fn prepare(config:Config,dir:PathBuf,operation:Operation,profile:String,cancel:&AtomicBool)
    ->Result<Prepared,Failure>{
    if !profile_id(&profile)||(operation.needs_workspace()&&config.workspace.is_none()){return Err(Failure::Invalid);}
    let mut prepared=Prepared{config,dir,operation,profile,reviewed:Instant::now()};
    prepared.verify(cancel)?;
    prepared.reviewed=Instant::now();
    Ok(prepared)
}
#[derive(Clone,Copy)]
enum Outcome{NotStarted,TerminalExited(Option<i32>),Uncertain}
#[derive(Default)]
pub(crate) struct View{
    config:Option<Config>,review:Option<Prepared>,active:Option<Receiver<Outcome>>,last:Option<Outcome>,
}
impl View{
    pub(crate) fn configure(&mut self,c:Config){self.config=Some(c);self.review=None;}
    pub(crate) fn configured(&self)->bool{self.config.is_some()}
    pub(crate) fn config(&self)->Option<Config>{self.config.clone()}
    pub(crate) fn fallback_profile(&self)->Option<&str>{Some(self.config.as_ref()?.profile.as_str())}
    pub(crate) fn can_prepare(&self)->bool{
        self.configured()&&self.active.is_none()&&!matches!(self.last,Some(Outcome::Uncertain))
    }
    pub(crate) fn can_prepare_operation(&self,op:Operation)->bool{
        self.can_prepare()&&self.config.as_ref().is_some_and(|c|!op.needs_workspace()||c.workspace.is_some())
    }
    pub(crate) fn clear_review(&mut self){self.review=None;}
    pub(crate) fn has_review(&self)->bool{self.review.is_some()}
    pub(crate) fn receive(&mut self,review:Prepared){self.review=Some(review);}
    pub(crate) fn ready(&self)->Option<&Prepared>{
        self.review.as_ref().filter(|r|self.can_prepare()&&r.fresh())
    }
    pub(crate) fn launch(&mut self)->bool{
        if self.ready().is_none(){return false;}
        let Some(review)=self.review.take()else{return false;};
        let(tx,rx)=mpsc::sync_channel(1);
        let worker=std::thread::Builder::new().name("rust-ai-claude-native-terminal".into()).spawn(move||{
            // The one-use GUI review must still match the pinned binaries.
            // A real controlling-terminal nonce is required by ai-daemon.
            let result=if !review.fresh()||review.verify(&AtomicBool::new(false)).is_err()||!review.fresh(){
                Outcome::NotStarted
            }else{
                match review.command().spawn(){
                    Ok(mut child)=>match child.wait(){Ok(status)=>Outcome::TerminalExited(status.code()),Err(_)=>Outcome::Uncertain},
                    Err(_)=>Outcome::NotStarted,
                }
            };
            let _=tx.send(result);
        });
        if worker.is_err(){self.last=Some(Outcome::NotStarted);return false;}
        self.last=None;self.active=Some(rx);true
    }
    pub(crate) fn pending(&self)->bool{self.active.is_some()}
    pub(crate) fn close_state(&self)->Option<(u8,bool)>{
        if self.pending(){Some((2,true))}
        else if matches!(self.last,Some(Outcome::Uncertain)){Some((3,false))}
        else if self.has_review(){Some((1,false))}
        else{None}
    }
    pub(crate) fn review_remaining(&self)->Option<Duration>{
        self.review.as_ref().map(|r|REVIEW_TTL.saturating_sub(r.reviewed.elapsed()))
    }
    pub(crate) fn expire_review(&mut self)->bool{
        if self.review_remaining().is_some_and(|d|d.is_zero()){self.review=None;true}else{false}
    }
    pub(crate) fn poll(&mut self)->bool{
        let Some(rx)=&self.active else{return false;};
        self.last=match rx.try_recv(){
            Err(TryRecvError::Empty)=>return false,
            Ok(status)=>Some(status),Err(TryRecvError::Disconnected)=>Some(Outcome::Uncertain),
        };
        self.active=None;true
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let Some(c)=&self.config else{return Vec::new();};
        let mut rows=vec![tr(l,"External native terminal · local confirmation required",
            "Terminal nativa externa · confirmación local obligatoria").into(),
            format!("{}: {}",tr(l,"Explicit fallback/new profile","Perfil explícito alternativo/nuevo"),c.profile),
            tr(l,"Stop any exclusive product owner before opening. The terminal must perform its own reviews; no captured output.",
                "Detén el propietario exclusivo antes de abrir. La terminal debe efectuar sus propias revisiones; sin captura de salida.").into()];
        if let Some(review)=&self.review{
            let target=if matches!(review.operation,Operation::Inventory|Operation::ReviewRelease){
                tr(l,"instance only","solo instancia")
            }else{review.profile.as_str()};
            rows.push(format!("{}: {} · {}",tr(l,"Reviewed operation","Operación revisada"),review.operation.label(l),target));
            rows.push(format!("{}: {:?}",tr(l,"Instance","Instancia"),review.dir));
            if review.operation.needs_claude(){
                rows.push(format!("Claude: {:?} · SHA256 {}",c.claude.path,c.claude.digest));
                if review.operation.needs_workspace(){
                    rows.push(format!("{}: {:?}",tr(l,"Workspace","Proyecto"),c.workspace));
                }else{
                    rows.push(tr(l,"Account-only operation · private profile home · no workspace",
                        "Operación de cuenta · home privado del perfil · sin proyecto").into());
                }
            }
            rows.push(if review.fresh(){tr(l,"Open reviewed terminal to continue; expires after 30 seconds.",
                "Abre la terminal revisada para continuar; caduca a los 30 segundos.")}
                else{tr(l,"Review expired; prepare again.","Revisión caducada; prepara de nuevo.")}.into());
        }
        if self.active.is_some(){rows.push(tr(l,"Terminal handoff pending; status updates after closing the terminal. Stop an inventory service with its own Ctrl+C first.",
            "Apertura de terminal pendiente; el estado se actualiza al cerrar la terminal. Detén antes el servicio de inventario con Ctrl+C en su terminal.").into());}
        match self.last{
            Some(Outcome::NotStarted)=>rows.push(tr(l,"Terminal not started; no operation result.","Terminal no iniciada; sin resultado de operación.").into()),
            Some(Outcome::TerminalExited(code))=>rows.push(format!("{}: {:?}. {}",tr(l,"Terminal exit code only","Solo código de salida de terminal"),code,
                tr(l,"Not proof of login, profile change, provider success or release. Read the native inventory or review the fence.",
                    "No prueba login, cambio de perfil, éxito del proveedor ni liberación. Consulta el inventario nativo o revisa el bloqueo."))),
            Some(Outcome::Uncertain)=>rows.push(tr(l,"Terminal result uncertain; further launches blocked. Independent local review required.",
                "Resultado de terminal incierto; nuevas aperturas bloqueadas. Se requiere revisión local independiente.").into()),
            None=>{},
        }
        rows
    }
}

#[cfg(test)]
mod tests{
    use super::*;
    fn config()->Config{
        let pin=|path:&str|Pin{path:path.into(),digest:"a".repeat(64)};
        Config{terminal:pin("/usr/bin/xterm"),daemon:pin("/opt/ai-daemon"),claude:pin("/opt/claude"),
            workspace:Some("/workspace".into()),installation:"b".repeat(64),
            witness:"/org/freedesktop/secrets/collection/witness".into(),
            vault:"/org/freedesktop/secrets/collection/vault".into(),profile:"new-profile".into()}
    }
    #[test]
    fn exact_arguments_are_native_product_commands_without_shell(){
        for operation in [Operation::Create,Operation::Login,Operation::Logout,Operation::Open,
            Operation::Resume,Operation::Diagnose,Operation::Forget,Operation::ReviewRelease,Operation::Inventory,Operation::RevokeLocal,Operation::ReconcileLocalRevoke,Operation::AuthStatus]{
            let review=Prepared{config:config(),dir:"/instance".into(),operation,
                profile:"profile-one".into(),reviewed:Instant::now()};
            let command=review.command();
            assert_eq!(command.get_program(),OsStr::new("/usr/bin/xterm"));
            let args=command.get_args().map(|x|x.to_string_lossy().into_owned()).collect::<Vec<_>>();
            assert_eq!(&args[..4],["-hold","-e","/opt/ai-daemon","product-credentials"]);
            assert_eq!(args[4],if operation==Operation::Inventory{"serve"}else{"claude-native"});
            assert_eq!(args[9],"--reviewed-boundary");
            match operation{
                Operation::ReviewRelease=>assert_eq!(&args[10..],["review-release"]),
                Operation::Inventory=>assert!(args[10..].is_empty()),
                Operation::RevokeLocal=>assert_eq!(&args[10..],["revoke-local","profile-one","1"]),
                Operation::ReconcileLocalRevoke=>assert_eq!(&args[10..],["reconcile-local-revoke","profile-one","1"]),
                Operation::Create=>assert_eq!(&args[10..],["create","profile-one"]),
                Operation::Forget=>assert_eq!(&args[10..],["forget-unregistered","profile-one"]),
                Operation::Diagnose=>{assert_eq!(args[10],"diagnose-serve");assert_eq!(args[13],"-");}
                _=>{assert_eq!(args[10],"run-serve");assert_eq!(args[14],operation.mode().unwrap());
                    assert_eq!(args[13],if operation.needs_workspace(){"/workspace"}else{"-"});}

            }
        }
        assert!(!profile_id("../other"));
        assert!(!collection("/org/freedesktop/secrets/collection/session"));
    }
    #[test]
    fn configuration_is_explicit_and_never_implicitly_opens_terminal(){
        let c=config();
        let args:Vec<OsString>=vec!["fixtures".into(),"--claude-native-terminal".into(),
            c.terminal.path.into_os_string(),c.terminal.digest.into(),c.daemon.path.into_os_string(),
            c.daemon.digest.into(),c.claude.path.into_os_string(),c.claude.digest.into(),
            c.workspace.unwrap().into_os_string(),c.installation.into(),c.witness.into(),c.vault.into(),c.profile.into()];
        let (remaining,configuration)=split_args(args.clone()).expect("valid configuration");
        assert_eq!(remaining,vec![OsString::from("fixtures")]);
        let mut view=View::default();view.configure(configuration.expect("explicit configuration"));
        assert!(view.can_prepare());assert!(!view.pending());assert!(view.ready().is_none());
        assert!(!view.launch());
        let mut account_only=args.clone();account_only[8]="-".into();
        let(_,config)=split_args(account_only).expect("account-only config");
        let mut view=View::default();view.configure(config.unwrap());
        for operation in [Operation::AuthStatus,Operation::Login,Operation::Logout,Operation::Diagnose]{
            assert!(view.can_prepare_operation(operation));
        }
        assert!(!view.can_prepare_operation(Operation::Open));assert!(!view.can_prepare_operation(Operation::Resume));
        let config=view.config().unwrap();
        assert!(matches!(prepare(config,"/instance".into(),Operation::Open,"profile-one".into(),&AtomicBool::new(false)),Err(Failure::Invalid)));
        let mut invalid=args;invalid[2]="/bin/sh".into();
        assert!(split_args(invalid).is_err());
        assert!(Operation::from_code(0).is_none());
        assert!(Operation::from_code(255).is_none());
    }
}
