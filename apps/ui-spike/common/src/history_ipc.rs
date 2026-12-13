//! Read-only native consumer of the dedicated history RPC. Never opens SQLite.
//! No fallback to a fixture, offline database, provider or different conversation.
use crate::{Locale,catalog_capture::{self,Failure}};
use ai_domain::ConversationId;
use ai_ipc::{control::ControlError,history::{self,Code,Operation,Request,Reply},linux};
use std::{ffi::OsString,io,path::PathBuf,sync::atomic::AtomicBool};
#[derive(Clone)]
pub(crate) struct Config{directory:PathBuf,chat:ConversationId}
impl Config{
    pub(crate) fn request(&self,after:u64)->Request{
        Request{version:history::VERSION,operation:Operation::ReadPage as i32,chat:self.chat.as_str().into(),after,..Default::default()}
    }
    pub(crate) fn run(&self,after:u64,cancel:&AtomicBool)->Result<Snapshot,Failure>{
        catalog_capture::check(cancel)?;
        let rt=tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|_|Failure::Io)?;
        let reply=rt.block_on(linux::history_request(&self.directory,self.request(after))).map_err(|e|match e{
            ControlError::Identity|ControlError::Path=>Failure::UnsafeFile,ControlError::Invalid|ControlError::Incompatible|ControlError::Unsupported=>Failure::Invalid,_=>Failure::Io
        })?;
        catalog_capture::check(cancel)?;
        if reply.code!=Code::Ok as i32{return Err(Failure::Invalid);}
        Ok(Snapshot{reply})
    }
}
pub(crate) fn split_startup_args(mut args:Vec<OsString>)->io::Result<(Vec<OsString>,Option<Config>)>{
    let positions:Vec<_>=args.iter().enumerate().filter_map(|(i,a)|(a=="--history-ipc").then_some(i)).collect();
    if positions.is_empty(){return Ok((args,None));}
    let invalid=||io::Error::new(io::ErrorKind::InvalidInput,"--history-ipc requires an absolute daemon directory and chat ID");
    let i=positions[0];if positions.len()!=1||i==0||i.checked_add(3)!=Some(args.len()){return Err(invalid());}
    let tail=args.split_off(i);let [_,dir,chat]=tail.as_slice()else{return Err(invalid());};
    let directory=PathBuf::from(dir);if !directory.is_absolute(){return Err(invalid());}
    let chat=ConversationId::parse(chat.to_str().ok_or_else(invalid)?).map_err(|_|invalid())?;
    Ok((args,Some(Config{directory,chat})))
}
pub(crate) struct Snapshot{reply:Reply}
impl Snapshot{
    pub(crate) fn next(&self,config:&Config)->Option<u64>{
        (self.reply.chat==config.chat.as_str()).then_some(self.reply.next).flatten()
    }
    pub(crate) fn lines(&self,l:Locale)->Vec<String>{
        let tr=|en,es|if l==Locale::Es{es}else{en};
        let mut rows=vec![format!("{}: {} · {}: {}",tr("Daemon conversation","Conversación del daemon"),self.reply.chat,tr("After sequence","Después de secuencia"),self.reply.after)];
        for m in &self.reply.entries{
            rows.push(format!("#{} · {} · {} · {} ms",m.sequence,m.id,m.role,m.created_ms));
            let mut text=String::new();let mut truncated=false;
            for c in m.body.chars(){let escaped=c.escape_default().to_string();if text.len()+escaped.len()>256{truncated=true;break;}text.push_str(&escaped);}
            if truncated{text.push_str(" …");}
            rows.push(text);
        }
        if self.reply.entries.is_empty(){rows.push(tr("No messages after cursor","Sin mensajes después del cursor").into());}
        rows.push(tr("Saved history from the explicit local-owner daemon; no provider send or generation.","Historial guardado del daemon de propietario local explícito; sin envío a proveedor ni generación.").into());
        rows
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn history_client_escapes_payload_and_fences_cursor()->io::Result<()>{
        let dir=tempfile::tempdir()?;
        let (_,Some(config))=split_startup_args(vec!["fixtures".into(),"--history-ipc".into(),dir.path().as_os_str().to_owned(),"chat".into()])?else{panic!("missing config")};
        let req=config.request(4);assert_eq!(req.operation,Operation::ReadPage as i32);assert_eq!(req.chat,"chat");assert!(req.body.is_empty());
        let reply=Reply{version:history::VERSION,operation:req.operation,code:Code::Ok as i32,chat:"chat".into(),after:4,next:Some(8),
            entries:vec![history::Entry{sequence:5,id:"m".into(),role:"user".into(),body:"a\n\u{202e}".into(),created_ms:1}],..Default::default()};
        let snapshot=Snapshot{reply};assert_eq!(snapshot.next(&config),Some(8));
        assert!(snapshot.lines(Locale::En).iter().all(|l|!l.contains('\u{202e}')));
        assert!(snapshot.lines(Locale::En).iter().any(|l|l.contains("\\n")));
        let other=Config{directory:dir.path().into(),chat:ConversationId::parse("other").map_err(|_|io::Error::other("id"))?};
        assert_eq!(snapshot.next(&other),None);Ok(())
    }
}
