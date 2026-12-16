//! Native profile controls over the single shared F14 controller. The
//! worker owns every review and console handle; the UI receives metadata.
use crate::{Locale,Text,catalog_capture::Failure,windows_provider_catalogue::Config};
use ai_provider_gateway::{AccountId,claude::manual::native::catalog::windows::controller::{
    Activity,Completion,Controller,Mode,Panel,ReviewView,Selection,UiSnapshot,ProfileMaintenance,
}};
use std::{ffi::OsString,io,path::PathBuf,sync::mpsc::{self,SyncSender,Receiver,TryRecvError},time::{Instant,Duration}};

pub(crate) const CONTROLS:[(&str,Text,u8);12]=[
    ("win-auth-refresh",Text::NativeAuthRefresh,0),
    ("win-auth-prev",Text::Previous,1),("win-auth-next",Text::Next,2),
    ("win-auth-login",Text::NativeAuthLogin,3),("win-auth-logout",Text::NativeAuthLogout,4),
    ("win-auth-diagnostic",Text::NativeAuthDiagnostic,5),("win-auth-launch",Text::NativeAuthLaunch,6),
    ("win-auth-discard",Text::NativeAuthDiscard,7),("win-auth-poll",Text::NativeAuthPoll,8),
    ("win-profile-create",Text::NativeProfileCreate,9),("win-profile-forget",Text::NativeProfileForget,10),
    ("win-profile-recovery",Text::NativeProfileRecovery,11),
];
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<PathBuf>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--windows-claude-auth").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--windows-claude-auth requires an absolute official Claude executable before the catalogue arguments");
    if positions.len()!=1||i==0||i.checked_add(2)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let path=PathBuf::from(&tail[1]);
    if !path.is_absolute(){return Err(invalid());}
    Ok((args,Some(path)))
}
enum Operation{Refresh,Select(String),Prepare(Mode),Maintenance(ProfileMaintenance,Option<String>),Recovery,Launch,Discard,Poll}
struct Work{generation:Option<u64>,op:Operation,reply:SyncSender<Outcome>}
struct Outcome{snapshot:Option<UiSnapshot>,completion:Option<Completion>,failed:bool}
fn run(config:Config,exe:PathBuf,rx:Receiver<Work>){
    let Ok(runtime)=tokio::runtime::Builder::new_current_thread().enable_all().build()else{return;};
    let Ok(panel)=Panel::new(&config.root)else{return;};
    let mut controller=Controller::new(panel);
    while let Ok(Work{generation,op,reply})=rx.recv(){
        let mut completion=None;
        let current=controller.ui_snapshot().generation;
        let mut failed=generation.is_some_and(|g|g!=current);
        if !failed{
            failed=runtime.block_on(async{
                use ai_provider_gateway::claude::manual::native::catalog::windows::controller::Error;
                match op{
                    Operation::Refresh=>controller.refresh(current).await,
                    Operation::Select(id)=>{
                        let id=AccountId::parse(&id).map_err(|_|Error::Selection)?;
                        let snapshot=controller.ui_snapshot();
                        if !snapshot.can_refresh()||!snapshot.inventory.as_ref().is_some_and(|i|i.profiles.iter().any(|r|r.account==id.as_str()&&r.paths_available)){return Err(Error::Selection);}
                        let selection=Selection::account_only(id,&exe)?;
                        controller.select(current,Some(selection))
                    }
                    Operation::Prepare(mode)=>controller.prepare(current,mode).await,
                    Operation::Recovery=>controller.prepare_recovery(current).await,
                    Operation::Maintenance(kind,id)=>{
                        let id=match(kind,id){
                            (ProfileMaintenance::Create,None)=>{
                                let mut nonce=[0u8;16];getrandom::fill(&mut nonce).map_err(|_|Error::Selection)?;
                                if nonce==[0;16]{return Err(Error::Selection);}
                                format!("claude-{}",nonce.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join(""))
                            }
                            (ProfileMaintenance::Forget,Some(id))=>id,
                            _=>return Err(Error::Selection),
                        };
                        controller.prepare_maintenance(current,AccountId::parse(&id).map_err(|_|Error::Selection)?,kind).await
                    },
                    Operation::Launch=>{
                        let daemon=config.installed_daemon().map_err(|_|Error::Path)?;
                        controller.launch_with_installation(current,&daemon,Some(config.installation()))
                    }
                    Operation::Discard=>controller.cancel_review(current),
                    Operation::Poll=>{completion=Some(controller.poll()?);Ok(())}
                }
            }).is_err();
        }
        let _=reply.send(Outcome{snapshot:Some(controller.ui_snapshot()),completion,failed});
    }
}
struct Pending{rx:Receiver<Outcome>,requested:Instant,prepared:bool,visible:bool}
pub(crate) struct View{
    config:Config,exe:PathBuf,worker:Option<SyncSender<Work>>,pending:Option<Pending>,
    snapshot:Option<UiSnapshot>,review_until:Option<Instant>,completion:Option<Completion>,failed:bool,lost:bool,
}
impl View{
    pub(crate) fn new(config:Config,exe:PathBuf)->Self{
        Self{config,exe,worker:None,pending:None,snapshot:None,review_until:None,completion:None,failed:false,lost:false}
    }
    fn active(&self)->bool{self.snapshot.as_ref().is_some_and(|s|matches!(s.activity,Activity::ConsoleOpen|Activity::ObservationUnavailable))}
    pub(crate) fn blocks_catalogue(&self)->bool{self.pending.is_some()||self.active()||self.lost}
    pub(crate) fn leave(&mut self){
        self.review_until=None;
        if let Some(p)=&mut self.pending{p.visible=false;}
    }
    fn candidate(&self,forward:bool)->Option<String>{
        let snapshot=self.snapshot.as_ref()?;
        let rows:Vec<_>=snapshot.inventory.as_ref()?.profiles.iter().filter(|r|r.paths_available).collect();
        let current=snapshot.selection.as_ref().and_then(|s|rows.iter().position(|r|r.account==s.account().as_str()));
        let index=if forward{match current{Some(i)=>i.checked_add(1)?,None=>0}}else{current?.checked_sub(1)?};
        rows.get(index).map(|r|r.account.clone())
    }
    pub(crate) fn enabled(&self,step:u8)->bool{
        if self.lost{return false;}
        if self.pending.is_some(){return step==8;}
        if self.active(){return step==8;}
        let s=self.snapshot.as_ref();
        match step{
            0=>true,1=>self.candidate(false).is_some(),2=>self.candidate(true).is_some(),
            3=>s.is_some_and(|s|s.can_prepare(Mode::AuthLogin)),
            4=>s.is_some_and(|s|s.can_prepare(Mode::AuthLogout)),
            5=>s.is_some_and(|s|s.can_prepare(Mode::AuthDiagnostic)),
            6=>self.review_until.is_some_and(|t|Instant::now()<t)&&s.is_some_and(|s|s.can_launch()),
            7=>s.is_some_and(|s|matches!(s.activity,Activity::ReviewReady|Activity::RecoveryReady)),
            9=>s.is_some_and(|s|s.can_refresh()&&s.inventory.as_ref().is_some_and(|i|i.fixed_fence_ready)),
            10=>s.is_some_and(|s|s.can_refresh()&&s.selection.is_some()&&s.inventory.as_ref().is_some_and(|i|i.fixed_fence_ready)),
            11=>s.is_some_and(|s|s.can_request_recovery()),
            _=>false,
        }
    }
    pub(crate) fn apply(&mut self,step:u8)->Result<(),Failure>{
        if !self.enabled(step){return Err(Failure::Invalid);}
        if self.pending.is_some(){
            let pending=self.pending.as_ref().ok_or(Failure::Invalid)?;
            let received=match pending.rx.try_recv(){
                Ok(outcome)=>outcome,Err(TryRecvError::Empty)=>return Ok(()),
                Err(TryRecvError::Disconnected)=>{
                    self.pending=None;self.lost=true;self.review_until=None;return Err(Failure::Io);
                }
            };
            let p=self.pending.take().ok_or(Failure::Invalid)?;
            self.review_until=if !received.failed&&p.prepared&&p.visible{
                p.requested.checked_add(Duration::from_secs(60))
            }else{None};
            self.snapshot=received.snapshot;self.completion=received.completion;
            self.failed=received.failed;
            return if self.failed{Err(Failure::Invalid)}else{Ok(())};
        }
        let op=match step{
            0=>Operation::Refresh,1=>Operation::Select(self.candidate(false).ok_or(Failure::Invalid)?),
            2=>Operation::Select(self.candidate(true).ok_or(Failure::Invalid)?),
            3=>Operation::Prepare(Mode::AuthLogin),4=>Operation::Prepare(Mode::AuthLogout),
            5=>Operation::Prepare(Mode::AuthDiagnostic),6=>Operation::Launch,7=>Operation::Discard,
            8=>Operation::Poll,9=>Operation::Maintenance(ProfileMaintenance::Create,None),
            10=>Operation::Maintenance(ProfileMaintenance::Forget,Some(self.selected_profile().ok_or(Failure::Invalid)?.to_owned())),
            11=>Operation::Recovery,_=>return Err(Failure::Invalid),
        };
        let prepared=matches!(&op,Operation::Prepare(_)|Operation::Maintenance(..)|Operation::Recovery);
        if self.worker.is_none(){
            let (tx,rx)=mpsc::sync_channel(1);
            let config=self.config.clone();let exe=self.exe.clone();
            std::thread::Builder::new().name("rust-ai-windows-native-auth".into()).spawn(move||run(config,exe,rx)).map_err(|_|Failure::Io)?;
            self.worker=Some(tx);
        }
        let (reply,rx)=mpsc::sync_channel(1);
        let generation=self.snapshot.as_ref().map(|s|s.generation);
        self.review_until=None;self.completion=None;self.failed=false;
        self.worker.as_ref().ok_or(Failure::Io)?.try_send(Work{generation,op,reply}).map_err(|_|{self.lost=true;Failure::Io})?;
        self.pending=Some(Pending{rx,requested:Instant::now(),prepared,visible:true});Ok(())
    }
    pub(crate) fn selected_profile(&self)->Option<&str>{self.snapshot.as_ref()?.selection.as_ref().map(|s|s.account().as_str())}
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let tr=|en:&str,es:&str|if l==Locale::En{en.to_owned()}else{es.to_owned()};
        let mut rows=vec![tr("Native Claude profiles · local console only","Perfiles nativos de Claude · solo consola local")];
        if self.lost{rows.push(tr("Worker unavailable; restart the UI after checking the native console.","Worker no disponible; reinicia la interfaz tras comprobar la consola nativa."));return rows;}
        if self.pending.is_some(){rows.push(tr("Operation pending; use Native poll.","Operación pendiente; usa Consultar consola."));return rows;}
        if let Some(s)=&self.snapshot{
            if let Some(i)=&s.inventory{
                for r in &i.profiles{
                    let selected=s.selection.as_ref().is_some_and(|s|s.account().as_str()==r.account);
                    rows.push(format!("{}{} · {}",if selected{"▸ "}else{""},r.account,if r.paths_available{tr("private paths available","rutas privadas disponibles")}else{tr("unavailable","no disponible")}));
                }
                if !i.fixed_fence_ready{rows.push(tr("Native fence not ready.","Barrera nativa no preparada."));}
            }
            if self.active(){rows.push(tr("Console retained; finish RUN/RELEASE locally, then poll. Do not start another console.","Consola retenida; completa RUN/RELEASE localmente y consulta. No abras otra consola."));}
            if self.enabled(6){
                if let Some(ReviewView::Provider{account,executable,working_directory,mode,args,executable_sha256,..})=&s.review{
                    rows.push(format!("{account} · {mode:?}"));
                    rows.push(format!("{:?} {:?}",executable,args));
                    rows.push(format!("cwd: {working_directory:?}"));
                    rows.push(format!("SHA-256: {}",executable_sha256.iter().map(|b|format!("{b:02x}")).collect::<Vec<_>>().join("")));
                    rows.push(tr("Review this exact operation, then open the console. Local confirmation is still required.","Revisa esta operación exacta y abre la consola. Sigue siendo necesaria la confirmación local."));
                }
                if let Some(ReviewView::Maintenance{store,account,kind})=&s.review{
                    rows.push(format!("{account} · {kind:?} · {store:?}"));
                    rows.push(tr("Local maintenance; no provider login or credential deletion. The broker will refuse registered or revoked IDs. NTFS volume flush may require administrator maintenance outside the UI.","Mantenimiento local; sin login ni eliminación de credenciales. El broker rechazará identificadores registrados o revocados. El vaciado NTFS puede requerir mantenimiento administrativo fuera de la interfaz."));
                }
                if let Some(ReviewView::Recovery{store,..})=&s.review{
                    rows.push(format!("{store:?}"));
                    rows.push(tr("Restart recovery only: confirm the same installation and full restart in the local console. Never releases an uncertain live process.","Solo recuperación tras reinicio: confirma la misma instalación y el reinicio completo en la consola local. No libera un proceso vivo incierto."));
                }
            }else if matches!(s.activity,Activity::ReviewReady|Activity::RecoveryReady){rows.push(tr("Review expired or hidden; prepare again.","Revisión caducada u oculta; prepara otra."));}
            if let Some(report)=s.diagnostic.filter(|_|s.diagnostic_until.is_some_and(|t|Instant::now()<t)){
                rows.push(format!("{}: {:?} · {:?} · identity_present={} · expiry_present={}",tr("CLI diagnostic (unverified)","Diagnóstico CLI (sin verificar)"),report.login,report.plan,report.identity_present,report.expiry_present));
            }
        }
        if let Some(c)=self.completion{rows.push(format!("{}: {c:?}",tr("Wrapper observation","Observación del proceso")));}
        if self.failed{rows.push(tr("Operation refused or observation failed.","Operación rechazada o fallo de observación."));}
        rows.push(tr("No canonical registration, subscription verification or chat execution is inferred.","No implica registro canónico, suscripción verificada ni ejecución de chat."));rows
    }
}
