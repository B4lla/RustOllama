//! Explicit lifecycle review. Separate from message outbox; never retries a write.
use super::{Config,Request,Reply,Operation,Code,history,Failure};
use history::{ChatInfo,ChatState};
use crate::Locale;
use std::sync::mpsc::{self,Receiver,TryRecvError};

#[derive(Clone,Copy,Debug,PartialEq,Eq,Hash)]
pub(crate) enum Edit{Create,Rename,Delete}
enum Phase{
    Idle,Observed(ChatInfo),Review(Request),Running{op:Operation,reconciling:bool,rx:Receiver<Result<Reply,Failure>>},
    Receipt(ChatInfo),DescribeUnavailable,Unknown,
}
pub(crate) struct Admin{phase:Phase}
impl Default for Admin{fn default()->Self{Self{phase:Phase::Idle}}}
impl Admin{
    pub(crate) fn busy(&self)->bool{matches!(self.phase,Phase::Review(_)|Phase::Running{..}|Phase::Unknown)}
    pub(crate) fn can_describe(&self)->bool{!matches!(self.phase,Phase::Review(_)|Phase::Running{..})}
    pub(crate) fn reviewing(&self)->bool{matches!(self.phase,Phase::Review(_))}
    pub(crate) fn running(&self)->bool{matches!(self.phase,Phase::Running{..})}
    #[cfg(test)]
    pub(crate) fn test_running()->(Self,mpsc::SyncSender<Result<Reply,Failure>>){
        let(tx,rx)=mpsc::sync_channel(1);
        (Self{phase:Phase::Running{op:Operation::Rename,reconciling:false,rx}},tx)
    }
    pub(crate) fn can_stage(&self,edit:Edit)->bool{
        let Phase::Observed(i)=&self.phase else{return false;};
        match edit{Edit::Create=>i.state==ChatState::Absent as i32,Edit::Rename|Edit::Delete=>i.state==ChatState::Live as i32}
    }
    pub(crate) fn stage(&mut self,c:&Config,edit:Edit,title:Option<&str>)->bool{
        if !self.can_stage(edit){return false;}
        let Phase::Observed(i)=&self.phase else{return false;};
        let op=match edit{Edit::Create=>Operation::Create,Edit::Rename=>Operation::Rename,Edit::Delete=>Operation::Delete};
        let r=Request{version:history::VERSION,operation:op as i32,chat:c.chat().as_str().into(),
            expected:Some(i.clone()),title:title.map(str::to_owned),confirm:true,..Default::default()};
        if history::validate_request(&r).is_err(){return false;}
        self.phase=Phase::Review(r);true
    }
    pub(crate) fn invalidate_observation(&mut self){
        if matches!(self.phase,Phase::Observed(_)|Phase::Receipt(_)){self.phase=Phase::Idle;}
    }
    pub(crate) fn cancel(&mut self)->bool{
        if !self.reviewing(){return false;}self.phase=Phase::Idle;true
    }
    fn launch(&mut self,c:&Config,r:Request)->bool{
        let Ok(op)=history::validate_request(&r)else{return false;};
        if r.chat!=c.chat().as_str(){return false;}
        let c=c.clone();let(tx,rx)=mpsc::sync_channel(1);
        let spawn=std::thread::Builder::new().name("rust-ai-history-admin".into()).spawn(move||{
            let result=(||{
                let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
                let reply=rt.block_on(ai_ipc::linux::history_request(&c.directory,r)).map_err(|_|Failure::Io)?;
                if reply.code!=Code::Ok as i32{return Err(Failure::Invalid);}Ok(reply)
            })();
            let _=tx.send(result);
        });
        if spawn.is_err(){return false;}
        let reconciling=matches!(self.phase,Phase::Unknown);
        self.phase=Phase::Running{op,reconciling,rx};true
    }
    pub(crate) fn describe(&mut self,c:&Config)->bool{
        if !self.can_describe(){return false;}
        self.launch(c,Request{version:history::VERSION,operation:Operation::Describe as i32,chat:c.chat().as_str().into(),..Default::default()})
    }
    pub(crate) fn confirm(&mut self,c:&Config)->bool{
        let Phase::Review(r)=&self.phase else{return false;};
        self.launch(c,r.clone())
    }
    pub(crate) fn poll(&mut self)->bool{
        let Phase::Running{op,reconciling,rx}=&self.phase else{return false;};let op=*op;let reconciling=*reconciling;
        let result=match rx.try_recv(){Ok(r)=>r,Err(TryRecvError::Empty)=>return false,Err(TryRecvError::Disconnected)=>Err(Failure::Io)};
        self.phase=match result.ok().and_then(|r|r.chat_info){
            Some(i) if op==Operation::Describe=>Phase::Observed(i),
            Some(i)=>Phase::Receipt(i),
            None if op==Operation::Describe&&!reconciling=>Phase::DescribeUnavailable,
            None=>Phase::Unknown,
        };true
    }
    pub(crate) fn lines(&self,c:&Config,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![];
        let info=match &self.phase{
            Phase::Idle=>return rows,
            Phase::Observed(i)=>{rows.push(tr("Observed chat state; stage an explicit change","Estado observado del chat; prepara un cambio explícito").into());Some(i)}
            Phase::Receipt(i)=>{rows.push(tr("Lifecycle receipt received; describe again before another change","Recibo de gestión recibido; consulta de nuevo antes de otro cambio").into());Some(i)}
            Phase::Review(r)=>{
                let operation=match Operation::try_from(r.operation){
                    Ok(Operation::Create)=>tr("Create conversation","Crear conversación"),
                    Ok(Operation::Rename)=>tr("Rename conversation","Renombrar conversación"),
                    Ok(Operation::Delete)=>tr("Logical deletion (not physical erasure)","Eliminación lógica (no borrado físico)"),
                    _=>tr("Invalid operation","Operación inválida"),
                };
                rows.push(format!("{}: {operation}",tr("Review before confirmation","Revisa antes de confirmar")));
                if let Some(title)=&r.title{rows.push(format!("{}: {}",tr("New title","Nuevo título"),title.escape_default()));}
                r.expected.as_ref()
            }
            Phase::Running{..}=>{rows.push(tr("Request in progress; navigation does not cancel it","Solicitud en curso; navegar no la cancela").into());None}
            Phase::DescribeUnavailable=>{rows.push(tr("Lifecycle inspection unavailable; ordinary history remains independent.","Consulta de gestión no disponible; el historial normal sigue independiente.").into());None}
            Phase::Unknown=>{rows.push(tr("Unavailable or outcome unknown. Describe again; do not retry a lifecycle write blindly.","No disponible o resultado incierto. Consulta de nuevo; no repitas una escritura a ciegas.").into());None}
        };
        rows.push(format!("{}: {}",tr("Exact conversation","Conversación exacta"),c.chat().as_str()));
        if let Some(i)=info{
            let state=match ChatState::try_from(i.state){
                Ok(ChatState::Absent)=>tr("Absent","Ausente"),Ok(ChatState::Live)=>tr("Live","Activa"),Ok(ChatState::Deleted)=>tr("Deleted","Eliminada"),_=>tr("Unknown","Desconocida"),
            };
            rows.push(format!("{state} · {}: {} · {}: {}",tr("Title","Título"),i.title.as_deref().map_or_else(||"—".into(),|t|t.escape_default().to_string()),tr("Last sequence","Última secuencia"),i.last_sequence));
        }
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn admin_stages_only_observed_state_and_freezes_title()->std::io::Result<()>{
        let d=tempfile::tempdir()?;
        let c=Config{directory:d.path().into(),chat:ai_domain::ConversationId::parse("chat").map_err(|_|std::io::Error::other("id"))?,chats:vec![],journal:None};
        let mut a=Admin::default();assert!(!a.stage(&c,Edit::Create,Some("New")));
        a.phase=Phase::Observed(ChatInfo{state:ChatState::Absent as i32,..Default::default()});
        assert!(!a.stage(&c,Edit::Delete,None));assert!(a.stage(&c,Edit::Create,Some("New")));
        let Phase::Review(r)=&a.phase else{panic!("review")};
        assert_eq!(r.title.as_deref(),Some("New"));assert_eq!(r.chat,"chat");assert!(r.confirm);
        assert!(a.busy());assert!(!a.can_describe());assert!(a.cancel());
        a.phase=Phase::Unknown;assert!(a.busy());assert!(a.can_describe());assert!(!a.can_stage(Edit::Create));
        let(tx,rx)=mpsc::sync_channel(1);tx.send(Err(Failure::Invalid)).map_err(|_|std::io::Error::other("channel"))?;
        a.phase=Phase::Running{op:Operation::Describe,reconciling:false,rx};assert!(a.poll());assert!(!a.busy());
        let(tx,rx)=mpsc::sync_channel(1);tx.send(Err(Failure::Invalid)).map_err(|_|std::io::Error::other("channel"))?;
        a.phase=Phase::Running{op:Operation::Describe,reconciling:true,rx};assert!(a.poll());assert!(a.busy());Ok(())
    }
}
