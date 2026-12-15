//! Explicit human-only native PTY experiment. No model/tool/IPC route.
use crate::{Action, ControlSpec, Key, Locale, Panel, Text};
use ai_terminal::pty::{CloseBudget, CloseOutcome, ManualPtySpec, Size,
    worker::{Worker, Monitor, Phase, Completion, Receipt, ControlResult}};
use std::{ffi::OsString, io, path::PathBuf, sync::mpsc::{self, Receiver, TryRecvError}, time::Duration};

const CAPACITY:usize=64*1024;
const PAGE:usize=256;
const MAX_INPUT:usize=1024;
const SIZE:Size=Size{rows:24,cols:80};
const LARGE:Size=Size{rows:30,cols:120};
#[derive(Clone)]
pub(crate) struct Config{executable:PathBuf,cwd:PathBuf,expected:[u8;32],mapped:bool}
impl Config{pub(crate) fn mapped(&self)->bool{self.mapped}}
struct Prepared{spec:ManualPtySpec,executable:PathBuf,cwd:PathBuf}
#[derive(Debug,Clone,Copy,PartialEq,Eq,Hash)]
pub enum Command{Review,Refresh,Launch,Send,Interrupt,Resize,Close,Acknowledge,Reset}
impl Command{pub(crate) fn requires_scope(self)->bool{matches!(self,Self::Review|Self::Launch|Self::Send|Self::Resize)}}
enum Review{Idle,Preparing{rx:Receiver<Result<Prepared,()>>,discard:bool},Ready(Prepared),Rejected,Consumed}
#[derive(Clone,Copy,PartialEq,Eq)]
enum InputState{Idle,Pending,Applied,Failed,Discarded,Unconfirmed}
#[cfg(all(target_os="linux",feature="offline-db"))]
struct ScopedAction{
    command:Command,draft:String,cancel:std::sync::Arc<std::sync::atomic::AtomicBool>,
    rx:Receiver<Result<std::time::Instant,()>>,
}
pub(crate) struct View{
    #[cfg(all(target_os="linux",feature="offline-db"))]
    scope_action:Option<ScopedAction>,
    #[cfg(all(target_os="linux",feature="offline-db"))]
    scope_rejected:bool,
    config:Option<Config>,project_template:Option<Config>,project_scope:Option<String>,review:Review,revision:u64,
    worker:Option<Worker>,monitor:Option<Monitor>,phase:Option<Phase>,
    attempted:bool,closing:bool,acknowledged:bool,lost:bool,
    receipt:Option<Receipt>,input:InputState,draft:String,
    cursor:u64,first:u64,through:u64,gap:u64,output:Vec<String>,observed:bool,read_failed:bool,
}
impl Default for View{
    fn default()->Self{Self{#[cfg(all(target_os="linux",feature="offline-db"))] scope_action:None,#[cfg(all(target_os="linux",feature="offline-db"))] scope_rejected:false,config:None,project_template:None,project_scope:None,review:Review::Idle,revision:0,worker:None,monitor:None,phase:None,
        attempted:false,closing:false,acknowledged:false,lost:false,receipt:None,input:InputState::Idle,draft:String::new(),
        cursor:0,first:0,through:0,gap:0,output:Vec::new(),observed:false,read_failed:false}}
}
fn hash(s:&str)->Option<[u8;32]>{
    if s.len()!=64||!s.bytes().all(|b|b.is_ascii_hexdigit()){return None;}
    let mut out=[0;32];for(i,b)in out.iter_mut().enumerate(){*b=u8::from_str_radix(&s[i*2..i*2+2],16).ok()?;}Some(out)
}
fn hex(bytes:&[u8])->String{bytes.iter().map(|b|format!("{b:02x}")).collect()}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--human-pty-lab"||a=="--project-human-pty-lab").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let i=positions[0];
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--human-pty-lab requires absolute executable, expected SHA-256 and absolute disposable cwd");
    let mapped=args[i]=="--project-human-pty-lab";
    if positions.len()!=1||i==0||i.checked_add(if mapped{3}else{4})!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);
    let exe=&tail[1];let expected=&tail[2];
    let path=|v:&OsString|->io::Result<PathBuf>{
        let s=v.to_str().filter(|s|!s.is_empty()&&s.len()<=512&&!s.chars().any(char::is_control)).ok_or_else(invalid)?;
        let p=PathBuf::from(s);if !p.is_absolute(){return Err(invalid());}Ok(p)
    };
    let cwd=if mapped{PathBuf::new()}else{path(&tail[3])?};
    Ok((args,Some(Config{executable:path(exe)?,cwd,expected:expected.to_str().and_then(hash).ok_or_else(invalid)?,mapped})))
}
fn prepare(c:Config)->Result<Prepared,()>{
    // Private disposable lab, not a sandbox or Windows ACL guarantee.
    let m=std::fs::symlink_metadata(&c.cwd).map_err(|_|())?;
    if !m.is_dir()||m.file_type().is_symlink(){return Err(());}
    #[cfg(unix)]{use std::os::unix::fs::PermissionsExt;if m.permissions().mode()&0o077!=0{return Err(());}}
    let e=std::fs::symlink_metadata(&c.executable).map_err(|_|())?;
    if !e.is_file()||e.file_type().is_symlink(){return Err(());}
    let executable=c.executable.canonicalize().map_err(|_|())?;
    let cwd=c.cwd.canonicalize().map_err(|_|())?;
    if c.mapped&&(cwd!=c.cwd||executable!=c.executable){return Err(());}
    for p in [&executable,&cwd]{
        if p.to_str().is_none_or(|s|s.len()>1024||s.chars().any(char::is_control)){return Err(());}
    }
    let spec=ManualPtySpec::new(&executable,&cwd,Vec::new(),c.expected,SIZE,CAPACITY).map_err(|_|())?;
    Ok(Prepared{spec,executable,cwd})
}
fn escaped(bytes:&[u8])->Vec<String>{
    bytes.chunks(16).enumerate().map(|(i,chunk)|{
        let text=chunk.iter().map(|&b|match b{b'\\'=>"\\\\".into(),b' '..=b'~'=>char::from(b).to_string(),_=>format!("\\x{b:02x}")}).collect::<String>();
        format!("{:04x} | {text}",i*16)
    }).collect()
}
fn tr(l:Locale,en:&'static str,es:&'static str)->&'static str{match l{Locale::En=>en,Locale::Es=>es}}
fn uncertain(p:Option<Phase>)->bool{match p{
    Some(Phase::Finished(Completion::NotOpened))=>false,
    Some(Phase::Finished(Completion::Closed{report,..}))=>report.outcome!=CloseOutcome::Confirmed,
    Some(Phase::Finished(_))=>true,_=>false}}
