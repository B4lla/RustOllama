//! Shared native Providers diagnostic view. No provider actions, login or
//! invented usage. The frontend schedules Request::run off its UI thread.
use crate::Locale;
use ai_ipc::{claude_runtime::{ClientSnapshot,Presentation},control::ControlError,linux::ClaudeRuntimeClient};
use std::{path::{Path,PathBuf},time::{Duration,Instant},ffi::OsString,io};
use ai_ipc::claude_runtime::{self as wire,Operation,Reply,Code,Stage};
const MAX_TARGETS:usize=16;
pub(crate) type Target=(PathBuf,String,String);
pub(crate) fn split_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Vec<Target>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--claude-runtime"||a=="--claude-runtimes").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,Vec::new()));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"final --claude-runtime DIR SESSION ACCOUNT or --claude-runtimes DIR SESSION ACCOUNT [...]");
    let i=positions[0];
    if positions.len()!=1||i==0{return Err(invalid());}
    let tail=args.split_off(i);
    let count=tail.len()-1;
    if count==0||count%3!=0||count/3>MAX_TARGETS||(tail[0]=="--claude-runtime"&&count!=3){return Err(invalid());}
    let mut targets:Vec<Target>=Vec::new();
    for row in tail[1..].chunks_exact(3){
        let dir=PathBuf::from(&row[0]);
        let session=row[1].to_str().ok_or_else(invalid)?.to_owned();
        let account=row[2].to_str().ok_or_else(invalid)?.to_owned();
        if !dir.is_absolute()||ClientSnapshot::new(session.clone(),account.clone()).is_err()
            ||targets.iter().any(|(d,s,a)|d==&dir||(s==&session&&a==&account)){return Err(invalid());}
        targets.push((dir,session,account));
    }
    Ok((args,targets))
}
fn relative_deadline(anchor:Instant,r:&Reply)->Result<Instant,ControlError>{
    let ttl=r.expires_ms.checked_sub(r.observed_ms).filter(|v|*v>0&&*v<=15_000).ok_or(ControlError::Invalid)?;
    let end=anchor.checked_add(Duration::from_millis(ttl)).ok_or(ControlError::Invalid)?;
    if Instant::now()>=end{return Err(ControlError::Invalid);}
    Ok(end)
}
#[derive(Clone)]
struct Selection{dir:PathBuf,session:String,account:String}
#[derive(Default)]
pub struct View{selection:Option<Selection>,targets:Vec<Selection>,active:usize,selection_revision:u64,generation:u64,busy:bool,
    snapshot:Option<(Presentation,Instant)>,catalog:Option<(wire::CatalogReply,Instant)>,failed:bool,wake:Option<u64>}
