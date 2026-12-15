//! Explicit settings review over the scope-bound preferences socket.
use crate::{Locale,catalog_capture::Failure};
use ai_ipc::{linux,preferences as wire};
use std::{ffi::OsString,io,path::PathBuf,sync::mpsc::{self,Receiver,TryRecvError}};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,scope:wire::Scope}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--preferences-ipc").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--preferences-ipc requires absolute daemon directory, scope kind and ID");
    let i=positions[0];if positions.len()!=1||i==0||i.checked_add(4)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let [_,dir,kind,id]=tail.as_slice()else{return Err(invalid());};
    let directory=PathBuf::from(dir);
    let scope=wire::Scope{kind:kind.to_str().ok_or_else(invalid)?.into(),id:id.to_str().ok_or_else(invalid)?.into()};
    if !directory.is_absolute()||!scope.valid(){return Err(invalid());}
    Ok((args,Some(Config{directory,scope})))
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(crate) enum Edit{System,Light,Dark,English,Spanish,Clear}
impl Edit{
    fn value(self)->Option<&'static str>{match self{Self::System=>Some("system"),Self::Light=>Some("light"),Self::Dark=>Some("dark"),
        Self::English=>Some("en"),Self::Spanish=>Some("es"),Self::Clear=>None}}
}
enum Phase{Idle,Observed(String,wire::Snapshot),Review(wire::Request),
    Running{key:String,op:wire::Operation,rx:Receiver<Result<wire::Reply,Failure>>},
    Receipt(String,wire::Snapshot),Unknown(String)}
