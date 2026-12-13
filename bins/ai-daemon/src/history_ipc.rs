//! Explicit local-owner history IPC laboratory. Not application authentication.
//! Exactly one operator-granted conversation; no assistant append, delete, provider or tool dispatch.
use ai_domain::{ConversationId,MessageId};
use ai_ipc::{control::ControlError,history::{self,Code,Entry,Operation,Reply,Request},linux};
use ai_persistence::{Instance,MessageRole,StoreError};
use crate::stop_signals::StopSignals;
use std::{ffi::OsString,io::{self,Read},path::Path};

async fn dispatch(db:&mut Instance,uid:u32,grant:&ConversationId,request:Request)->Reply{
    let mut reply=Reply{version:history::VERSION,operation:request.operation,chat:request.chat.clone(),after:request.after,
        message_id:request.message_id.clone(),code:Code::Unavailable as i32,..Default::default()};
    let result=async{
        let op=history::validate_request(&request).map_err(|_|StoreError::InvalidHistory)?;
        let chat=ConversationId::parse(&request.chat).map_err(|_|StoreError::InvalidHistory)?;
        if &chat!=grant||!db.history_available(uid,&chat).await?{return Err(StoreError::HistoryUnavailable);}
        match op{
            Operation::ReadPage=>{
                let mut rows=db.read_messages(uid,&chat,request.after,history::PAGE_SIZE+1).await?;
                if rows.len()>history::PAGE_SIZE as usize{
                    rows.truncate(history::PAGE_SIZE as usize);reply.next=rows.last().map(|m|m.sequence);
                }
                reply.entries=rows.into_iter().map(|m|Entry{sequence:m.sequence,id:m.id.as_str().into(),
                    role:m.role.as_str().into(),body:m.body,created_ms:m.created_ms}).collect();
            }
            Operation::AppendUser=>{
                let id=MessageId::parse(&request.message_id).map_err(|_|StoreError::InvalidHistory)?;
                reply.committed_sequence=db.append_message(uid,&chat,&id,MessageRole::User,&request.body,crate::now_ms()?).await?;
            }
            Operation::Unspecified=>return Err(StoreError::InvalidHistory),
        }
        Ok::<(),StoreError>(())
    }.await;
    if result.is_ok(){reply.code=Code::Ok as i32;}else{reply.entries.clear();reply.next=None;reply.committed_sequence=0;}
    reply
}
pub(super) async fn serve(dir:&Path,grant:ConversationId)->Result<(),Box<dyn std::error::Error>>{
    let mut signals=StopSignals::register()?;let dir=linux::checked_directory(dir)?;
    let uid=linux::local_uid()?;let mut db=Instance::open(&dir).await?;
    let result=async{
        if !db.history_available(uid,&grant).await?{return Err(StoreError::HistoryUnavailable.into());}
        if signals.stop_pending().await{return Ok(());}
        let listener=linux::Listener::bind_history(&dir)?;
        println!("history_ipc=ready scope=one_chat provider_invoked=false");
        loop{
            let accepted=tokio::select!{biased;_=signals.wait()=>break,result=listener.accept()=>result};
            match accepted{
                Ok(peer)=>{let db=&mut db;let grant=&grant;let _=linux::history_session(peer,|uid,request|dispatch(db,uid,grant,request)).await;}
                Err(ControlError::Identity)=>continue,
                Err(e)=>return Err(e.into()),
            }
        }
        Ok::<(),Box<dyn std::error::Error>>(())
    }.await;
    db.close().await;result
}
pub(super) async fn run(args:&[OsString])->Result<bool,Box<dyn std::error::Error>>{
    let [cmd,dir,chat,rest @ ..]=args else{return Ok(false);};
    if cmd!="lab-history-read"&&cmd!="lab-history-append"{return Ok(false);}
    let chat:ConversationId=crate::parse_id(chat)?;
    let mut r=Request{version:history::VERSION,chat:chat.as_str().into(),..Default::default()};
    match (cmd.to_str(),rest){
        (Some("lab-history-read"),[after])=>{r.operation=Operation::ReadPage as i32;r.after=crate::parse_number(after)?;}
        (Some("lab-history-append"),[id,confirm]) if confirm=="--confirm"=>{
            let id:MessageId=crate::parse_id(id)?;r.message_id=id.as_str().into();r.operation=Operation::AppendUser as i32;
            let mut bytes=Vec::new();io::stdin().lock().take((history::MAX_BODY+1) as u64).read_to_end(&mut bytes)?;
            r.body=String::from_utf8(bytes).map_err(|_|StoreError::InvalidHistory)?;
        }
        _=>return Err(StoreError::InvalidHistory.into()),
    }
    let reply=linux::history_request(Path::new(dir),r).await?;
    if reply.code!=Code::Ok as i32{return Err(io::Error::other("history unavailable; append outcome not established; retry only with same id and body").into());}
    if reply.committed_sequence>0{println!("saved_sequence={} provider_invoked=false",reply.committed_sequence);}
    else{
        for m in reply.entries{println!("sequence={} id={} role={} created_ms={} body={}",m.sequence,m.id,m.role,m.created_ms,m.body.escape_default());}
        if let Some(next)=reply.next{println!("next={next}");}
    }
    Ok(true)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[tokio::test]async fn exact_grant_and_idempotent_append()->Result<(),Box<dyn std::error::Error>>{
        let dir=tempfile::tempdir()?;use std::{fs,os::unix::fs::PermissionsExt};
        fs::set_permissions(dir.path(),fs::Permissions::from_mode(0o700))?;
        let mut db=Instance::initialize(dir.path()).await?;let uid=linux::local_uid()?;
        db.bind_local_owner(uid,&ai_domain::OwnerId::parse("owner")?).await?;
        let a=ConversationId::parse("a")?;let b=ConversationId::parse("b")?;
        db.create_conversation(uid,&a,1).await?;db.create_conversation(uid,&b,1).await?;
        let mut r=Request{version:history::VERSION,operation:Operation::AppendUser as i32,chat:"b".into(),message_id:"m".into(),body:"hello".into(),..Default::default()};
        assert_eq!(dispatch(&mut db,uid,&a,r.clone()).await.code,Code::Unavailable as i32);
        r.chat="a".into();let first=dispatch(&mut db,uid,&a,r.clone()).await;assert_eq!(first.code,Code::Ok as i32);
        assert_eq!(dispatch(&mut db,uid,&a,r.clone()).await.committed_sequence,first.committed_sequence);
        r.body="different".into();assert_eq!(dispatch(&mut db,uid,&a,r).await.code,Code::Unavailable as i32);
        let read=Request{version:history::VERSION,operation:Operation::ReadPage as i32,chat:"a".into(),..Default::default()};
        let result=dispatch(&mut db,uid,&a,read.clone()).await;assert_eq!(result.entries.len(),1);assert_eq!(result.entries[0].role,"user");
        assert_eq!(dispatch(&mut db,uid.saturating_add(1),&a,read.clone()).await.code,Code::Unavailable as i32);
        db.delete_conversation(uid,&a,crate::now_ms()?).await?;
        assert_eq!(dispatch(&mut db,uid,&a,read).await.code,Code::Unavailable as i32);
        db.close().await;Ok(())
    }
}