pub struct Request{generation:u64,selection:Selection}
pub struct Completion{generation:u64,result:Result<(Presentation,Instant),ControlError>,catalog:Option<(wire::CatalogReply,Instant)>}
/// A one-shot UI wake, fenced by the same generation as its observation.
#[derive(Clone,Copy)]
pub struct Wake{generation:u64,delay:Duration}
impl Wake{pub fn delay(self)->Duration{self.delay}}
const REFRESH_INTERVAL:Duration=Duration::from_secs(5);
const FAILURE_BACKOFF:Duration=Duration::from_secs(10);
impl Request{
    pub fn generation(&self)->u64{self.generation}
    /// Out-of-process read-only refresh. Anchor the daemon's remaining TTL
    /// at request start rather than assuming both processes share an epoch.
    pub fn run_local(self)->Completion{
        let generation=self.generation;
        let (result,catalog)=match tokio::runtime::Builder::new_current_thread().enable_all().build(){
            Ok(rt)=>rt.block_on(async{
                let catalog=self.read_catalog().await.ok();
                (self.read_local().await,catalog)
            }),Err(_)=>(Err(ControlError::Invalid),None),
        };
        Completion{generation,result,catalog}
    }
    async fn read_catalog(&self)->Result<(wire::CatalogReply,Instant),ControlError>{
        let q=wire::CatalogRequest{version:wire::VERSION,sequence:1,session:self.selection.session.clone(),
            account:self.selection.account.clone(),epoch:1,after:None,limit:wire::CATALOG_LIMIT};
        let anchor=Instant::now();
        let reply=ai_ipc::linux::claude_catalog_request(&self.selection.dir,q.clone()).await?;
        wire::validate_catalog_exchange(&q,&reply)?;
        if reply.code!=Code::Ok as i32{return Err(ControlError::Invalid);}
        let ttl=reply.expires_ms.checked_sub(reply.observed_ms).ok_or(ControlError::Invalid)?;
        let deadline=anchor.checked_add(Duration::from_millis(ttl)).ok_or(ControlError::Invalid)?;
        if Instant::now()>=deadline{return Err(ControlError::Invalid);}
        Ok((reply,deadline))
    }
    async fn read_local(self)->Result<(Presentation,Instant),ControlError>{
        let q=wire::Request{version:wire::VERSION,sequence:1,session:self.selection.session.clone(),
            account:self.selection.account.clone(),epoch:1,operation:Operation::Status as i32,revision:0};
        let anchor=Instant::now();
        let r=ai_ipc::linux::claude_runtime_request(&self.selection.dir,q.clone()).await?;
        wire::validate_exchange(&q,&r)?;
        if r.code!=Code::Ok as i32{return Err(ControlError::Invalid);}
        let mut deadline=relative_deadline(anchor,&r)?;
        let mut observation=None;
        if r.observation_available&&!r.stopping{
            let read=wire::Request{sequence:2,operation:Operation::ReadObservation as i32,revision:r.revision,..q};
            let anchor=Instant::now();
            let reply=ai_ipc::linux::claude_runtime_request(&self.selection.dir,read.clone()).await?;
            wire::validate_exchange(&read,&reply)?;
            if reply.code!=Code::Ok as i32||reply.stage!=r.stage||reply.stopping!=r.stopping
                ||reply.recovery_required!=r.recovery_required||reply.can_reselect!=r.can_reselect
                ||reply.can_stop!=r.can_stop||reply.stop_pending!=r.stop_pending
                ||reply.observed_ms<r.observed_ms{return Err(ControlError::Invalid);}
            deadline=deadline.min(relative_deadline(anchor,&reply)?);
            observation=reply.observation;
        }
        if Instant::now()>=deadline{return Err(ControlError::Invalid);}
        Ok((Presentation{session:r.session,account:r.account,revision:r.revision,
            stage:Stage::try_from(r.stage).map_err(|_|ControlError::Invalid)?,expires_ms:r.expires_ms,
            stopping:r.stopping,recovery_required:r.recovery_required,can_reselect:r.can_reselect,
            can_stop:r.can_stop,stop_pending:r.stop_pending,observation},deadline))
    }
    /// Run on a worker, with the authenticated daemon's clock domain.
    pub async fn run(self,mut clock:impl FnMut()->u64)->Completion{
        let result=async{
            let mut client=ClaudeRuntimeClient::new(&self.selection.dir,self.selection.session,self.selection.account)?;
            client.refresh(&mut clock).await?;
            // Anchor before reading the clock: time spent projecting never
            // increases the visible validity period.
            let anchor=Instant::now();let now=clock();
            let value=client.presentation(now).ok_or(ControlError::Invalid)?;
            let ttl=value.expires_ms.checked_sub(now).ok_or(ControlError::Invalid)?;
            let expires=anchor.checked_add(Duration::from_millis(ttl)).ok_or(ControlError::Invalid)?;
            Ok((value,expires))
        }.await;
        Completion{generation:self.generation,result,catalog:None}
    }
}
impl View{
    pub fn configured(&self)->bool{self.selection.is_some()}
    /// Retire in-flight results and timer callbacks without changing selection.
    pub fn suspend(&mut self){
        self.snapshot=None;self.catalog=None;self.busy=false;self.failed=false;self.wake=None;
        self.generation=self.generation.saturating_add(1);
    }
    pub fn disconnect(&mut self){self.suspend();self.selection=None;self.targets.clear();self.active=0;self.selection_revision=self.selection_revision.saturating_add(1);}
    pub fn select(&mut self,dir:&Path,session:String,account:String)->Result<(),ControlError>{
        self.configure(vec![(dir.to_path_buf(),session,account)])
    }
    /// Explicit allowlist of independently hosted diagnostic targets.
    /// This is not a discovered provider account catalog or a login grant.
    pub fn configure(&mut self,targets:Vec<Target>)->Result<(),ControlError>{
        self.disconnect();
        if targets.is_empty()||targets.len()>MAX_TARGETS||self.generation==u64::MAX
            ||self.selection_revision==u64::MAX{return Err(ControlError::Invalid);}
        let mut checked:Vec<Selection>=Vec::new();
        for (dir,session,account) in targets{
            ClientSnapshot::new(session.clone(),account.clone())?;
            if !dir.is_absolute()||checked.iter().any(|s|s.dir==dir||(s.session==session&&s.account==account)){
                return Err(ControlError::Invalid);
            }
            checked.push(Selection{dir,session,account});
        }
        self.selection=checked.first().cloned();self.targets=checked;Ok(())
    }
    pub fn switch(&mut self,revision:u64,next:bool)->bool{
        if self.selection_revision!=revision||self.selection_revision==u64::MAX||self.generation==u64::MAX{return false;}
        let Some(index)=self.target_index(next)else{return false;};
        let Some(selection)=self.targets.get(index).cloned()else{return false;};
        self.suspend();self.active=index;self.selection=Some(selection);
        self.selection_revision+=1;true
    }
    fn target_index(&self,next:bool)->Option<usize>{
        if next{self.active.checked_add(1).filter(|i|*i<self.targets.len())}else{self.active.checked_sub(1)}
    }
    pub fn controls(&self)->Vec<crate::ControlSpec>{
        if self.targets.len()<2{return Vec::new();}
        [("claude-target-prev",crate::Text::ClaudePreviousTarget,false),("claude-target-next",crate::Text::ClaudeNextTarget,true)]
            .into_iter().map(|(id,label,next)|crate::ControlSpec{id,label,selected:false,
                action:self.target_index(next).filter(|_|self.selection_revision<u64::MAX&&self.generation<u64::MAX)
                    .map(|_|crate::Action::ClaudeTarget{revision:self.selection_revision,next})}).collect()
    }
    pub fn begin(&mut self)->Option<Request>{
        if self.busy{return None;}
        let selection=self.selection.clone()?;
        self.generation=self.generation.checked_add(1)?;
        self.busy=true;self.failed=false;self.wake=None;self.snapshot=None;self.catalog=None;
        Some(Request{generation:self.generation,selection})
    }
    pub fn complete(&mut self,c:Completion)->bool{
        if !self.busy||c.generation!=self.generation{return false;}
        self.busy=false;
        self.catalog=None;
        match c.result{
            Ok((v,deadline)) if Instant::now()<deadline
                &&self.selection.as_ref().is_some_and(|s|s.session==v.session&&s.account==v.account)
                &&self.snapshot.as_ref().is_none_or(|(old,_)|old.revision<=v.revision)=>{
                self.catalog=c.catalog.filter(|(page,end)|Instant::now()<*end
                    &&page.session==v.session&&page.account==v.account&&!v.stopping);
                self.snapshot=Some((v,deadline));self.failed=false;
            }
            _=>{self.snapshot=None;self.failed=true;}
        }
        true
    }
    pub fn start_failed(&mut self,generation:u64){if self.busy&&generation==self.generation{self.snapshot=None;self.busy=false;self.failed=true;}}
    pub fn ready(&self)->bool{self.configured()&&!self.busy&&self.generation<u64::MAX}
    pub fn arm(&mut self)->Option<Wake>{
        if !self.ready()||self.wake.is_some(){return None;}
        let delay=if self.failed{FAILURE_BACKOFF}else{
            self.snapshot.as_ref().map_or(REFRESH_INTERVAL,|(_,end)|
                end.saturating_duration_since(Instant::now()).min(REFRESH_INTERVAL))
        };
        self.wake=Some(self.generation);
        Some(Wake{generation:self.generation,delay})
    }
    /// Clear the old sample before starting another exchange. Even a slow
    /// worker cannot leave an expired value visible on a static screen.
    pub fn wake(&mut self,wake:Wake)->bool{
        if self.wake!=Some(wake.generation)||self.generation!=wake.generation||!self.ready(){return false;}
        self.wake=None;self.snapshot=None;self.catalog=None;true
    }
    pub fn presentation(&self)->Option<&Presentation>{
        self.snapshot.as_ref().filter(|(_,end)|Instant::now()<*end).map(|(v,_)|v)
    }
    pub fn lines(&self,locale:Locale)->Vec<String>{
        let Some(s)=self.selection.as_ref()else{return Vec::new();};
        let tr=|en:&str,es:&str|if locale==Locale::Es{es.to_owned()}else{en.to_owned()};
        let mut lines=vec![format!("Claude · {} · {}",s.account,s.session)];
        lines.push(format!("{} {}/{}",tr("Configured target","Destino configurado"),self.active+1,self.targets.len()));
        if self.targets.len()>1{
            lines.extend(self.targets.iter().enumerate().map(|(i,t)|
                format!("{} {} · {}",if i==self.active{"●"}else{"○"},t.account,t.session)));
        }
        if self.busy{lines.push(tr("Refreshing…","Actualizando…"));}
        let Some(v)=self.presentation()else{
            lines.push(if self.failed{tr("Connection unavailable","Conexión no disponible")}else{tr("No current snapshot","Sin datos vigentes")});
            return lines;
        };
        lines.push(format!("{}: {:?} · {}",tr("State","Estado"),v.stage,v.revision));
        if v.recovery_required{lines.push(tr("Recovery required","Requiere recuperación"));}
        if v.stop_pending{lines.push(tr("Stop requested; independent confirmation required","Parada solicitada; requiere confirmación independiente"));}
        lines.push(tr("Registered accounts (metadata only)","Cuentas registradas (solo metadatos)"));
        if let Some((page,_))=self.catalog.as_ref().filter(|(_,end)|Instant::now()<*end){
            for row in &page.accounts{
                let state=if row.revoked{tr("Revoked","Revocada")}else if !row.subscription||row.epoch!=1{
                    tr("Unsupported registration","Registro no compatible")
                }else{tr("Login unverified","Login no verificado")};
                lines.push(format!("{} · epoch {} · {state}",row.account,row.epoch));
            }
            if page.accounts.is_empty(){lines.push(tr("No registered accounts","Sin cuentas registradas"));}
            if page.next.is_some(){lines.push(tr("First page only; more accounts exist","Solo primera página; hay más cuentas"));}
        }else{lines.push(tr("Catalog unavailable","Catálogo no disponible"));}
        let Some(o)=v.observation.as_ref()else{lines.push(tr("Usage and context unknown","Consumo y contexto desconocidos"));return lines;};
        lines.push(format!("{}: {}",tr("Native release","Versión nativa"),o.release));
        for w in &o.windows{
            let used=w.used_basis_points.map_or_else(||tr("Unknown","Desconocido"),|p|format!("{}.{:02}%",p/100,p%100));
            let reset=w.reset_unix_ms.map_or_else(||tr("Unknown","Desconocido"),|n|n.to_string());
            lines.push(format!("{}: {used} · {}: {reset}",w.kind,tr("Reset (Unix ms)","Reinicio (Unix ms)")));
        }
        if o.windows.is_empty(){lines.push(tr("Usage unknown","Consumo desconocido"));}
        if let Some(c)=&o.context{
            let value=|n:Option<u64>|n.map_or_else(||tr("Unknown","Desconocido"),|n|n.to_string());
            lines.push(format!("{}: {} / {}",tr("Context tokens","Tokens de contexto"),value(c.used_tokens),value(c.max_tokens)));
        }else{lines.push(tr("Context unknown","Contexto desconocido"));}
        lines
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn startup_requires_exact_final_selection(){
        let args=vec!["fixture","--claude-runtime","/tmp/instance","session","account"].into_iter().map(OsString::from).collect();
        assert!(split_args(args).is_ok());
        let args=vec!["fixture","--claude-runtime","relative","s","a"].into_iter().map(OsString::from).collect();
        assert!(split_args(args).is_err());
    }
    #[test]fn explicit_targets_switch_and_retire_old_controls(){
        let mut v=View::default();
        assert!(v.configure(vec![(PathBuf::from("/one"),"s".into(),"a".into()),
            (PathBuf::from("/two"),"s".into(),"b".into())]).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        let revision=v.selection_revision;
        assert!(v.switch(revision,true));
        assert!(!v.switch(revision,false));
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None}));
        assert!(v.lines(Locale::En)[0].contains("Claude · b"));
        assert!(!v.switch(v.selection_revision,true));
        assert!(v.switch(v.selection_revision,false));
        assert!(v.configure(vec![(PathBuf::from("/one"),"s".into(),"a".into()),
            (PathBuf::from("/one"),"s".into(),"b".into())]).is_err());
        assert!(!v.configured());
    }
    #[test]fn wake_is_one_shot_and_navigation_retires_it(){
        let mut v=View::default();
        assert!(v.select(Path::new("/fixture"),"s".into(),"a".into()).is_ok());
        let Some(w)=v.arm()else{panic!("wake");};
        assert!(v.arm().is_none());
        assert!(v.wake(w));assert!(!v.wake(w));
        let Some(w)=v.arm()else{panic!("second wake");};
        v.suspend();
        assert!(!v.wake(w));assert!(v.configured());assert!(v.presentation().is_none());
        let Some(r)=v.begin()else{panic!("request");};
        assert!(v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None}));
        assert_eq!(v.arm().map(Wake::delay),Some(FAILURE_BACKOFF));
    }
    #[test]fn selection_change_retires_pending_completion(){
        let mut v=View::default();
        assert!(v.select(Path::new("/fixture"),"s".into(),"a".into()).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        assert!(v.begin().is_none());
        assert!(v.select(Path::new("/fixture"),"s".into(),"b".into()).is_ok());
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid),catalog:None}));
        assert!(v.presentation().is_none());
        assert!(v.lines(Locale::En).join(" ").contains("Claude · b"));
        v.disconnect();assert!(v.lines(Locale::En).is_empty());
    }
}