impl View{
    pub(crate) fn configure(&mut self,c:Config){if c.mapped{self.project_template=Some(c);}else{self.config=Some(c);}}
    pub(crate) fn is_mapped(&self)->bool{self.project_scope.is_some()}
    pub(crate) fn scope_pending(&self)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.scope_action.is_some()}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {false}
    }
    fn cancel_scope_action(&mut self)->bool{
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {self.scope_action.as_ref().is_some_and(|p|!p.cancel.swap(true,std::sync::atomic::Ordering::AcqRel))}
        #[cfg(not(all(target_os="linux",feature="offline-db")))]
        {false}
    }
    pub(crate) fn blocks_project_mutation(&self)->bool{
        self.project_template.is_some()&&(self.scope_pending()||matches!(self.review,Review::Preparing{..})||
            (self.attempted&&(!self.finished()||self.lost||uncertain(self.phase))))
    }
    pub(crate) fn revoke_project(&mut self)->bool{
        if self.project_scope.is_none(){return false;}
        let mut changed=self.cancel_scope_action()||!self.draft.is_empty();self.draft.clear();
        if !self.attempted{match &mut self.review{
            Review::Preparing{discard,..}=>{changed|=!*discard;*discard=true;},
            Review::Idle=>{},
            _=>{self.review=Review::Idle;changed=true;}
        }}
        if matches!(self.review,Review::Preparing{..}){self.refresh();}
        if self.attempted&&!self.finished()&&!self.closing&&!self.lost{self.close();changed=true;}
        if self.closing&&!self.finished()&&!self.lost{self.refresh();changed=true;}
        if changed{let _=self.advance();}changed
    }
    pub(crate) fn suspend_expired_project(&mut self)->bool{self.revoke_project()}
    pub(crate) fn can_unmap_project(&self)->bool{
        self.project_template.is_none()||self.project_scope.is_none()||(!self.blocks_project_mutation()&&self.revision<u64::MAX)
    }
    pub(crate) fn unmap_project(&mut self)->bool{
        if !self.can_unmap_project(){return false;}
        if self.project_template.is_none()||self.project_scope.is_none(){return true;}
        let mut next=Self::default();next.revision=self.revision+1;next.project_template=self.project_template.clone();*self=next;true
    }
    pub(crate) fn can_map_project(&self,root:&std::path::Path,scope:&str,write:bool)->bool{
        if self.project_template.is_none(){return true;}
        if self.project_scope.as_deref()==Some(scope)&&
            self.config.as_ref().is_some_and(|c|write&&c.cwd==root){return true;}
        !self.blocks_project_mutation()&&self.revision<u64::MAX
    }
    pub(crate) fn map_project(&mut self,root:PathBuf,scope:String,write:bool)->bool{
        if self.project_template.is_none(){return true;}
        if !self.can_map_project(&root,&scope,write){return false;}
        if self.project_scope.as_deref()==Some(scope.as_str())&&
            self.config.as_ref().is_some_and(|c|write&&c.cwd==root){return true;}
        let Some(mut config)=self.project_template.clone()else{return false;};
        let revision=self.revision+1;
        let mut next=Self::default();next.revision=revision;next.project_template=self.project_template.clone();
        next.project_scope=Some(scope);
        if write{config.cwd=root;next.config=Some(config);}
        *self=next;true
    }
    pub(crate) fn visible(&self,p:Panel)->bool{p==Panel::Terminal&&(self.config.is_some()||self.project_template.is_some())}
    fn active(&self)->bool{matches!(self.phase,Some(Phase::Active(s)) if s.exit.is_none()&&!s.stop_requested)&&!self.closing&&!self.lost}
    fn finished(&self)->bool{matches!(self.phase,Some(Phase::Finished(_)))}
    fn advance(&mut self)->bool{if let Some(n)=self.revision.checked_add(1){self.revision=n;true}else{false}}
    pub(crate) fn navigate(&mut self,from:Panel,to:Panel){
        if from!=Panel::Terminal||to==from{return;}
        self.cancel_scope_action();self.draft.clear();
        // Drain the single in-flight hash before another review; no thread
        // accumulation or stale confirmation after leaving the panel.
        if !self.attempted{match &mut self.review{Review::Preparing{discard,..}=>*discard=true,_=>self.review=Review::Idle}}
        let _=self.advance();
    }
    fn enabled(&self,c:Command)->bool{
        if self.config.is_none()||self.revision==u64::MAX{return false;}
        if self.scope_pending(){return match c{Command::Refresh=>true,Command::Close=>true,Command::Interrupt=>self.active()&&self.receipt.is_none(),_=>false};}
        match c{
            Command::Review=>!self.attempted&&matches!(self.review,Review::Idle|Review::Rejected),
            Command::Refresh=>matches!(self.review,Review::Preparing{..})||self.monitor.is_some(),
            Command::Launch=>!self.attempted&&matches!(self.review,Review::Ready(_)),
            Command::Send=>self.active()&&self.receipt.is_none()&&!self.draft.is_empty(),
            Command::Interrupt|Command::Resize=>self.active()&&self.receipt.is_none(),
            Command::Close=>self.worker.is_some()&&!self.closing&&!self.finished(),
            Command::Acknowledge=>self.attempted&&(self.lost||uncertain(self.phase))&&!self.acknowledged,
            Command::Reset=>self.project_template.is_some()&&self.attempted&&self.finished()&&!self.lost&&!uncertain(self.phase)&&self.receipt.is_none(),
        }
    }
    fn action(&self,c:Command)->Option<Action>{self.enabled(c).then_some(Action::ManualPty{revision:self.revision,command:c})}
    pub(crate) fn controls(&self,p:Panel)->Vec<ControlSpec>{
        if !self.visible(p){return Vec::new();}
        [(Command::Review,"pty-review",Text::PtyReview),(Command::Refresh,"pty-refresh",Text::PtyRefresh),
         (Command::Launch,"pty-launch",Text::PtyLaunch),(Command::Send,"pty-send",Text::PtySend),
         (Command::Interrupt,"pty-interrupt",Text::PtyInterrupt),(Command::Resize,"pty-resize",Text::PtyResize),
         (Command::Close,"pty-close",Text::PtyClose),(Command::Acknowledge,"pty-ack",Text::PtyAcknowledge),(Command::Reset,"pty-reset",Text::PtyReset)]
            .into_iter().map(|(c,id,label)|ControlSpec{id,label,action:self.action(c),selected:false}).collect()
    }
    pub(crate) fn draft(&self,p:Panel)->Option<&str>{(self.visible(p)&&self.active()&&self.receipt.is_none()&&!self.scope_pending()).then_some(self.draft.as_str())}
    pub(crate) fn key(&mut self,p:Panel,key:Key<'_>)->bool{
        if self.draft(p).is_none()||self.revision==u64::MAX{return false;}
        // No paste, IME, special-key forwarding or automatic submission.
        let changed=match key{
            Key::Insert(s) if !s.is_empty()&&s.bytes().all(|b|matches!(b,b' '..=b'~'))&&self.draft.len().saturating_add(s.len())<=MAX_INPUT=>{self.draft.push_str(s);true},
            Key::Backspace=>self.draft.pop().is_some(),Key::Escape=>{let b=!self.draft.is_empty();self.draft.clear();b},_=>false};
        changed&&self.advance()
    }
    fn begin_review(&mut self){
        let Some(c)=self.config.clone()else{return;};let(tx,rx)=mpsc::sync_channel(1);
        match std::thread::Builder::new().name("rust-ai-pty-review".into()).spawn(move||{let _=tx.send(prepare(c));}){
            Ok(_)=>self.review=Review::Preparing{rx,discard:false},Err(_)=>self.review=Review::Rejected}
    }
    fn refresh(&mut self){
        if let Review::Preparing{rx,discard}=&self.review{
            match rx.try_recv(){
                Err(TryRecvError::Empty)=>{},result=>{
                    self.review=if *discard{Review::Idle}else{match result{Ok(Ok(prepared))=>Review::Ready(prepared),_=>Review::Rejected}};
                }}
            return;
        }
        let Some(monitor)=&self.monitor else{return;};
        match monitor.phase(){Ok(p)=>self.phase=Some(p),Err(_)=>{self.lost=true;self.draft.clear();}}
        if let Some(receipt)=&mut self.receipt{
            match receipt.poll(){Ok(None)=>{},result=>{
                self.input=match result{Ok(Some(ControlResult::Applied))=>InputState::Applied,
                    Ok(Some(ControlResult::Failed(_)))=>InputState::Failed,Ok(Some(ControlResult::Discarded))=>InputState::Discarded,_=>InputState::Unconfirmed};
                self.receipt=None;}}
        }
        self.read_failed=false;
        match monitor.output_view(){
            Ok(Some(view))=>match view.page(self.cursor,PAGE){
                Ok(page)=>{self.observed=true;self.first=page.first;self.cursor=page.next;self.through=page.available_through;
                    self.gap=page.gap_bytes;self.output=escaped(&page.bytes);}
                Err(_)=>{self.read_failed=true;self.output.clear();}},
            Ok(None)=>{},Err(_)=>{self.read_failed=true;self.output.clear();}
        }
        if !self.active(){self.draft.clear();}
    }
    fn launch(&mut self){
        let Review::Ready(p)=std::mem::replace(&mut self.review,Review::Consumed)else{return;};
        self.attempted=true;let digest=p.spec.review_sha256();
        match CloseBudget::new(Duration::from_secs(5)).and_then(|b|Worker::launch(p.spec,digest,true,b)){
            Ok(worker)=>{self.monitor=Some(worker.monitor());self.worker=Some(worker);self.phase=Some(Phase::Opening);}
            Err(_)=>self.lost=true}
    }
    fn issue(&mut self,c:Command){
        let Some(worker)=&self.worker else{return;};
        let result=match c{
            Command::Send=>{let mut b=self.draft.as_bytes().to_vec();b.push(b'\r');let r=worker.input(&b);if r.is_ok(){self.draft.clear();}r}
            Command::Interrupt=>worker.interrupt(),
            Command::Resize=>{let s=match self.phase{Some(Phase::Active(s)) if s.size==SIZE=>LARGE,_=>SIZE};worker.resize(s)}
            _=>return};
        match result{Ok(r)=>{self.receipt=Some(r);self.input=InputState::Pending;},Err(_)=>self.input=InputState::Failed}
    }
    fn close(&mut self){self.cancel_scope_action();self.draft.clear();if let Some(w)=&self.worker{match w.close(){Ok(())=>self.closing=true,Err(_)=>self.lost=true}}}
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn apply_scoped(&mut self,p:Panel,revision:u64,c:Command,scope:crate::db_review::OperationScope)->bool{
        use std::sync::{Arc,atomic::AtomicBool};
        if !self.is_mapped()||!c.requires_scope()||!self.visible(p)||self.action(c)!=Some(Action::ManualPty{revision,command:c}){return false;}
        let Some(config)=self.config.as_ref()else{return false;};
        let root=config.cwd.clone();
        let draft=self.draft.clone();
        if !self.advance(){return false;}
        self.scope_rejected=false;
        let cancel=Arc::new(AtomicBool::new(false));let flag=Arc::clone(&cancel);let(tx,rx)=mpsc::sync_channel(1);
        let work=std::thread::Builder::new().name("rust-ai-pty-scope".into()).spawn(move||{
            let result=scope.verify(&root,None,true,&flag).map(|_|std::time::Instant::now()).map_err(|_|());
            let _=tx.send(result);
        });
        if work.is_err(){self.scope_rejected=true;return true;}
        self.scope_action=Some(ScopedAction{command:c,draft,cancel,rx});true
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    pub(crate) fn poll_scope_action(&mut self,p:Panel,scope_current:bool)->bool{
        use std::sync::atomic::Ordering;
        let Some(pending)=self.scope_action.as_ref()else{return false;};
        let result=match pending.rx.try_recv(){Err(TryRecvError::Empty)=>return false,Ok(r)=>r,Err(TryRecvError::Disconnected)=>Err(())};
        let Some(pending)=self.scope_action.take()else{return false;};
        let allowed=scope_current&&p==Panel::Terminal&&!pending.cancel.load(Ordering::Acquire)
            &&result.is_ok_and(|at|at.elapsed()<Duration::from_secs(5))
            &&self.draft==pending.draft&&self.enabled(pending.command);
        if !self.advance(){return false;}
        if allowed{self.scope_rejected=false;self.execute(pending.command);}
        else{self.scope_rejected=true;}
        true
    }
    pub(crate) fn apply(&mut self,p:Panel,revision:u64,c:Command)->bool{
        if self.is_mapped()&&c.requires_scope(){return false;}
        if !self.visible(p)||self.action(c)!=Some(Action::ManualPty{revision,command:c})||!self.advance(){return false;}
        if matches!(c,Command::Close|Command::Interrupt|Command::Acknowledge){self.cancel_scope_action();}
        self.execute(c);true
    }
    fn execute(&mut self,c:Command){
        match c{Command::Review=>self.begin_review(),Command::Refresh=>self.refresh(),Command::Launch=>self.launch(),
            Command::Send|Command::Interrupt|Command::Resize=>self.issue(c),Command::Close=>self.close(),
            Command::Acknowledge=>{self.close();self.acknowledged=true;},
            Command::Reset=>{
                let mut next=Self::default();next.revision=self.revision;next.config=self.config.clone();
                next.project_template=self.project_template.clone();next.project_scope=self.project_scope.clone();*self=next;
            }}
    }
    /// Explicit GPUI window-close veto; force termination remains outside it.
    pub(crate) fn allow_window_close(&mut self)->bool{
        self.cancel_scope_action();
        if self.scope_pending(){return false;}
        if !self.attempted{return true;}
        if let Some(m)=&self.monitor{match m.phase(){Ok(p)=>self.phase=Some(p),Err(_)=>self.lost=true}}
        if self.finished(){return !uncertain(self.phase)||self.acknowledged;}
        if !self.closing{self.close();}
        if self.lost{return self.acknowledged;}
        let _=self.advance();false
    }
    pub(crate) fn lines(&self,p:Panel,l:Locale)->Vec<String>{
        if !self.visible(p){return Vec::new();}let Some(c)=&self.config else{return vec![tr(l,"Select an explicitly writable mapped project to enable the human PTY laboratory.","Selecciona un proyecto asociado con escritura explícita para habilitar el laboratorio PTY humano.").into()];};
        let mut rows=vec![tr(l,"Human PTY lab · live, not sandboxed","Laboratorio PTY humano · en vivo, sin aislamiento").into(),
            tr(l,"Trusted executable and disposable private directory only. No secrets; descendants and Windows ACL not verified.",
                "Solo ejecutable confiable y directorio privado descartable. Sin secretos; descendientes y ACL Windows no verificados.").into(),
            format!("{}: {}",tr(l,"Executable","Ejecutable"),c.executable.to_string_lossy().escape_default()),
            format!("{}: {}",tr(l,"Working directory","Directorio de trabajo"),c.cwd.to_string_lossy().escape_default()),
            format!("SHA-256: {}",hex(&c.expected)),
            tr(l,"No arguments; explicit launch; 80×24; 64 KiB retained; output escaped; manual polling.",
                "Sin argumentos; inicio explícito; 80×24; 64 KiB retenidos; salida escapada; consulta manual.").into()];
        if let Some(scope)=&self.project_scope{
            rows.push(format!("{}: {scope}",tr(l,"Mapped project","Proyecto asociado")));
            rows.push(tr(l,"Initial cwd only; the process may leave it. Close and poll the session before switching projects or modifying Git.",
                "Solo cwd inicial; el proceso puede salir de él. Cierra y consulta la sesión antes de cambiar de proyecto o modificar Git.").into());
        }
        #[cfg(all(target_os="linux",feature="offline-db"))]
        {
            if let Some(pending)=&self.scope_action{
                rows.push(if pending.cancel.load(std::sync::atomic::Ordering::Acquire){
                    tr(l,"Cancelled scope check draining; no terminal effect.","Comprobación cancelada en curso; sin efecto en terminal.")
                }else{tr(l,"Checking exact project scope before terminal action; no effect yet.","Comprobando ámbito exacto antes de la acción de terminal; aún sin efecto.")}.into());
            }else if self.scope_rejected{rows.push(tr(l,"Terminal action rejected or cancelled before dispatch; no automatic retry.","Acción de terminal rechazada o cancelada antes de ejecutarse; sin reintento automático.").into());}
        }
        match &self.review{
            Review::Idle=>rows.push(tr(l,"Ready for read-only review.","Preparado para revisión sin ejecución.").into()),
            Review::Preparing{discard,..}=>rows.push(if *discard{tr(l,"Discarded review draining; poll before retry.","Revisión descartada en curso; consulta antes de repetir.")}else{tr(l,"Review pending; poll for result.","Revisión pendiente; consulta el resultado.")}.into()),
            Review::Ready(p)=>{rows.push(format!("{}: {}",tr(l,"Canonical executable","Ejecutable canónico"),p.executable.to_string_lossy().escape_default()));
                rows.push(format!("{}: {}",tr(l,"Canonical cwd","Directorio canónico"),p.cwd.to_string_lossy().escape_default()));
                rows.push(format!("{}: {}",tr(l,"Reviewed fingerprint; confirm trusted launch","Huella revisada; confirma inicio confiable"),hex(&p.spec.review_sha256())));}
            Review::Rejected=>rows.push(tr(l,"Review rejected; no launch.","Revisión rechazada; sin inicio.").into()),Review::Consumed=>{}
        }
        if self.attempted{
            let status=match self.phase{
                Some(Phase::Opening)=>tr(l,"Opening","Abriendo"),
                Some(Phase::Active(_)) if self.closing=>tr(l,"Close requested; awaiting receipt","Cierre solicitado; esperando recibo"),
                Some(Phase::Active(s)) if s.stop_requested=>tr(l,"Native stop requested; no new input","Parada nativa solicitada; sin entrada nueva"),
                Some(Phase::Active(_))=>tr(l,"Active at last observation","Activa en última observación"),
                Some(Phase::Closing)=>tr(l,"Closing; no new controls","Cerrando; sin nuevos controles"),
                Some(Phase::Finished(Completion::NotOpened))=>tr(l,"Not opened","No abierta"),
                Some(Phase::Finished(Completion::Closed{report,..})) if report.outcome==CloseOutcome::Confirmed=>tr(l,"Direct child and transport closure confirmed; descendants not verified","Cierre del hijo directo y transporte confirmado; descendientes no verificados"),
                Some(Phase::Finished(_))=>tr(l,"Cleanup unconfirmed; review required","Limpieza no confirmada; requiere revisión"),
                None=>tr(l,"Launch or observation unconfirmed","Inicio u observación no confirmados")};
            rows.push(status.into());
            if self.lost{rows.push(tr(l,"Worker observation lost; no restart. Acknowledge uncertainty.","Observación del worker perdida; sin reinicio. Reconoce la incertidumbre.").into());}
            if let Some(Phase::Active(s))=self.phase{rows.push(format!("{}: {}×{}",tr(l,"Observed geometry","Geometría observada"),s.size.cols,s.size.rows));}
            if self.input!=InputState::Idle{rows.push(match self.input{
                InputState::Pending=>tr(l,"Queued, not applied","En cola, sin aplicar"),InputState::Applied=>tr(l,"Applied","Aplicado"),
                InputState::Failed=>tr(l,"Rejected or failed; do not blindly retry","Rechazado o fallido; no reintentar a ciegas"),
                InputState::Discarded=>tr(l,"Discarded before native I/O","Descartado antes de E/S nativa"),_=>tr(l,"Control unconfirmed","Control no confirmado")}.into());}
            if self.read_failed{rows.push(tr(l,"Output read failed; no stale page retained.","Fallo de lectura; sin página obsoleta.").into());}
            else if self.observed{rows.push(format!("{}: {}–{} / {} · {}: {}",tr(l,"Observed byte span","Intervalo de bytes observado"),self.first,self.cursor,self.through,tr(l,"Dropped before cursor","Perdidos antes del cursor"),self.gap));rows.extend(self.output.iter().cloned());}
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn config()->io::Result<Config>{let p=std::env::current_dir()?;Ok(Config{executable:p.join("missing"),cwd:p,expected:[1;32],mapped:false})}
    #[test]fn hash_and_safe_bytes(){assert_eq!(hash(&"Aa".repeat(32)),Some([0xaa;32]));assert!(hash(&"g".repeat(64)).is_none());assert_eq!(escaped(&[b'a',0x1b,b'\\',0xff,b'\n']),vec!["0000 | a\\x1b\\\\\\xff\\x0a"]);}
    #[test]fn passive_and_no_launch_without_review()->io::Result<()>{let mut v=View::default();v.configure(config()?);assert!(v.visible(Panel::Terminal));assert!(!v.visible(Panel::Chat));assert!(v.worker.is_none());assert!(!v.apply(Panel::Terminal,0,Command::Launch));assert!(v.allow_window_close());Ok(())}
    #[test]fn startup_validation()->io::Result<()>{let c=config()?;let a=vec!["fixtures".into(),"--human-pty-lab".into(),c.executable.into_os_string(),hex(&c.expected).into(),c.cwd.into_os_string()];assert!(split_startup_args(a.clone())?.1.is_some());let mut b=a.clone();b[3]="abc".into();assert!(split_startup_args(b).is_err());let mut b=a;b[2]="relative".into();assert!(split_startup_args(b).is_err());Ok(())}
    #[test]fn discard_review_drains_and_rejects_stale_action()->io::Result<()>{let mut v=View::default();v.configure(config()?);assert!(!v.apply(Panel::Chat,0,Command::Review));let(tx,rx)=mpsc::sync_channel(1);v.review=Review::Preparing{rx,discard:false};v.navigate(Panel::Terminal,Panel::Chat);assert!(v.action(Command::Review).is_none());assert!(!v.apply(Panel::Terminal,0,Command::Launch));drop(tx);v.refresh();assert!(matches!(v.review,Review::Idle));Ok(())}
    #[test]fn lost_session_needs_ack_no_restart()->io::Result<()>{let mut v=View::default();v.configure(config()?);v.attempted=true;v.lost=true;assert!(!v.allow_window_close());assert!(v.action(Command::Review).is_none());assert!(v.apply(Panel::Terminal,v.revision,Command::Acknowledge));assert!(v.allow_window_close());Ok(())}
    #[test]fn mapped_terminal_requires_write_scope_and_blocks_uncertain_switch()->io::Result<()>{
        let mut c=config()?;c.mapped=true;c.cwd=PathBuf::new();
        let mut v=View::default();v.configure(c);
        assert!(v.visible(Panel::Terminal));assert!(v.action(Command::Review).is_none());
        let root=std::env::current_dir()?;
        assert!(v.map_project(root.clone(),"w/p".into(),false));assert!(v.config.is_none());
        assert!(v.map_project(root.clone(),"w/p".into(),true));assert!(v.action(Command::Review).is_some());
        let rev=v.revision;let(tx,rx)=mpsc::sync_channel(1);v.review=Review::Preparing{rx,discard:false};
        assert!(!v.can_map_project(&root,"w/q",true));assert!(v.blocks_project_mutation());
        v.navigate(Panel::Terminal,Panel::Library);drop(tx);v.refresh();
        assert!(v.map_project(root.clone(),"w/q".into(),true));assert!(v.revision>rev);
        assert!(!v.apply(Panel::Terminal,rev,Command::Launch));
        v.attempted=true;v.lost=true;assert!(!v.can_map_project(&root,"w/r",true));
        v.acknowledged=true;assert!(!v.can_map_project(&root,"w/r",true));assert!(!v.unmap_project());Ok(())
    }
    #[test]fn mapped_startup_has_no_cwd_and_no_implicit_launch()->io::Result<()>{
        let c=config()?;let a=vec!["fixtures".into(),"--project-human-pty-lab".into(),c.executable.into_os_string(),hex(&c.expected).into()];
        let (_,c)=split_startup_args(a)?;let c=c.ok_or_else(||io::Error::other("missing mapped config"))?;
        assert!(c.mapped());assert!(c.cwd.as_os_str().is_empty());
        let mut v=View::default();v.configure(c);assert!(v.config.is_none());assert!(!v.apply(Panel::Terminal,0,Command::Launch));Ok(())
    }
    #[test]fn mapped_reset_only_after_confirmed_finish()->io::Result<()>{
        let mut c=config()?;c.mapped=true;
        let mut v=View::default();v.configure(c);
        assert!(v.map_project(std::env::current_dir()?,"w/p".into(),true));
        v.attempted=true;v.phase=Some(Phase::Opening);
        assert!(!v.apply(Panel::Terminal,v.revision,Command::Reset));
        v.phase=Some(Phase::Finished(Completion::NotOpened));
        let old=v.revision;assert!(v.apply(Panel::Terminal,old,Command::Reset));
        assert!(!v.attempted);assert!(v.action(Command::Review).is_some());
        assert!(!v.apply(Panel::Terminal,old,Command::Launch));Ok(())
    }
    #[cfg(all(target_os="linux",feature="offline-db"))]
    #[test]fn scoped_terminal_rejects_direct_review_and_cancelled_completion()->io::Result<()>{
        use std::sync::{Arc,atomic::AtomicBool};
        let mut c=config()?;c.mapped=true;
        let mut v=View::default();v.configure(c);
        assert!(v.map_project(std::env::current_dir()?,"w/p".into(),true));
        let rev=v.revision;assert!(!v.apply(Panel::Terminal,rev,Command::Review));
        let(tx,rx)=mpsc::sync_channel(1);
        v.scope_action=Some(ScopedAction{command:Command::Review,draft:String::new(),cancel:Arc::new(AtomicBool::new(false)),rx});
        assert!(v.blocks_project_mutation());assert!(!v.allow_window_close());
        tx.send(Ok(std::time::Instant::now())).map_err(|_|io::Error::other("scope channel"))?;
        assert!(v.poll_scope_action(Panel::Terminal,true));assert!(v.scope_rejected);assert!(matches!(v.review,Review::Idle));
        assert!(!v.scope_pending());assert!(!v.attempted);assert!(v.worker.is_none());
        let(tx,rx)=mpsc::sync_channel(1);
        v.scope_action=Some(ScopedAction{command:Command::Review,draft:String::new(),cancel:Arc::new(AtomicBool::new(false)),rx});
        v.navigate(Panel::Terminal,Panel::Library);
        tx.send(Ok(std::time::Instant::now())).map_err(|_|io::Error::other("scope channel"))?;
        assert!(v.poll_scope_action(Panel::Library,true));assert!(v.scope_rejected);assert!(matches!(v.review,Review::Idle));Ok(())
    }
    #[test]fn no_input_without_active_session()->io::Result<()>{let mut v=View::default();v.configure(config()?);assert!(!v.key(Panel::Terminal,Key::Insert("test")));assert!(v.draft.is_empty());assert!(v.action(Command::Send).is_none());Ok(())}
}
