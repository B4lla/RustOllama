//! Shared native Providers diagnostic view. No provider actions, login or
//! invented usage. The frontend schedules Request::run off its UI thread.
use crate::Locale;
use ai_ipc::{claude_runtime::{ClientSnapshot,Presentation},control::ControlError,linux::ClaudeRuntimeClient};
use std::{path::{Path,PathBuf},time::{Duration,Instant}};
#[derive(Clone)]
struct Selection{dir:PathBuf,session:String,account:String}
#[derive(Default)]
pub struct View{selection:Option<Selection>,generation:u64,busy:bool,
    snapshot:Option<(Presentation,Instant)>,failed:bool}
pub struct Request{generation:u64,selection:Selection}
pub struct Completion{generation:u64,result:Result<(Presentation,Instant),ControlError>}
impl Request{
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
        Completion{generation:self.generation,result}
    }
}
impl View{
    pub fn configured(&self)->bool{self.selection.is_some()}
    pub fn disconnect(&mut self){
        self.selection=None;self.snapshot=None;self.busy=false;self.failed=false;
        self.generation=self.generation.saturating_add(1);
    }
    pub fn select(&mut self,dir:&Path,session:String,account:String)->Result<(),ControlError>{
        self.disconnect();
        ClientSnapshot::new(session.clone(),account.clone())?;
        if !dir.is_absolute()||self.generation==u64::MAX{return Err(ControlError::Invalid);}
        self.selection=Some(Selection{dir:dir.to_path_buf(),session,account});Ok(())
    }
    pub fn begin(&mut self)->Option<Request>{
        if self.busy{return None;}
        let selection=self.selection.clone()?;
        self.generation=self.generation.checked_add(1)?;
        self.busy=true;self.failed=false;
        Some(Request{generation:self.generation,selection})
    }
    pub fn complete(&mut self,c:Completion)->bool{
        if !self.busy||c.generation!=self.generation{return false;}
        self.busy=false;
        match c.result{
            Ok((v,deadline)) if Instant::now()<deadline
                &&self.selection.as_ref().is_some_and(|s|s.session==v.session&&s.account==v.account)
                &&self.snapshot.as_ref().is_none_or(|(old,_)|old.revision<=v.revision)=>{
                self.snapshot=Some((v,deadline));self.failed=false;
            }
            _=>{self.snapshot=None;self.failed=true;}
        }
        true
    }
    pub fn start_failed(&mut self){self.snapshot=None;self.busy=false;self.failed=true;}
    pub fn presentation(&self)->Option<&Presentation>{
        self.snapshot.as_ref().filter(|(_,end)|Instant::now()<*end).map(|(v,_)|v)
    }
    pub fn lines(&self,locale:Locale)->Vec<String>{
        let Some(s)=self.selection.as_ref()else{return Vec::new();};
        let tr=|en:&str,es:&str|if locale==Locale::Es{es.to_owned()}else{en.to_owned()};
        let mut lines=vec![format!("Claude · {} · {}",s.account,s.session)];
        if self.busy{lines.push(tr("Refreshing…","Actualizando…"));}
        let Some(v)=self.presentation()else{
            lines.push(if self.failed{tr("Connection unavailable","Conexión no disponible")}else{tr("No current snapshot","Sin datos vigentes")});
            return lines;
        };
        lines.push(format!("{}: {:?} · {}",tr("State","Estado"),v.stage,v.revision));
        if v.recovery_required{lines.push(tr("Recovery required","Requiere recuperación"));}
        if v.stop_pending{lines.push(tr("Stop requested; independent confirmation required","Parada solicitada; requiere confirmación independiente"));}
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
    #[test]fn selection_change_retires_pending_completion(){
        let mut v=View::default();
        assert!(v.select(Path::new("/fixture"),"s".into(),"a".into()).is_ok());
        let Some(r)=v.begin()else{panic!("request");};
        assert!(v.begin().is_none());
        assert!(v.select(Path::new("/fixture"),"s".into(),"b".into()).is_ok());
        assert!(!v.complete(Completion{generation:r.generation,result:Err(ControlError::Invalid)}));
        assert!(v.presentation().is_none());
        assert!(v.lines(Locale::En).join(" ").contains("Claude · b"));
        v.disconnect();assert!(v.lines(Locale::En).is_empty());
    }
}