pub(crate) struct View{phase:Phase}
impl Default for View{fn default()->Self{Self{phase:Phase::Idle}}}
impl View{
    pub(crate) fn can_read(&self)->bool{!matches!(self.phase,Phase::Review(_)|Phase::Running{..})}
    pub(crate) fn reviewing(&self)->bool{matches!(self.phase,Phase::Review(_))}
    pub(crate) fn running(&self)->bool{matches!(self.phase,Phase::Running{..})}
    #[cfg(test)]
    pub(crate) fn test_running()->(Self,mpsc::SyncSender<Result<wire::Reply,Failure>>){
        let(tx,rx)=mpsc::sync_channel(1);
        (Self{phase:Phase::Running{key:"theme".into(),op:wire::Operation::Set,rx}},tx)
    }
    pub(crate) fn can_stage(&self,edit:Edit)->bool{
        let Phase::Observed(key,s)=&self.phase else{return false;};
        match edit.value(){Some(v)=>wire::valid_value(key,v),None=>s.resolved.is_some()}
    }
    pub(crate) fn stage(&mut self,c:&Config,edit:Edit)->bool{
        if !self.can_stage(edit){return false;}
        let Phase::Observed(key,s)=&self.phase else{return false;};
        let r=wire::Request{version:wire::VERSION,operation:if edit==Edit::Clear{wire::Operation::Clear}else{wire::Operation::Set} as i32,
            scope:Some(c.scope.clone()),key:key.clone(),value:edit.value().map(str::to_owned),expected:Some(s.clone()),confirm:true};
        if wire::validate_request(&r).is_err(){return false;}
        // Clearing inherited preferences is unnecessary: no own override exists.
        if edit==Edit::Clear&&!s.resolved.as_ref().is_some_and(|v|v.source.as_ref()==Some(&c.scope)){return false;}
        self.phase=Phase::Review(r);true
    }
    pub(crate) fn can_clear(&self,c:&Config)->bool{
        matches!(&self.phase,Phase::Observed(_,s) if s.resolved.as_ref().is_some_and(|v|v.source.as_ref()==Some(&c.scope)))
    }
    pub(crate) fn cancel(&mut self)->bool{
        let Phase::Review(r)=&self.phase else{return false;};
        let Some(s)=r.expected.clone()else{return false;};
        self.phase=Phase::Observed(r.key.clone(),s);true
    }
    fn launch(&mut self,c:&Config,r:wire::Request)->bool{
        let Ok(op)=wire::validate_request(&r)else{return false;};
        if r.scope.as_ref()!=Some(&c.scope){return false;}
        let key=r.key.clone();let c=c.clone();let(tx,rx)=mpsc::sync_channel(1);
        let spawn=std::thread::Builder::new().name("rust-ai-preference-ipc".into()).spawn(move||{
            let result=(||{
                let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
                let reply=rt.block_on(linux::preferences_request(&c.directory,r)).map_err(|_|Failure::Io)?;
                if reply.code!=wire::Code::Ok as i32{return Err(Failure::Invalid);}Ok(reply)
            })();
            let _=tx.send(result);
        });
        if spawn.is_err(){return false;}
        self.phase=Phase::Running{key,op,rx};true
    }
    pub(crate) fn read(&mut self,c:&Config,key:&str)->bool{
        if !self.can_read(){return false;}
        self.launch(c,wire::Request{version:wire::VERSION,operation:wire::Operation::Read as i32,scope:Some(c.scope.clone()),
            key:key.into(),..Default::default()})
    }
    pub(crate) fn confirm(&mut self,c:&Config)->bool{
        let Phase::Review(r)=&self.phase else{return false;};self.launch(c,r.clone())
    }
    pub(crate) fn poll(&mut self)->bool{
        let Phase::Running{key,op,rx}=&self.phase else{return false;};
        let result=match rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return false,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        let key=key.clone();let op=*op;
        self.phase=match result.ok().and_then(|r|r.snapshot){
            Some(s) if op==wire::Operation::Read=>Phase::Observed(key,s),
            Some(s)=>Phase::Receipt(key,s),
            None=>Phase::Unknown(key),
        };true
    }
    /// Apply only an observed/receipted concrete setting, never an unconfirmed draft.
    /// System theme and unset remain unavailable until toolkit OS-theme support exists.
    pub(crate) fn appearance(&self)->Option<(Option<crate::Theme>,Option<Locale>)>{
        let (key,s)=match &self.phase{Phase::Observed(k,s)|Phase::Receipt(k,s)=>(k,s),_=>return None};
        let value=s.resolved.as_ref()?.value.as_str();
        match (key.as_str(),value){
            ("theme","light")=>Some((Some(crate::Theme::Light),None)),
            ("theme","dark")=>Some((Some(crate::Theme::Dark),None)),
            ("language","en")=>Some((None,Some(Locale::En))),
            ("language","es")=>Some((None,Some(Locale::Es))),
            _=>None,
        }
    }
    pub(crate) fn lines(&self,c:&Config,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![format!("{}: {}/{}",tr("Explicit appearance scope","Ámbito explícito de apariencia"),c.scope.kind,c.scope.id),
            tr("Apply an observed light/dark theme or language explicitly; system theme and unset cannot be applied yet.","Aplica explícitamente el tema claro/oscuro o idioma observado; sistema y sin valor aún no se pueden aplicar.").into()];
        let (key,s)=match &self.phase{
            Phase::Idle=>return rows,
            Phase::Observed(key,s)=>{rows.push(tr("Observed effective preference","Preferencia efectiva observada").into());(key,Some(s))}
            Phase::Receipt(key,s)=>{rows.push(tr("Persisted receipt; read again before another change","Recibo persistido; consulta antes de otro cambio").into());(key,Some(s))}
            Phase::Review(r)=>{
                rows.push(match r.value.as_deref(){Some(v)=>format!("{}: {v}",tr("Review new override","Revisa nueva preferencia propia")),
                    None=>tr("Review removal of exact override, not inherited parent","Revisa retirada de preferencia propia, no del ámbito padre").into()});
                (&r.key,r.expected.as_ref())
            }
            Phase::Running{key,..}=>{rows.push(tr("Request in progress; navigation does not cancel it","Solicitud en curso; navegar no la cancela").into());(key,None)}
            Phase::Unknown(key)=>{rows.push(tr("Unavailable or outcome unknown; read again, no automatic retry","No disponible o resultado incierto; consulta de nuevo, sin reintento automático").into());(key,None)}
        };
        rows.push(format!("{}: {key}",tr("Preference","Preferencia")));
        if let Some(s)=s{
            match s.resolved.as_ref(){
                None=>rows.push(tr("Unset throughout the scope chain","Sin valor en toda la cadena de ámbitos").into()),
                Some(v)=>if let Some(source)=&v.source{
                    rows.push(format!("{}: {} · {} {}/{}",tr("Effective value","Valor efectivo"),v.value,
                        if source==&c.scope{tr("Own override","Preferencia propia")}else{tr("Inherited from","Heredada de")},source.kind,source.id));
                },
            }
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn preference_review_preserves_scope_and_inheritance()->io::Result<()>{
        let d=tempfile::tempdir()?;
        let (_,Some(c))=split_startup_args(vec!["fixtures".into(),"--preferences-ipc".into(),d.path().as_os_str().to_owned(),"workspace".into(),"w".into()])?else{panic!("config")};
        let mut v=View::default();assert!(!v.stage(&c,Edit::Dark));
        let inherited=wire::Snapshot{resolved:Some(wire::Resolved{value:"light".into(),source:Some(wire::Scope{kind:"global".into(),id:"global".into()})})};
        v.phase=Phase::Observed("theme".into(),inherited.clone());
        assert!(!v.can_clear(&c));assert!(!v.stage(&c,Edit::Clear));assert!(!v.stage(&c,Edit::Spanish));
        assert!(v.stage(&c,Edit::Dark));let Phase::Review(r)=&v.phase else{panic!("review")};
        assert_eq!(r.scope.as_ref(),Some(&c.scope));assert_eq!(r.expected.as_ref(),Some(&inherited));assert_eq!(r.value.as_deref(),Some("dark"));
        assert!(!v.can_read());assert!(v.cancel());
        v.phase=Phase::Observed("theme".into(),wire::Snapshot{resolved:Some(wire::Resolved{value:"dark".into(),source:Some(c.scope.clone())})});
        assert_eq!(v.appearance(),Some((Some(crate::Theme::Dark),None)));
        assert!(v.can_clear(&c));assert!(v.stage(&c,Edit::Clear));assert!(!v.can_read());assert!(v.appearance().is_none());
        v.phase=Phase::Receipt("language".into(),wire::Snapshot{resolved:Some(wire::Resolved{value:"es".into(),source:Some(c.scope.clone())})});
        assert_eq!(v.appearance(),Some((None,Some(Locale::Es))));
        v.phase=Phase::Observed("theme".into(),wire::Snapshot{resolved:Some(wire::Resolved{value:"system".into(),source:Some(c.scope.clone())})});
        assert!(v.appearance().is_none());Ok(())
    }
}
